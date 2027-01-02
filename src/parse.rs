//! Tokens to syntax tree.

use crate::Error;
use crate::ast::*;
use crate::lex::{Part, Tok, Token, lex};
use crate::inline;
use crate::modules;
use std::collections::HashSet;

pub const KEYWORDS: &[&str] = &[
    "and", "or", "not", "if", "else", "while", "for", "in", "break", "continue", "return", "fn",
    "type", "true", "false", "each", "where", "gpu", "match", "extern", "os", "export", "with",
];

/// Deeper nesting than this is refused instead of overflowing the stack.
const MAX_NEST: u32 = 200;

/// Parses `src` into `prog`. `os` selects `os "..." { }` blocks (prelude only). A program's
/// imported modules follow it in `src` (see `modules`).
/// Whether the first line makes arithmetic wrap: `// bt: wrapping`, or the header of a translation or a
/// decompilation, which must start at byte 0.
pub fn wraps_by_header(src: &str) -> bool {
    src.starts_with("// Translated from ") || src.starts_with("// Decompiled from ") || src.lines().next().is_some_and(|l| l.trim_end() == "// bt: wrapping")
}

pub fn parse(src: &str, prog: &mut Program, prelude: bool, os: &[&str]) -> Result<(), Error> {
    if prelude {
        let mut p = Parser { toks: lex(src, 1, 1)?, pos: 0, prelude, nest: 0, names: Names::default(), errors: Vec::new() };
        return p.items(prog, os, false);
    }
    let mut errors = Vec::new();
    prog.wrapping |= wraps_by_header(src);
    for section in modules::split(src) {
        let toks = lex(section.text, section.line, 1)?;
        ours(&toks)?;
        prog.inlined.extend(inline::origins(section.text).map(|(at, line)| (section.line + at - 1, line)));
        let mut names = Names {
            imports: modules::imports(&toks).iter().map(|i| modules::name_of(&i.1).to_string()).collect(),
            ..Names::default()
        };
        if let Some(spec) = section.spec {
            names.module = modules::name_of(spec).to_string();
            names.own = toks
                .windows(2)
                .filter_map(|w| match (&w[0].tok, &w[1].tok) {
                    (Tok::Ident(k), Tok::Ident(n)) if k == "fn" || k == "type" || k == "enum" => Some(n.clone()),
                    _ => None,
                })
                .collect();
            prog.sections.push((section.line, spec.to_string()));
        }
        let mut p = Parser { toks, pos: 0, prelude, nest: 0, names, errors: Vec::new() };
        if let Err(e) = p.items(prog, os, false) {
            p.errors.push(e);
        }
        errors.append(&mut p.errors);
    }
    if errors.is_empty() { Ok(()) } else { Err(Error::many(errors)) }
}

/// Parses the prelude, but keeps the functions in it unread, as most programs use few of them. Every item starts
/// on a line of its own and ends at a line that is indented as much, which a test holds the prelude to.
pub fn library(src: &'static str, prog: &mut Program, os: &[&str]) -> Result<(), Error> {
    let mut lines = (1u32..).zip(src.split_inclusive('\n'));
    let mut at = 0;
    let mut indent = "";
    while let Some((line, text)) = lines.next() {
        let start = at;
        at += text.len();
        if text.trim_end() == "}" {
            indent = ""; // the end of an `os` block
            continue;
        }
        let Some(item) = text.trim_end().strip_prefix(indent).filter(|t| !t.is_empty() && !t.starts_with("//")) else { continue };
        let col = indent.len() as u32 + 1;
        // Goes on to the line that closes this item.
        let mut close = |at: &mut usize| {
            for (_, text) in lines.by_ref() {
                *at += text.len();
                if text.trim_end().strip_prefix(indent) == Some("}") {
                    return Ok(());
                }
            }
            Err(Error::new(line, col, "this is not closed".into()))
        };
        if item.starts_with("fn ") {
            if !item.ends_with('}') {
                close(&mut at)?;
            }
            let unread = &src[start + indent.len()..at];
            let Some(brace) = unread.find('{') else { return Err(Error::new(line, col, "this function has no body".into())) };
            let mut f = function(&format!("{}{{}}", &unread[..brace]), line, col)?;
            f.unread = Some(unread);
            prog.funcs.push(f);
        } else if item.starts_with("os ") {
            if item.split('"').skip(1).step_by(2).any(|tag| os.contains(&tag)) {
                indent = "    ";
            } else {
                close(&mut at)?;
            }
        } else {
            let mut p = Parser { toks: lex(item, line, col)?, pos: 0, prelude: true, nest: 0, names: Names::default(), errors: Vec::new() };
            p.items(prog, os, false)?;
        }
    }
    Ok(())
}

/// One function of the prelude.
pub fn function(src: &str, line: u32, col: u32) -> Result<Func, Error> {
    Parser { toks: lex(src, line, col)?, pos: 0, prelude: true, nest: 0, names: Names::default(), errors: Vec::new() }.func()
}

/// Programs cannot name the runtime's functions: some touch files without ending in `!`.
fn ours(toks: &[Token]) -> Result<(), Error> {
    for t in toks {
        if matches!(&t.tok, Tok::Ident(n) if n.starts_with("__")) {
            return Err(Error::new(t.line, t.col, "names starting with '__' belong to the runtime".into()));
        }
    }
    Ok(())
}

/// What the names in one file refer to.
#[derive(Default, Clone)]
struct Names {
    /// The module being parsed; empty for the main file.
    module: String,
    /// Modules this file imports.
    imports: HashSet<String>,
    /// Functions and types a module defines itself.
    own: HashSet<String>,
    /// Type parameters of the function being parsed.
    generics: Vec<String>,
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    prelude: bool,
    nest: u32,
    names: Names,
    /// Mistakes passed over so that the rest of the file can be read too.
    errors: Vec<Error>,
}

type R<T> = Result<T, Error>;

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }

    fn here(&self) -> (u32, u32) {
        (self.toks[self.pos].line, self.toks[self.pos].col)
    }

    fn spaced(&self) -> bool {
        self.toks[self.pos].space
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos].tok.clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        let (line, col) = self.here();
        Err(Error::new(line, col, msg.into()))
    }

    fn found(&self) -> String {
        match self.peek() {
            Tok::Int(v) => format!("'{v}'"),
            Tok::Float(v) => format!("'{v}'"),
            Tok::Str(_) => "a string".into(),
            Tok::Ident(s) => format!("'{s}'"),
            Tok::Punct(s) => format!("'{s}'"),
            Tok::Newline => "end of line".into(),
            Tok::Eof => "end of file".into(),
        }
    }

    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(x) if *x == p)
    }

    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Ident(x) if x == k)
    }

    fn eat(&mut self, p: &str) -> bool {
        let hit = self.is(p);
        if hit {
            self.bump();
        }
        hit
    }

    fn eat_kw(&mut self, k: &str) -> bool {
        let hit = self.is_kw(k);
        if hit {
            self.bump();
        }
        hit
    }

    fn expect(&mut self, p: &str) -> R<()> {
        if self.eat(p) {
            Ok(())
        } else {
            self.err(format!("expected '{p}', found {}", self.found()))
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline | Tok::Punct(";")) {
            self.bump();
        }
    }

    fn name(&mut self, what: &str) -> R<String> {
        match self.peek() {
            Tok::Ident(s) if !KEYWORDS.contains(&s.as_str()) => {
                let s = s.clone();
                self.bump();
                Ok(s)
            }
            _ => self.err(format!("expected {what}, found {}", self.found())),
        }
    }

    /// The whole-program name of something this file defines: `name`, or `module.name`.
    fn full(&self, name: String) -> String {
        if self.names.own.contains(&name) { format!("{}.{name}", self.names.module) } else { name }
    }

    /// After `word`: if it is an imported module, reads `.name` and gives `word.name`.
    fn qualified(&mut self, word: String) -> R<String> {
        if !self.names.imports.contains(&word) || !self.is(".") || self.spaced() {
            return Ok(word);
        }
        self.bump();
        Ok(format!("{word}.{}", self.name("a name")?))
    }

    /// A type named in a module must be its own, or say which module it is from.
    fn type_name(&self, name: String) -> R<String> {
        if self.names.generics.contains(&name) {
            return Ok(name);
        }
        let built_in = matches!(name.as_str(), "int" | "float" | "bool" | "str");
        if self.names.module.is_empty() || built_in || name.contains('.') || self.names.own.contains(&name) {
            Ok(self.full(name))
        } else {
            self.err(format!("unknown type '{name}'"))
        }
    }

    /// The name of a new variable.
    fn variable(&mut self, what: &str) -> R<String> {
        if let Tok::Ident(s) = self.peek()
            && self.names.imports.contains(s)
        {
            return self.err(format!("'{s}' is a module here; use another name"));
        }
        self.name(what)
    }

    fn items(&mut self, prog: &mut Program, os: &[&str], inside_os: bool) -> R<()> {
        loop {
            self.skip_newlines();
            if *self.peek() == Tok::Eof || (inside_os && self.is("}")) {
                return Ok(());
            }
            let start = self.pos;
            match self.item(prog, os) {
                Ok(()) => {}
                Err(e) if self.prelude => return Err(e),
                Err(e) => self.skip_over(start, e)?,
            }
        }
    }

    fn item(&mut self, prog: &mut Program, os: &[&str]) -> R<()> {
        {
            if !self.prelude && self.is_kw("import") && matches!(self.peek_at(1), Tok::Str(_)) {
                self.bump();
                self.bump();
                self.end_of_stmt()?;
            } else if self.is_kw("fn") {
                prog.funcs.push(self.func()?);
            } else if self.is_kw("export") {
                self.bump();
                if !self.is_kw("fn") {
                    return self.err("'export' goes before 'fn'");
                }
                let mut f = self.func()?;
                // Only the file being built offers things to Python.
                f.exported = self.names.module.is_empty();
                prog.funcs.push(f);
            } else if self.is_kw("type") {
                prog.records.push(self.record()?);
            } else if self.is_kw("enum") && matches!(self.peek_at(1), Tok::Ident(_)) {
                prog.records.push(self.enum_()?);
            } else if self.is_kw("extern") {
                let e = self.extern_()?;
                prog.externs.push(e);
            } else if self.prelude && self.is_kw("os") {
                self.bump();
                let mut names = Vec::new();
                while let Tok::Str(parts) = self.peek() {
                    if let [Part::Lit(s)] = &parts[..] {
                        names.push(s.clone());
                    }
                    self.bump();
                }
                self.expect("{")?;
                if names.iter().any(|n| os.contains(&n.as_str())) {
                    self.items(prog, os, true)?;
                    self.expect("}")?;
                } else {
                    let mut depth = 1;
                    while depth > 0 {
                        match self.bump() {
                            Tok::Punct("{") => depth += 1,
                            Tok::Punct("}") => depth -= 1,
                            Tok::Eof => return self.err("'os' block is not closed"),
                            _ => {}
                        }
                    }
                }
            } else if !self.names.module.is_empty() {
                prog.module_consts.push(self.module_const()?);
                self.end_of_stmt()?;
            } else {
                let s = self.stmt()?;
                prog.main.push(s);
                self.end_of_stmt()?;
            }
        }
        Ok(())
    }

    /// The one thing a module may say at top level: `name := $ value`.
    fn module_const(&mut self) -> R<Stmt> {
        let (line, col) = self.here();
        let only = "a module only defines things; its constants are written 'name := $ value'";
        let fail = || Error::new(line, col, only.into());
        if !matches!(self.peek(), Tok::Ident(_)) || !matches!(self.peek_at(1), Tok::Punct(":=" | ":")) {
            return Err(fail());
        }
        match self.stmt()? {
            Stmt::Let { name, ann, value, line, col } if matches!(value.kind, ExprKind::Comptime(_)) => {
                Ok(Stmt::Let { name: format!("{}.{name}", self.names.module), ann, value, line, col })
            }
            _ => Err(fail()),
        }
    }

    fn end_of_stmt(&mut self) -> R<()> {
        match self.peek() {
            Tok::Newline | Tok::Eof | Tok::Punct(";" | "}" | ">]") => Ok(()),
            _ => {
                let (line, col) = self.here();
                let len = if let Tok::Ident(n) = self.peek() { n.chars().count() } else { 1 };
                Err(Error::new(line, col, format!("expected end of line, found {}", self.found())).len(len).help("write one statement on each line, or separate them with ';'"))
            }
        }
    }

    fn func(&mut self) -> R<Func> {
        let line = self.here().0;
        self.bump();
        let name = self.name("a function name")?;
        let name = self.full(name);
        let generics = self.type_params()?;
        self.names.generics = generics.clone();
        let (params, ret, body) = self.signature_and_body(true)?;
        let params = params.into_iter().filter_map(|(name, ty)| Some((name, ty?))).collect();
        self.names.generics.clear();
        let module = self.names.module.clone();
        Ok(Func { name, params, ret, body, line, prelude: self.prelude, exported: false, module, generics, unread: None })
    }

    /// `(a: int) -> int { ... }`, for functions and closures.
    #[allow(clippy::type_complexity)]
    fn signature_and_body(&mut self, typed: bool) -> R<(Vec<(String, Option<TyExpr>)>, Option<TyExpr>, Vec<Stmt>)> {
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.eat(")") {
            self.skip_newlines();
            let p = self.variable("a parameter name")?;
            if self.is(":") || typed {
                self.expect(":").map_err(|e| e.help(format!("say what '{p}' is, as in {p}: int")))?;
                params.push((p, Some(self.type_expr()?)));
            } else {
                params.push((p, None));
            }
            self.skip_newlines();
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        let ret = if self.eat("->") { Some(self.type_expr()?) } else { None };
        Ok((params, ret, self.braces()?))
    }

    /// `<T, U>` after the name of a function or type, or nothing.
    fn type_params(&mut self) -> R<Vec<String>> {
        let mut generics = Vec::new();
        if self.eat("<") {
            loop {
                let t = self.name("a type parameter")?;
                if !t.starts_with(|c: char| c.is_uppercase()) {
                    return self.err(format!("type parameters start with a capital letter: '{t}'"));
                }
                generics.push(t);
                if !self.eat(",") {
                    break;
                }
            }
            self.close_angle()?;
        }
        Ok(generics)
    }

    /// The `>` that ends a list of types; `>>` and `>]` begin with one.
    fn close_angle(&mut self) -> R<()> {
        let t = &mut self.toks[self.pos];
        let rest = match t.tok {
            Tok::Punct(">>") => ">",
            Tok::Punct(">]") => "]",
            _ => return self.expect(">"),
        };
        t.tok = Tok::Punct(rest);
        t.col += 1;
        Ok(())
    }

    fn record(&mut self) -> R<Record> {
        let line = self.here().0;
        self.bump();
        let name = self.name("a type name")?;
        if !name.starts_with(|c: char| c.is_uppercase()) {
            return self.err(format!("type names start with a capital letter: '{name}'"));
        }
        let generics = self.type_params()?;
        self.names.generics = generics.clone();
        self.expect("{")?;
        let mut fields = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat("}") {
                break;
            }
            let f = self.name("a field name")?;
            self.expect(":")?;
            fields.push((f, self.type_expr()?));
            self.eat(",");
        }
        self.names.generics.clear();
        let name = self.full(name);
        Ok(Record { name, fields, variants: Vec::new(), line, generics })
    }

    /// `enum Name { A, B(int, str) }`
    fn enum_(&mut self) -> R<Record> {
        let line = self.here().0;
        self.bump();
        let name = self.name("a type name")?;
        if !name.starts_with(|c: char| c.is_uppercase()) {
            return self.err(format!("type names start with a capital letter: '{name}'"));
        }
        let generics = self.type_params()?;
        self.names.generics = generics.clone();
        self.expect("{")?;
        let mut variants = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat("}") {
                break;
            }
            let v = self.name("a variant name")?;
            let mut holds = Vec::new();
            if self.eat("(") {
                loop {
                    holds.push(self.type_expr()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(")")?;
            }
            variants.push((v, holds));
            self.eat(",");
        }
        if variants.is_empty() {
            return Err(Error::new(line, 1, "an enum needs at least one variant".into()));
        }
        self.names.generics.clear();
        let name = self.full(name);
        Ok(Record { name, fields: Vec::new(), variants, line, generics })
    }

    /// `extern "lib" "symbol" fn name(a: int, b: int) -> int`
    fn extern_(&mut self) -> R<Extern> {
        self.bump();
        let text = |p: &mut Parser| -> R<String> {
            match p.bump() {
                Tok::Str(parts) => match &parts[..] {
                    [Part::Lit(s)] => Ok(s.clone()),
                    _ => p.err("expected a plain string"),
                },
                _ => p.err("expected a string"),
            }
        };
        let lib = text(self)?;
        let symbol = text(self)?;
        if !self.eat_kw("fn") {
            return self.err("expected 'fn'");
        }
        let name = self.name("a function name")?;
        let name = self.full(name);
        self.expect("(")?;
        let is_float = |t: &TyExpr| matches!(t, TyExpr::Name(n, _) if n == "float");
        let (mut params, mut float_params) = (0, 0u32);
        while !self.eat(")") {
            self.name("a parameter name")?;
            self.expect(":")?;
            if is_float(&self.type_expr()?) {
                if params >= 32 || float_params.count_ones() == 8 {
                    return self.err("an extern takes at most 8 float values");
                }
                float_params |= 1 << params;
            }
            params += 1;
            self.eat(",");
        }
        let returns = self.eat("->");
        let float_ret = returns && is_float(&self.type_expr()?);
        Ok(Extern { name, lib, symbol, params, float_params, returns, float_ret })
    }

    fn type_expr(&mut self) -> R<TyExpr> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return self.err("code is nested too deeply");
        }
        let mut t = self.plain_type()?;
        self.nest -= 1;
        if self.eat("?") {
            t = TyExpr::Opt(Box::new(t));
        }
        Ok(t)
    }

    fn plain_type(&mut self) -> R<TyExpr> {
        if self.eat("(") {
            let mut parts = vec![self.type_expr()?];
            while self.eat(",") {
                parts.push(self.type_expr()?);
            }
            self.expect(")")?;
            return Ok(if parts.len() == 1 { parts.remove(0) } else { TyExpr::Tuple(parts) });
        }
        if self.eat("[") {
            let inner = self.type_expr()?;
            self.expect("]")?;
            return Ok(TyExpr::List(Box::new(inner)));
        }
        let at = self.here().0;
        if self.eat_kw("fn") {
            self.expect("(")?;
            let mut params = Vec::new();
            while !self.eat(")") {
                params.push(self.type_expr()?);
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
            let ret = if self.eat("->") { Some(Box::new(self.type_expr()?)) } else { None };
            return Ok(TyExpr::Fn(params, ret, at));
        }
        if self.eat("{") {
            let key = self.type_expr()?;
            self.expect(":")?;
            let value = self.type_expr()?;
            self.expect("}")?;
            return Ok(TyExpr::Map(Box::new(key), Box::new(value)));
        }
        let line = self.here().0;
        let name = self.name("a type")?;
        let name = self.qualified(name)?;
        let name = self.type_name(name)?;
        if !self.eat("<") {
            return Ok(TyExpr::Name(name, line));
        }
        let mut args = Vec::new();
        loop {
            args.push(self.type_expr()?);
            if !self.eat(",") {
                break;
            }
        }
        self.close_angle()?;
        Ok(TyExpr::Apply(name, args, line))
    }

    fn braces(&mut self) -> R<Vec<Stmt>> {
        self.skip_newlines();
        let open = self.here();
        self.expect("{")?;
        // Said once, by the innermost block that is left open.
        self.body("}").map_err(|e| if e.msg.ends_with("before end of file") && e.also.is_none() { e.also(open.0, open.1, "this '{' is never closed") } else { e })
    }

    fn body(&mut self, close: &str) -> R<Vec<Stmt>> {
        let mut out = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(close) {
                return Ok(out);
            }
            if *self.peek() == Tok::Eof {
                return self.err(format!("expected '{close}' before end of file"));
            }
            let start = self.pos;
            match self.stmt().and_then(|s| self.end_of_stmt().map(|_| s)) {
                Ok(s) => out.push(s),
                Err(e) if self.prelude => return Err(e),
                Err(e) => self.skip_over(start, e)?,
            }
        }
    }

    /// Note a mistake and move to where the next statement can start: the end of the line the bad
    /// one began on, or of the braces it opened. Gives up after enough of them.
    fn skip_over(&mut self, start: usize, e: Error) -> R<()> {
        let e = self.habit(start, e);
        self.errors.push(e);
        if self.errors.len() >= crate::MOST_ERRORS {
            return Err(self.errors.remove(0));
        }
        let col = self.toks[start].col;
        // The mistake was found at the start of a line: that line is where to go on.
        if self.pos > start && self.toks[self.pos - 1].tok == Tok::Newline && self.toks[self.pos].col <= col {
            return Ok(());
        }
        let mut depth = 0i32;
        let mut i = start;
        while i < self.toks.len() {
            match &self.toks[i].tok {
                Tok::Punct("{" | "(" | "[" | "[<") => depth += 1,
                Tok::Punct("}" | ")" | "]" | ">]") => {
                    depth -= 1;
                    // The end of the block this statement was in.
                    if depth < 0 && i >= self.pos {
                        break;
                    }
                }
                Tok::Newline if i >= self.pos => {
                    if depth <= 0 {
                        break;
                    }
                    // An opener that was never closed must not swallow the rest of the file: a
                    // line that starts no deeper than the bad statement did is a new one.
                    let next = &self.toks[(i + 1).min(self.toks.len() - 1)];
                    let closer = matches!(next.tok, Tok::Punct("}" | ")" | "]" | ">]"));
                    if (next.col < col && matches!(next.tok, Tok::Punct("}"))) || (next.col <= col && !closer) {
                        break;
                    }
                }
                Tok::Eof => break,
                _ => {}
            }
            i += 1;
        }
        self.pos = i.max(start + 1).min(self.toks.len() - 1);
        Ok(())
    }

    /// A mistake in the statement at `start` that comes from the habits of another language says how
    /// BackTape writes it. Only asked when something is wrong, so no working program can meet it.
    fn habit(&self, start: usize, e: Error) -> Error {
        let tok = |i: usize| &self.toks[i.min(self.toks.len() - 1)];
        let word = |i: usize| if let Tok::Ident(w) = &tok(i).tok { w.as_str() } else { "" };
        let is = |i: usize, p: &str| matches!(tok(i).tok, Tok::Punct(x) if x == p);
        let say = |i: usize, len: usize, msg: String, help: &str| Error::new(tok(i).line, tok(i).col, msg).len(len).help(help);
        let first = word(start);
        let name = if word(start + 1) == "mut" { start + 2 } else { start + 1 };
        if matches!(first, "let" | "const" | "var") && !word(name).is_empty() && (is(name + 1, "=") || is(name + 1, ":") || is(name + 1, ":=")) {
            return say(start, first.len(), format!("BackTape has no '{first}'"), &format!("write '{} := ...' to make a variable", word(name)));
        }
        if matches!(first, "def" | "func" | "function" | "fun") && !word(start + 1).is_empty() && is(start + 2, "(") {
            return say(start, first.len(), format!("BackTape has no '{first}'"), &format!("write 'fn {}(a: int) -> int {{ ... }}'", word(start + 1)));
        }
        // Where the mistake was found, or the start of the statement.
        let at = self.toks.iter().position(|t| (t.line, t.col) == (e.line, e.col)).unwrap_or(start);
        if let Some(i) = [start, at].into_iter().find(|i| matches!(word(*i), "elif" | "elsif" | "elseif")) {
            return say(i, word(i).len(), format!("BackTape has no '{}'", word(i)), "write 'else if'");
        }
        for sign in ["+", "-"] {
            if !first.is_empty() && is(start + 1, sign) && is(start + 2, sign) && !tok(start + 2).space && (at == start + 2 || at == start + 3) {
                return say(start + 1, 2, format!("BackTape has no '{sign}{sign}'"), &format!("write '{first} {sign}= 1'"));
            }
            // Inside a larger statement the mistake is found at the second sign, or after it.
            if let Some(i) = [at.wrapping_sub(1), at.wrapping_sub(2)].into_iter().find(|i| *i > start && *i < at && is(*i, sign) && is(*i + 1, sign) && !tok(*i + 1).space) {
                return say(i, 2, format!("BackTape has no '{sign}{sign}'"), &format!("'{sign}= 1' changes a variable, as a statement of its own"));
            }
        }
        for (sign, name) in [("&", "and"), ("|", "or")] {
            if at > start + 1 && is(at - 1, sign) && is(at, sign) && !tok(at).space {
                return say(at - 1, 2, format!("BackTape has no '{sign}{sign}'"), &format!("write '{name}'"));
            }
        }
        if at > start && is(at, "?") && !matches!(tok(at + 1).tok, Tok::Newline | Tok::Eof) {
            return say(at, 1, "BackTape has no '? :'".into(), "write 'if a > b { a } else { b }', which is a value too");
        }
        if is(at, "->") && e.msg.starts_with("expected '=>'") {
            return e.help_if_none("an arm of a 'match' is written 'value => result'");
        }
        if (start..at).any(|i| word(i) == "match") && (is(at, "=>") && e.msg.starts_with("expected '='") || word(at) == "else" && is(at - 1, ",")) {
            return say(at, if is(at, "=>") { 2 } else { 4 }, "no comma goes between the arms of a 'match'".into(), "put each arm on its own line");
        }
        if is(at, ":") && e.msg.starts_with("expected '{'") {
            return e.help_if_none("a block goes between '{' and '}'");
        }
        e
    }

    fn stmt(&mut self) -> R<Stmt> {
        let (line, col) = self.here();
        if self.eat_kw("while") {
            let cond = self.expr()?;
            return Ok(Stmt::While { cond, body: self.braces()? });
        }
        if self.eat_kw("for") {
            let mut var = self.variable("a loop variable")?;
            let mut place = None;
            if self.eat(",") {
                let second = self.variable("a second loop variable")?;
                if second == var {
                    return self.err(format!("the loop needs two different names, not '{var}' twice"));
                }
                place = Some(std::mem::replace(&mut var, second));
            }
            if !self.eat_kw("in") {
                return self.err("expected 'in'");
            }
            let iter = self.iter()?;
            if place.is_some() {
                let one = match &iter {
                    Iter::Range(..) => Some("a range"),
                    Iter::List(e) if matches!(&e.kind, ExprKind::Call(n, _) if n == "lines!" || n == "chunks!") => Some("a file"),
                    Iter::List(_) => None,
                };
                if let Some(what) = one {
                    return Err(Error::new(line, col, format!("a loop over {what} has one name")).len(3).help("two names are for lists and text (position, value) and maps (key, value)"));
                }
            }
            if let Iter::List(e) = &iter
                && let ExprKind::Call(name, args) = &e.kind
                && (name == "lines!" && args.len() == 1 || name == "chunks!" && args.len() == 2)
            {
                // A loop over a file is a `while` that takes the next piece, so that the whole
                // file never has to be in memory.
                if !matches!(args[0].kind, ExprKind::Var(_)) {
                    return self.err(format!("'{name}' needs the name of an open file"));
                }
                let (line, col) = (e.line, e.col);
                let (more, take) = if name == "lines!" { ("__f_more!", "__f_line!") } else { ("__f_more!", "__f_chunk!") };
                let cond = Expr::new(ExprKind::Call(more.into(), vec![args[0].clone()]), line, col);
                let value = Expr::new(ExprKind::Call(take.into(), args.clone()), line, col);
                // Each trip is a rewind block, so the piece is given back before the next is read.
                let mut once = vec![Stmt::Let { name: var, ann: None, value, line, col }];
                once.extend(self.braces()?);
                let body = vec![Stmt::Expr(Expr::new(ExprKind::Rewind(once), line, col))];
                return Ok(Stmt::While { cond, body });
            }
            return Ok(Stmt::For { place, var, iter, body: self.braces()? });
        }
        if self.eat_kw("with") {
            let var = self.variable("a name for the file")?;
            self.expect(":=")?;
            let opener = self.expr()?;
            let fail = if self.eat_kw("else") { Some(self.braces()?) } else { None };
            return Ok(Stmt::With { var, opener, fail, body: self.braces()?, line });
        }
        if self.eat_kw("break") {
            return Ok(Stmt::Break(line));
        }
        if self.eat_kw("continue") {
            return Ok(Stmt::Continue(line));
        }
        if self.eat_kw("return") {
            let value = match self.peek() {
                Tok::Newline | Tok::Eof | Tok::Punct(";" | "}" | ">]") => None,
                // `1 => return  2 => x` on one line: the 2 is the next arm.
                _ if self.starts_arm() => None,
                _ => Some(self.values()?),
            };
            return Ok(Stmt::Return(value, line));
        }
        // `name := value` and `name: Type := value`
        if matches!(self.peek(), Tok::Ident(_)) && matches!(self.peek_at(1), Tok::Punct(":=" | ":")) {
            let name = self.variable("a variable name")?;
            if name.ends_with('!') {
                return self.err("variable names cannot end with '!'");
            }
            let ann = if self.eat(":") { Some(self.type_expr()?) } else { None };
            self.expect(":=")?;
            let value = self.expr()?;
            return Ok(Stmt::Let { name, ann, value, line, col });
        }
        let e = self.expr()?;
        if self.is(",") {
            return self.unpack(e, line);
        }
        let op = match self.peek() {
            Tok::Punct("=") => None,
            Tok::Punct("+=") => Some(BinOp::Add),
            Tok::Punct("-=") => Some(BinOp::Sub),
            Tok::Punct("*=") => Some(BinOp::Mul),
            Tok::Punct("**=") => {
                self.bump();
                if !matches!(e.kind, ExprKind::Var(_) | ExprKind::Index(..) | ExprKind::Field(..)) {
                    return Err(Error::new(e.line, e.col, "cannot assign to this".into()));
                }
                // x **= n is x = x ** n
                let n = self.expr()?;
                let value = Expr::new(ExprKind::Call(format!("{BUILT_IN}pow"), vec![e.clone(), n]), e.line, e.col);
                return Ok(Stmt::Assign { target: e, op: None, value, line });
            }
            Tok::Punct("/=") => Some(BinOp::Div),
            Tok::Punct("%=") => Some(BinOp::Rem),
            Tok::Punct("&=") => Some(BinOp::BitAnd),
            Tok::Punct("|=") => Some(BinOp::BitOr),
            Tok::Punct("^=") => Some(BinOp::BitXor),
            _ => return Ok(Stmt::Expr(e)),
        };
        self.bump();
        if !matches!(e.kind, ExprKind::Var(_) | ExprKind::Index(..) | ExprKind::Field(..)) {
            let slice = matches!(&e.kind, ExprKind::Call(n, _) if n == "__slice");
            let e = Error::new(e.line, e.col, "cannot assign to this".into());
            return Err(if slice { e.help("a slice is a copy; change the list one element at a time") } else { e });
        }
        Ok(Stmt::Assign { target: e, op, value: self.expr()?, line })
    }

    /// `a, b := value` and `a, b = x, y`, after the first target.
    fn unpack(&mut self, first: Expr, line: u32) -> R<Stmt> {
        let mut targets = vec![first];
        while self.eat(",") {
            targets.push(self.expr()?);
        }
        let declare = self.eat(":=");
        if !declare {
            self.expect("=")?;
        }
        for t in &targets {
            let ok = match &t.kind {
                ExprKind::Var(n) => !n.ends_with('!'),
                ExprKind::Index(..) | ExprKind::Field(..) => !declare,
                _ => false,
            };
            if !ok {
                return Err(Error::new(t.line, t.col, "cannot assign to this".into()));
            }
        }
        Ok(Stmt::Unpack { targets, declare, value: self.values()?, line })
    }

    /// One value, or several separated by commas, which make a tuple.
    fn values(&mut self) -> R<Expr> {
        let first = self.expr()?;
        if !self.is(",") {
            return Ok(first);
        }
        let (line, col) = (first.line, first.col);
        let mut items = vec![first];
        while self.eat(",") {
            self.skip_newlines();
            items.push(self.expr()?);
        }
        Ok(Expr::new(ExprKind::Tuple(items), line, col))
    }

    fn iter(&mut self) -> R<Iter> {
        let a = self.expr()?;
        if self.eat("..") {
            Ok(Iter::Range(Box::new(a), Box::new(self.expr()?)))
        } else {
            Ok(Iter::List(Box::new(a)))
        }
    }

    pub fn expr(&mut self) -> R<Expr> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return self.err("code is nested too deeply");
        }
        let e = self.binary(0);
        self.nest -= 1;
        e
    }

    fn binary(&mut self, min: u8) -> R<Expr> {
        let mut lhs = self.unary()?;
        // A long chain builds a deep tree, which later stages walk by recursion.
        let mut chain = 0;
        loop {
            // `??` sits between comparisons and arithmetic, and groups to the right.
            let (op, prec) = match self.peek() {
                Tok::Ident(s) if s == "or" => (Some(BinOp::Or), 1),
                Tok::Ident(s) if s == "and" => (Some(BinOp::And), 2),
                Tok::Punct("==") => (Some(BinOp::Eq), 4),
                Tok::Punct("!=") => (Some(BinOp::Ne), 4),
                Tok::Punct("<") => (Some(BinOp::Lt), 4),
                Tok::Punct("<=") => (Some(BinOp::Le), 4),
                Tok::Punct(">") => (Some(BinOp::Gt), 4),
                Tok::Punct(">=") => (Some(BinOp::Ge), 4),
                Tok::Punct("??") => (None, 5),
                Tok::Punct("|") => (Some(BinOp::BitOr), 6),
                Tok::Punct("^") => (Some(BinOp::BitXor), 7),
                Tok::Punct("&") => (Some(BinOp::BitAnd), 8),
                Tok::Punct("<<") => (Some(BinOp::Shl), 9),
                Tok::Punct(">>") => (Some(BinOp::Shr), 9),
                Tok::Punct("+") => (Some(BinOp::Add), 10),
                // `1 => n  -1 => x` on one line: the -1 is the next arm.
                Tok::Punct("-") if self.starts_arm() => return Ok(lhs),
                Tok::Punct("-") => (Some(BinOp::Sub), 10),
                Tok::Punct("*") => (Some(BinOp::Mul), 11),
                Tok::Punct("/") => (Some(BinOp::Div), 11),
                Tok::Punct("%") => (Some(BinOp::Rem), 11),
                _ => return Ok(lhs),
            };
            if prec < min {
                return Ok(lhs);
            }
            let (line, col) = self.here();
            self.bump();
            // An operator at the end of a line continues on the next one.
            while *self.peek() == Tok::Newline {
                self.bump();
            }
            chain += 1;
            if chain > MAX_NEST * 10 {
                return self.err("expression is too long");
            }
            lhs = match op {
                Some(op) => {
                    let rhs = self.binary(prec + 1)?;
                    Expr::new(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), line, col)
                }
                None => {
                    self.nest += 1;
                    if self.nest > MAX_NEST {
                        return self.err("code is nested too deeply");
                    }
                    let rhs = self.binary(prec)?;
                    self.nest -= 1;
                    Expr::new(ExprKind::Else(Box::new(lhs), Box::new(rhs)), line, col)
                }
            };
        }
    }

    fn unary(&mut self) -> R<Expr> {
        let (line, col) = self.here();
        let op = match self.peek() {
            Tok::Punct("-") => UnOp::Neg,
            Tok::Punct("~") => UnOp::BitNot,
            Tok::Ident(s) if s == "not" => {
                self.bump();
                self.nest += 1;
                if self.nest > MAX_NEST {
                    return self.err("code is nested too deeply");
                }
                let e = self.binary(4)?;
                self.nest -= 1;
                return Ok(Expr::new(ExprKind::Unary(UnOp::Not, Box::new(e)), line, col));
            }
            Tok::Punct("$") => {
                self.bump();
                let e = self.expr()?;
                return Ok(Expr::new(ExprKind::Comptime(Box::new(e)), line, col));
            }
            _ => return self.power(),
        };
        self.bump();
        self.nest += 1;
        if self.nest > MAX_NEST {
            return self.err("code is nested too deeply");
        }
        let e = self.unary()?;
        self.nest -= 1;
        Ok(Expr::new(ExprKind::Unary(op, Box::new(e)), line, col))
    }

    /// `a ** b` is `pow(a, b)`. It groups to the right and binds tighter than a minus on its left:
    /// `-2 ** 2` is `-(2 ** 2)`, and `2 ** -1` is allowed.
    fn power(&mut self) -> R<Expr> {
        let base = self.postfix()?;
        if !self.is("**") {
            return Ok(base);
        }
        let (line, col) = self.here();
        self.bump();
        self.skip_newlines();
        let exp = self.unary()?;
        Ok(Expr::new(ExprKind::Call(format!("{BUILT_IN}pow"), vec![base, exp]), line, col))
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let (line, col) = self.here();
            if self.is("[") && !self.spaced() {
                self.bump();
                self.skip_newlines();
                let i = if self.is("..") { Expr::new(ExprKind::Int(0), line, col) } else { self.expr()? };
                self.skip_newlines();
                // `xs[a..b]`, where either end may be left out.
                if self.eat("..") {
                    let mut args = vec![e, i];
                    self.skip_newlines();
                    if !self.is("]") {
                        args.push(self.expr()?);
                        self.skip_newlines();
                    }
                    self.expect("]")?;
                    e = Expr::new(ExprKind::Call("__slice".into(), args), line, col);
                    continue;
                }
                self.expect("]")?;
                e = Expr::new(ExprKind::Index(Box::new(e), Box::new(i)), line, col);
            } else if self.is(".") {
                self.bump();
                // A mistake in a field or method is shown under its name, not under the dot.
                let (line, col) = self.here();
                // `pair.0`; a `(` after it calls the function that the part is.
                if let Tok::Int(n) = *self.peek()
                    && !self.spaced()
                {
                    self.bump();
                    e = Expr::new(ExprKind::Field(Box::new(e), n.to_string()), line, col);
                    continue;
                }
                let name = self.name("a field or method name")?;
                if self.is("(") && !self.spaced() {
                    let mut args = vec![e];
                    args.extend(self.call_args()?);
                    let full = self.full(name.clone());
                    e = Expr::new(ExprKind::Method { name, full, args }, line, col);
                } else {
                    e = Expr::new(ExprKind::Field(Box::new(e), name), line, col);
                }
            } else if self.is("(") && !self.spaced() {
                let args = self.call_args()?;
                e = Expr::new(ExprKind::Invoke(Box::new(e), args), line, col);
            } else {
                return Ok(e);
            }
        }
    }

    fn call_args(&mut self) -> R<Vec<Expr>> {
        self.expect("(")?;
        let mut args = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(")") {
                return Ok(args);
            }
            args.push(self.expr()?);
            self.skip_newlines();
            if !self.eat(",") {
                if self.eat(")") {
                    return Ok(args);
                }
                let e = Error::new(self.here().0, self.here().1, format!("expected ')', found {}", self.found()));
                // Another value straight after one is most often a forgotten comma.
                let another = !matches!(self.peek(), Tok::Newline | Tok::Eof | Tok::Punct(_));
                return Err(if another { e.help("a comma may be missing between two values") } else { e });
            }
        }
    }

    /// Is the next thing an arm of a `match`: `1, -2 =>`, `"a" =>`, `Red =>` or `Circle(r) =>`?
    fn starts_arm(&self) -> bool {
        let is = |i: usize, p: &str| matches!(self.peek_at(i), Tok::Punct(x) if *x == p);
        let mut i = 0;
        loop {
            if is(i, "-") && matches!(self.peek_at(i + 1), Tok::Int(_)) {
                i += 1;
            }
            if !matches!(self.peek_at(i), Tok::Int(_) | Tok::Str(_) | Tok::Ident(_)) {
                return false;
            }
            i += 1;
            if is(i, "(") {
                while matches!(self.peek_at(i), Tok::Punct("(" | ",") | Tok::Ident(_)) {
                    i += 1;
                }
                i += 1;
            }
            if is(i, "=>") {
                return true;
            }
            if !is(i, ",") {
                return false;
            }
            i += 1;
        }
    }

    /// Does the next token start a command-style argument (`print! x`, `sum xs`)?
    fn starts_argument(&self, effect: bool) -> bool {
        // `1 => x  2 => y` on one line is two arms, not `x` called with 2.
        if !self.spaced() || self.starts_arm() {
            return false;
        }
        match self.peek() {
            Tok::Int(_) | Tok::Float(_) | Tok::Str(_) => true,
            Tok::Ident(s) => {
                // `sum each ...` reads well for any name; the rest only after an effect.
                !KEYWORDS.contains(&s.as_str())
                    || matches!(s.as_str(), "each" | "gpu")
                    || effect && matches!(s.as_str(), "true" | "false" | "not" | "if" | "match")
            }
            Tok::Punct("(" | "[<" | "$") => effect,
            Tok::Punct("[") => effect,
            // `print! -x`, but not `x - 1`
            Tok::Punct("-") => effect && !self.toks[self.pos + 1].space,
            _ => false,
        }
    }

    fn primary(&mut self) -> R<Expr> {
        let (line, col) = self.here();
        let at = |k| Ok(Expr::new(k, line, col));
        match self.peek().clone() {
            Tok::Int(v) => {
                self.bump();
                at(ExprKind::Int(v))
            }
            Tok::Float(v) => {
                self.bump();
                at(ExprKind::Float(v))
            }
            Tok::Str(parts) => {
                self.bump();
                let mut out = Vec::new();
                for part in parts {
                    out.push(match part {
                        Part::Lit(s) => StrPart::Lit(s),
                        Part::Code(code, l, c) => {
                            let names = self.names.clone();
                            let toks = lex(&code, l, c)?;
                            if !self.prelude {
                                ours(&toks)?;
                            }
                            let mut sub = Parser { toks, pos: 0, prelude: self.prelude, nest: self.nest, names, errors: Vec::new() };
                            let mut e = sub.expr()?;
                            if sub.is(":") {
                                let from = (sub.here().1 - c) as usize + 1;
                                let how = match (sub.peek_at(1), sub.peek_at(2), sub.peek_at(3)) {
                                    // Decimals alone may be any way to write a number, as in {x:.0x2}.
                                    (Tok::Punct("."), Tok::Int(n), Tok::Newline | Tok::Eof) => format!(".{n}"),
                                    _ => code.chars().skip(from).collect::<String>(),
                                };
                                e = Self::shown(e, how.trim())?;
                                sub.pos = sub.toks.len() - 1;
                            }
                            if !matches!(sub.peek(), Tok::Newline | Tok::Eof) {
                                return sub.err(format!("unexpected {} inside {{...}}", sub.found()));
                            }
                            StrPart::Expr(Box::new(e))
                        }
                    });
                }
                at(ExprKind::Str(out))
            }
            Tok::Punct("(") => {
                self.bump();
                self.skip_newlines();
                let mut items = vec![self.expr()?];
                self.skip_newlines();
                while self.eat(",") {
                    self.skip_newlines();
                    items.push(self.expr()?);
                    self.skip_newlines();
                }
                self.expect(")")?;
                if items.len() == 1 { Ok(items.remove(0)) } else { at(ExprKind::Tuple(items)) }
            }
            Tok::Punct("[<") => {
                self.bump();
                let body = self.body(">]")?;
                at(ExprKind::Rewind(body))
            }
            Tok::Punct("[") => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    self.skip_newlines();
                    if self.eat("]") {
                        break;
                    }
                    items.push(self.expr()?);
                    // `[value; n]`
                    if items.len() == 1 && self.eat(";") {
                        self.skip_newlines();
                        items.push(self.expr()?);
                        self.skip_newlines();
                        self.expect("]")?;
                        return at(ExprKind::Call("__filled".into(), items));
                    }
                    self.skip_newlines();
                    if !self.eat(",") {
                        self.expect("]")?;
                        break;
                    }
                }
                at(ExprKind::List(items))
            }
            // Blocks are read by `braces`, so a `{` where a value belongs is a map.
            Tok::Punct("{") => {
                self.bump();
                let mut entries = Vec::new();
                loop {
                    self.skip_newlines();
                    if self.eat("}") {
                        break;
                    }
                    let key = self.expr()?;
                    self.expect(":")?;
                    self.skip_newlines();
                    entries.push((key, self.expr()?));
                    self.skip_newlines();
                    if !self.eat(",") {
                        self.expect("}")?;
                        break;
                    }
                }
                at(ExprKind::Map(entries))
            }
            Tok::Ident(word) => match word.as_str() {
                "true" | "false" => {
                    self.bump();
                    at(ExprKind::Bool(word == "true"))
                }
                "if" => self.if_(),
                "each" => self.each(false),
                "gpu" => {
                    self.bump();
                    if !self.is_kw("each") {
                        return self.err("expected 'each' after 'gpu'");
                    }
                    self.each(true)
                }
                "match" => self.match_(),
                "fn" => {
                    self.bump();
                    let (params, ret, body) = self.signature_and_body(false)?;
                    at(ExprKind::Lambda { params, ret, body, captures: Vec::new() })
                }
                k if KEYWORDS.contains(&k) => self.err(format!("unexpected '{k}'")),
                _ => {
                    self.bump();
                    let word = self.qualified(word)?;
                    let effect = word.ends_with('!');
                    if self.is("(") && !self.spaced() {
                        let args = self.call_args()?;
                        return at(ExprKind::Call(self.full(word), args));
                    }
                    let last = word.rsplit('.').next().unwrap_or_default();
                    if last.starts_with(|c: char| c.is_uppercase()) && self.is("{") {
                        let word = self.type_name(word)?;
                        return self.record_literal(word, line, col);
                    }
                    if self.starts_argument(effect) {
                        let mut args = Vec::new();
                        if effect {
                            args.push(self.expr()?);
                            while self.eat(",") {
                                self.skip_newlines();
                                args.push(self.expr()?);
                            }
                        } else {
                            args.push(self.postfix()?);
                            // `assert x > 3` would be `assert(x)` and then `> 3`: say so, not "does not work with (int)".
                            if word == "assert" && matches!(self.peek(), Tok::Punct("==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||" | ",")) {
                                return Err(Error::new(line, col, "'assert' takes only one short value after it".to_string()).len(6).help("put the whole test in brackets: assert(x > 3), assert(x == 4, \"message\")"));
                            }
                        }
                        return at(ExprKind::Call(self.full(word), args));
                    }
                    if effect {
                        return at(ExprKind::Call(self.full(word), Vec::new()));
                    }
                    at(ExprKind::Var(word))
                }
            },
            _ => self.err(format!("expected a value, found {}", self.found())),
        }
    }

    /// What comes after the `:` of `{x:8.2}`: `0` for zeros in front, a width, `.` and decimals, `x` for hexadecimal.
    fn shown(value: Expr, how: &str) -> R<Expr> {
        let (line, col) = (value.line, value.col);
        let fail = |help: &str| Err(Error::new(line, col, "this is not a way to show a value".into()).help(help));
        let all = "a width {n:8}, decimals {x:.2}, both {x:8.2}, zeros in front {n:04}, hexadecimal {n:x}";
        let (rest, hex) = how.strip_suffix('x').map_or((how, false), |r| (r, true));
        let (wide, decimals) = rest.split_once('.').map_or((rest, None), |(w, d)| (w, Some(d)));
        let number = |s: &str, most: i64| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten().filter(|n| *n <= most);
        let call = |name: &str, args: Vec<Expr>| Expr::new(ExprKind::Call(name.into(), args), line, col);
        let int = |n| Expr::new(ExprKind::Int(n), line, col);
        if how.is_empty() || hex && decimals.is_some() {
            return fail(all);
        }
        // How to fill a width: 0 as the type says, 1 in front, 2 in front with zeros.
        let fill = if wide.len() > 1 && wide.starts_with('0') { 2 } else { i64::from(hex || decimals.is_some()) };
        let mut out = value;
        if let Some(d) = decimals {
            let Some(n) = number(d, 30) else { return fail(if number(d, i64::MAX).is_some() { "at most 30 decimals" } else { all }) };
            out = call("__fixed", vec![out, int(n)]);
        }
        if hex {
            out = call("__hex", vec![out]);
        }
        if wide.is_empty() {
            return Ok(out);
        }
        match number(wide, 1000) {
            Some(n) if n > 0 => Ok(call("__pad", vec![out, int(n), int(fill)])),
            _ => fail(if wide.bytes().all(|b| b.is_ascii_digit()) { "a width is 1 to 1000" } else { all }),
        }
    }

    fn record_literal(&mut self, name: String, line: u32, col: u32) -> R<Expr> {
        self.expect("{")?;
        let mut fields = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat("}") {
                break;
            }
            let f = self.name("a field name")?;
            self.expect(":")?;
            fields.push((f, self.expr()?));
            self.skip_newlines();
            if !self.eat(",") {
                self.expect("}")?;
                break;
            }
        }
        Ok(Expr::new(ExprKind::Record(name, fields), line, col))
    }

    fn if_(&mut self) -> R<Expr> {
        let (line, col) = self.here();
        self.bump();
        let cond = self.expr()?;
        let then = self.braces()?;
        // `else` may sit on the next line.
        let mut ahead = 0;
        while *self.peek_at(ahead) == Tok::Newline {
            ahead += 1;
        }
        let mut other = None;
        if matches!(self.peek_at(ahead), Tok::Ident(s) if s == "else") {
            self.pos += ahead;
            self.bump();
            other = Some(if self.is_kw("if") {
                self.nest += 1;
                if self.nest > MAX_NEST {
                    return self.err("too many 'else if'");
                }
                let nested = self.if_()?;
                self.nest -= 1;
                vec![Stmt::Expr(nested)]
            } else {
                self.braces()?
            });
        }
        Ok(Expr::new(ExprKind::If(Box::new(cond), then, other), line, col))
    }

    fn each(&mut self, gpu: bool) -> R<Expr> {
        let (line, col) = self.here();
        self.bump();
        let var = self.variable("a variable name")?;
        if !self.eat_kw("in") {
            return self.err("expected 'in'");
        }
        let source = self.iter()?;
        let filter = if self.eat_kw("where") { Some(Box::new(self.expr()?)) } else { None };
        self.expect("->").map_err(|e| e.help("'each' makes a list, as in each x in xs -> x * 2; to do something with each value, write 'for'"))?;
        self.skip_newlines();
        let body = Box::new(if self.starts_block() { self.block()? } else { self.expr()? });
        Ok(Expr::new(ExprKind::Each { var, source, filter, body, gpu }, line, col))
    }

    /// Whether the `{` here opens statements and not a map: its first line has a `:=`, or no `:`.
    fn starts_block(&self) -> bool {
        if !self.is("{") {
            return false;
        }
        let (mut i, mut deep, mut colon) = (1, 0, false);
        while matches!(self.peek_at(i), Tok::Newline | Tok::Punct(";")) {
            i += 1;
        }
        if matches!(self.peek_at(i), Tok::Punct("}")) {
            return false;
        }
        loop {
            match self.peek_at(i) {
                Tok::Punct("(" | "[" | "{" | "[<") => deep += 1,
                Tok::Punct(")" | "]" | "}" | ">]") if deep > 0 => deep -= 1,
                Tok::Punct(":=") if deep == 0 => return true,
                Tok::Punct(":") if deep == 0 => colon = true,
                Tok::Newline | Tok::Punct(";") if deep == 0 => {
                    let last = i - 1;
                    while matches!(self.peek_at(i), Tok::Newline | Tok::Punct(";")) {
                        i += 1;
                    }
                    if !self.continues(last, i) {
                        return !colon;
                    }
                    continue;
                }
                // A comma says nothing: it may be one of `a, b := f()`, `Pair<int, int>` or a map.
                Tok::Punct("}") if deep == 0 => return !colon,
                Tok::Eof => return !colon,
                _ => {}
            }
            i += 1;
        }
    }

    /// Whether an expression may go on over the line breaks between these two places: behind an operator
    /// or `->`, and before `{` or `else`.
    fn continues(&self, before: usize, after: usize) -> bool {
        let operator = match self.peek_at(before) {
            Tok::Ident(s) => s == "or" || s == "and",
            Tok::Punct(p) => {
                matches!(*p, "==" | "!=" | "<" | "<=" | ">" | ">=" | "??" | "|" | "^" | "&" | "<<" | ">>" | "+" | "-" | "*" | "**" | "/" | "%" | "->")
            }
            _ => false,
        };
        operator || matches!(self.peek_at(after), Tok::Punct("{")) || matches!(self.peek_at(after), Tok::Ident(s) if s == "else")
    }

    /// Statements that end in a value, as one expression: a `match` with only an `else`.
    fn block(&mut self) -> R<Expr> {
        let (line, col) = self.here();
        let mut body = self.braces()?;
        if matches!(&body[..], [Stmt::Expr(_)])
            && let Some(Stmt::Expr(only)) = body.pop()
        {
            return Ok(only);
        }
        Ok(Expr::new(ExprKind::Match(Box::new(Expr::new(ExprKind::Int(0), line, col)), Vec::new(), body), line, col))
    }

    /// `match n { 1, 2 => stmt  3 => { ... }  else => ... }`
    fn match_(&mut self) -> R<Expr> {
        let (line, col) = self.here();
        self.bump();
        let value = self.expr()?;
        self.skip_newlines();
        self.expect("{")?;
        let mut arms = Vec::new();
        // The text of all arms, in order: an arm's keys are then positions in this list.
        let mut texts: Vec<Expr> = Vec::new();
        let mut numbers = false;
        let mut cases: Vec<Case> = Vec::new();
        let mut other = None;
        loop {
            self.skip_newlines();
            if self.eat("}") {
                break;
            }
            let at = self.here().0;
            let mut keys = Vec::new();
            let mut case = None;
            // `Red, Green =>` is one arm for each name.
            let mut also = Vec::new();
            let is_else = self.eat_kw("else");
            if !is_else && matches!(self.peek(), Tok::Ident(_)) {
                let name = self.name("a variant")?;
                let mut binds = Vec::new();
                if self.eat("(") {
                    loop {
                        binds.push(self.variable("a name")?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                }
                while binds.is_empty() && self.eat(",") {
                    also.push(self.name("a variant")?);
                }
                case = Some((name, binds));
            }
            while !is_else && case.is_none() {
                let (l, c) = self.here();
                let neg = self.eat("-");
                match self.bump() {
                    Tok::Int(v) => {
                        numbers = true;
                        keys.push(if neg { v.wrapping_neg() } else { v });
                    }
                    Tok::Str(parts) if !neg => {
                        let [Part::Lit(text)] = &parts[..] else {
                            return Err(Error::new(l, c, "the text of a match arm is fixed; it cannot hold {...}".into()).help("compare with 'if' instead"));
                        };
                        let same = |t: &Expr| matches!(&t.kind, ExprKind::Str(p) if matches!(&p[..], [StrPart::Lit(old)] if old == text));
                        if texts.iter().any(same) {
                            return Err(Error::new(l, c, format!("\"{text}\" already has an arm")));
                        }
                        keys.push(texts.len() as i64);
                        texts.push(Expr::new(ExprKind::Str(vec![StrPart::Lit(text.clone())]), l, c));
                    }
                    _ => return Err(Error::new(l, c, "match arms are whole numbers, text, variant names or 'else'".into())),
                }
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("=>")?;
            let body = if self.is("{") { self.braces()? } else { vec![self.stmt()?] };
            if is_else {
                other = Some(body);
            } else if let Some((name, binds)) = case {
                for name in also {
                    cases.push(Case { name, binds: Vec::new(), body: body.clone(), tag: 0, line: at });
                }
                cases.push(Case { name, binds, body, tag: 0, line: at });
            } else {
                arms.push((keys, body));
            }
        }
        if usize::from(numbers) + usize::from(!texts.is_empty()) + usize::from(!cases.is_empty()) > 1 {
            let e = Error::new(line, col, "a 'match' is over numbers, over text or over names, not a mix".into());
            return Err(if cases.iter().any(|c| c.name == "_") { e.help("the arm for everything else is written 'else => ...'") } else { e });
        }
        if cases.is_empty() {
            let value = if texts.is_empty() {
                value
            } else {
                texts.insert(0, value);
                Expr::new(ExprKind::Call("__text_arm".into(), texts), line, col)
            };
            let other = other.unwrap_or_default();
            return Ok(Expr::new(ExprKind::Match(Box::new(value), arms, other), line, col));
        }
        Ok(Expr::new(ExprKind::Cases(Box::new(value), cases, other), line, col))
    }
}
