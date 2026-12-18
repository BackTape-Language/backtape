//! Tokens into the AST. The whole of Rust's item, expression, pattern and type grammar that a
//! translated program can contain is read; what the translator will not translate (`unsafe`,
//! `dyn`, `async`, raw pointers, ...) is read too, and recorded as a refusal with its line.

use crate::ast::*;
use crate::lexer::{Tok, Token};
use std::collections::HashMap;

pub struct ParseError {
    pub line: u32,
    pub what: String,
}

type R<T> = Result<T, ParseError>;

/// What `#[cfg(...)]` is evaluated against.
#[derive(Clone, Default)]
pub struct Cfg {
    /// `unix`, `debug_assertions`, ... as bare names, and `target_os = "macos"` as pairs.
    pub names: Vec<String>,
    pub pairs: Vec<(String, String)>,
}

impl Cfg {
    pub fn host() -> Cfg {
        let mut c = Cfg::default();
        let (os, family) = match std::env::consts::OS {
            "windows" => ("windows", "windows"),
            os => (os, "unix"),
        };
        c.names.push(family.into());
        c.names.push("debug_assertions".into());
        c.pairs.push(("target_os".into(), os.into()));
        c.pairs.push(("target_family".into(), family.into()));
        c.pairs.push(("target_arch".into(), std::env::consts::ARCH.into()));
        c.pairs.push(("target_pointer_width".into(), "64".into()));
        c.pairs.push(("target_endian".into(), "little".into()));
        c.pairs.push(("panic".into(), "unwind".into()));
        c
    }
}

pub struct Parser<'a> {
    /// The bounds of each `impl Trait` met in the parameter being read, and its number.
    unnamed: Option<Vec<Vec<Path>>>,
    param: usize,
    toks: Vec<Token>,
    pos: usize,
    pub next_id: u32,
    pub refusals: Vec<(u32, String)>,
    cfg: &'a Cfg,
    pub macros: HashMap<String, Vec<(Vec<Token>, Vec<Token>)>>,
    depth: u32,
}

/// A type written as text, for the tables of standard-library signatures.
pub fn parse_type_str(src: &str) -> Option<Type> {
    let toks = crate::lexer::lex(src).ok()?;
    let cfg = Cfg::host();
    let mut p = Parser { toks, pos: 0, next_id: 0, refusals: vec![], cfg: &cfg, macros: HashMap::new(), depth: 0, unnamed: None, param: 0 };
    p.ty().ok()
}

pub struct Parsed {
    pub file: File,
    pub refusals: Vec<(u32, String)>,
}

/// `ids` numbers the nodes and `first_line` is added to every line, so that the files of one
/// program do not share either.
pub fn parse_file(src: &str, cfg: &Cfg, ids: &mut u32, first_line: u32) -> Result<Parsed, ParseError> {
    let mut toks = crate::lexer::lex(src).map_err(|(line, what)| ParseError { line: line + first_line, what })?;
    for t in &mut toks {
        t.line += first_line;
    }
    let mut p = Parser { toks, pos: 0, next_id: *ids, refusals: vec![], cfg, macros: HashMap::new(), depth: 0, unnamed: None, param: 0 };
    // Inner attributes (`#![allow(...)]`) say nothing a translation needs.
    while p.is_p("#") && p.peek_at(1) == &Tok::P("!") {
        p.pos += 2;
        p.skip_group()?;
    }
    let mut items = Vec::new();
    while p.peek() != &Tok::Eof {
        if let Some(item) = p.item()? {
            items.push(item);
        }
    }
    *ids = p.next_id;
    Ok(Parsed { file: File { items }, refusals: p.refusals })
}

impl<'a> Parser<'a> {
    // ---- token access ----

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }
    fn line(&self) -> u32 {
        self.toks[self.pos].line
    }
    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos].tok.clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn is_p(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::P(q) if *q == p)
    }
    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Ident(w) if w == k)
    }
    fn is_open(&self, c: char) -> bool {
        self.peek() == &Tok::Open(c)
    }
    fn is_close(&self, c: char) -> bool {
        self.peek() == &Tok::Close(c)
    }
    fn eat_p(&mut self, p: &str) -> bool {
        let yes = self.is_p(p);
        if yes {
            self.bump();
        }
        yes
    }
    fn eat_kw(&mut self, k: &str) -> bool {
        let yes = self.is_kw(k);
        if yes {
            self.bump();
        }
        yes
    }
    fn eat_open(&mut self, c: char) -> bool {
        let yes = self.is_open(c);
        if yes {
            self.bump();
        }
        yes
    }
    fn fail<T>(&self, what: impl Into<String>) -> R<T> {
        Err(ParseError { line: self.line(), what: what.into() })
    }
    fn expect_p(&mut self, p: &str) -> R<()> {
        if self.eat_p(p) { Ok(()) } else { self.fail(format!("expected '{p}', found {}", self.describe())) }
    }
    fn expect_open(&mut self, c: char) -> R<()> {
        if self.eat_open(c) { Ok(()) } else { self.fail(format!("expected '{c}', found {}", self.describe())) }
    }
    fn expect_close(&mut self, c: char) -> R<()> {
        if self.is_close(c) {
            self.bump();
            Ok(())
        } else {
            self.fail(format!("expected '{c}', found {}", self.describe()))
        }
    }
    fn expect_kw(&mut self, k: &str) -> R<()> {
        if self.eat_kw(k) { Ok(()) } else { self.fail(format!("expected '{k}', found {}", self.describe())) }
    }
    fn describe(&self) -> String {
        match self.peek() {
            Tok::Ident(w) => format!("'{w}'"),
            Tok::P(p) => format!("'{p}'"),
            Tok::Open(c) | Tok::Close(c) => format!("'{c}'"),
            Tok::Eof => "the end of the file".into(),
            Tok::Int(..) | Tok::Float(..) => "a number".into(),
            Tok::Str(_) => "a string".into(),
            Tok::Char(_) => "a character".into(),
            _ => "something else".into(),
        }
    }
    fn ident(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(w) if !is_reserved(&w) => {
                self.bump();
                Ok(w)
            }
            _ => self.fail(format!("expected a name, found {}", self.describe())),
        }
    }
    fn refuse(&mut self, line: u32, what: &str) {
        self.refusals.push((line, what.to_string()));
    }
    fn id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id
    }
    fn expr(&mut self, kind: ExprKind, line: u32) -> Expr {
        Expr { kind, line, id: self.id() }
    }
    fn pat(&mut self, kind: PatKind, line: u32) -> Pat {
        Pat { kind, line, id: self.id() }
    }

    /// A `>` that may be the front of `>>`, `>=` or `>>=`.
    fn eat_gt(&mut self) -> bool {
        match self.peek().clone() {
            Tok::P(">") => {
                self.bump();
                true
            }
            Tok::P(">>") => {
                self.toks[self.pos].tok = Tok::P(">");
                true
            }
            Tok::P(">=") => {
                self.toks[self.pos].tok = Tok::P("=");
                true
            }
            Tok::P(">>=") => {
                self.toks[self.pos].tok = Tok::P(">=");
                true
            }
            _ => false,
        }
    }
    /// A `<` that may be the front of `<<`, as in `Either<<A as B>::C, D>`.
    fn is_lt(&self) -> bool {
        self.is_p("<") || self.is_p("<<")
    }

    /// Takes one `<`, leaving the second of a `<<` in place.
    fn eat_lt(&mut self) {
        if self.is_p("<<") {
            self.toks[self.pos].tok = Tok::P("<");
        } else {
            self.bump();
        }
    }

    /// Skips one balanced group `(...)`, `[...]` or `{...}`, starting at its opener.
    fn skip_group(&mut self) -> R<Vec<Token>> {
        let mut out = Vec::new();
        let mut depth = 0;
        loop {
            let t = self.toks[self.pos].clone();
            match t.tok {
                Tok::Open(_) => depth += 1,
                Tok::Close(_) => depth -= 1,
                Tok::Eof => return self.fail("an unclosed bracket"),
                _ => {}
            }
            self.bump();
            out.push(t);
            if depth == 0 {
                return Ok(out);
            }
        }
    }

    // ---- attributes and cfg ----

    /// Reads `#[...]` attributes. Returns them and whether a `cfg` among them is false.
    fn attrs(&mut self) -> R<(Vec<Attr>, bool)> {
        let mut attrs = Vec::new();
        let mut keep = true;
        while self.is_p("#") && self.peek_at(1) == &Tok::Open('[') {
            self.bump();
            let tokens = self.skip_group()?;
            let inner = &tokens[1..tokens.len() - 1];
            let name = match inner.first().map(|t| &t.tok) {
                Some(Tok::Ident(n)) => n.clone(),
                _ => String::new(),
            };
            let args = inner
                .iter()
                .skip(1)
                .filter_map(|t| if let Tok::Ident(w) = &t.tok { Some(w.clone()) } else { None })
                .collect();
            if name == "cfg" && !self.eval_cfg(&inner[1..]) {
                keep = false;
            }
            if name == "cfg_attr" {
                // `cfg_attr(condition, a, b)` is `a` and `b` when the condition holds, and nothing when not.
                for made in self.cfg_attr(inner) {
                    if made.name == "cfg" && !self.eval_cfg(&made.tokens[1..]) {
                        keep = false;
                    }
                    attrs.push(made);
                }
                continue;
            }
            attrs.push(Attr { name, args, tokens: inner.to_vec() });
        }
        Ok((attrs, keep))
    }

    /// The attributes a `cfg_attr(condition, a, b)` stands for, given its tokens.
    fn cfg_attr(&self, inner: &[Token]) -> Vec<Attr> {
        // Split what is inside the parentheses at the commas that are not inside brackets.
        let (mut parts, mut depth, mut from) = (Vec::new(), 0, 2);
        let end = inner.len().saturating_sub(1);
        for (i, t) in inner.iter().enumerate().take(end).skip(2) {
            match t.tok {
                Tok::Open(_) => depth += 1,
                Tok::Close(_) => depth -= 1,
                Tok::P(",") if depth == 0 => {
                    parts.push(&inner[from..i]);
                    from = i + 1;
                }
                _ => {}
            }
        }
        if from < end {
            parts.push(&inner[from..end]);
        }
        let Some((cond, rest)) = parts.split_first() else { return vec![] };
        let mut test = vec![inner[1].clone()];
        test.extend(cond.iter().cloned());
        test.push(inner[inner.len() - 1].clone());
        if !self.eval_cfg(&test) {
            return vec![];
        }
        rest.iter()
            .filter_map(|toks| {
                let Some(Tok::Ident(name)) = toks.first().map(|t| t.tok.clone()) else { return None };
                let args = toks.iter().skip(1).filter_map(|t| if let Tok::Ident(w) = &t.tok { Some(w.clone()) } else { None }).collect();
                Some(Attr { name, args, tokens: toks.to_vec() })
            })
            .collect()
    }

    /// Evaluates `(...)` of a `cfg`.
    fn eval_cfg(&self, toks: &[Token]) -> bool {
        fn go(cfg: &Cfg, t: &[Token]) -> (bool, usize) {
            // t starts at a predicate
            match t.first().map(|x| &x.tok) {
                Some(Tok::Ident(w)) if matches!(w.as_str(), "all" | "any" | "not") => {
                    let mut i = 2; // skip name and '('
                    let mut results = Vec::new();
                    while i < t.len() && t[i].tok != Tok::Close(')') {
                        let (r, used) = go(cfg, &t[i..]);
                        results.push(r);
                        i += used;
                        if t.get(i).map(|x| &x.tok) == Some(&Tok::P(",")) {
                            i += 1;
                        }
                    }
                    let value = match w.as_str() {
                        "all" => results.iter().all(|r| *r),
                        "any" => results.iter().any(|r| *r),
                        _ => !results.first().copied().unwrap_or(false),
                    };
                    (value, i + 1)
                }
                Some(Tok::Ident(w)) => {
                    if t.get(1).map(|x| &x.tok) == Some(&Tok::P("=")) {
                        let v = match t.get(2).map(|x| &x.tok) {
                            Some(Tok::Str(s)) => s.clone(),
                            _ => String::new(),
                        };
                        (cfg.pairs.iter().any(|(k, val)| k == w && *val == v), 3)
                    } else {
                        (cfg.names.contains(w), 1)
                    }
                }
                _ => (false, 1),
            }
        }
        // toks is `( predicate )`
        if toks.len() < 3 {
            return false;
        }
        go(self.cfg, &toks[1..]).0
    }

    // ---- items ----

    fn item(&mut self) -> R<Option<Item>> {
        let (attrs, keep) = self.attrs()?;
        if !keep {
            // Not built here, so it is not read either: it may use things this translator refuses.
            self.skip_item();
            return Ok(None);
        }
        let line = self.line();
        let public = self.visibility()?;
        let item = self.item_kind(line, &attrs)?;
        Ok(item.map(|kind| Item { line, public, attrs, kind }))
    }

    /// Steps over one item without reading it: up to its `;`, or past its `{ ... }` body.
    fn skip_item(&mut self) {
        // The body of a constant is an expression, so a `{ }` in it does not end the item.
        let mut at = 0;
        if self.is_kw("pub") {
            // `pub(crate)` is four tokens.
            at = if self.peek_at(1) == &Tok::Open('(') { 4 } else { 1 };
        }
        let until_semicolon = match self.peek_at(at) {
            Tok::Ident(w) if w == "static" => true,
            Tok::Ident(w) if w == "const" => !matches!(self.peek_at(at + 1), Tok::Ident(f) if matches!(f.as_str(), "fn" | "unsafe" | "async" | "extern")),
            _ => false,
        };
        while self.peek() != &Tok::Eof {
            match self.peek() {
                Tok::P(";") => {
                    self.bump();
                    return;
                }
                Tok::Open(c) => {
                    let braces = *c == '{';
                    if self.skip_group().is_err() {
                        return;
                    }
                    if braces && !until_semicolon {
                        self.eat_p(";");
                        return;
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn visibility(&mut self) -> R<bool> {
        if self.eat_kw("pub") {
            if self.is_open('(') {
                self.skip_group()?;
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn item_kind(&mut self, line: u32, attrs: &[Attr]) -> R<Option<ItemKind>> {
        // Qualifiers in front of `fn`.
        let mut qualified = false;
        loop {
            if self.is_kw("unsafe") && !matches!(self.peek_at(1), Tok::Open('{')) {
                self.bump();
                self.refuse(line, "unsafe");
                qualified = true;
            } else if self.is_kw("async") {
                self.bump();
                self.refuse(line, "async");
                qualified = true;
            } else if self.is_kw("const") && matches!(self.peek_at(1), Tok::Ident(w) if w == "fn" || w == "unsafe" || w == "async") {
                self.bump();
                qualified = true;
            } else if self.is_kw("extern") {
                self.bump();
                if let Tok::Str(_) = self.peek() {
                    self.bump();
                }
                if self.is_kw("crate") {
                    // `extern crate x;` names a crate the dependency list already knows.
                    while !self.is_p(";") {
                        self.bump();
                    }
                    self.bump();
                    return Ok(None);
                }
                if self.is_open('{') {
                    self.refuse(line, "extern block (foreign functions)");
                    self.skip_group()?;
                    return Ok(None);
                }
                self.refuse(line, "extern fn");
                qualified = true;
            } else {
                break;
            }
        }
        let _ = qualified;
        let word = match self.peek() {
            Tok::Ident(w) => w.clone(),
            _ => return self.fail(format!("expected an item, found {}", self.describe())),
        };
        match word.as_str() {
            "fn" => Ok(Some(ItemKind::Fn(self.function()?))),
            "struct" => Ok(Some(self.structure()?)),
            "enum" => Ok(Some(self.enumeration()?)),
            "impl" => Ok(Some(self.implementation()?)),
            "trait" => Ok(Some(self.trait_decl()?)),
            "const" | "static" => {
                self.bump();
                if word == "static" && self.eat_kw("mut") {
                    self.refuse(line, "static mut");
                }
                let name = if self.is_p("_") {
                    self.bump();
                    "_".to_string()
                } else {
                    self.ident()?
                };
                self.expect_p(":")?;
                let ty = self.ty()?;
                let value = if self.eat_p("=") { self.expr_full()? } else { return self.fail("a constant needs a value") };
                self.expect_p(";")?;
                Ok(Some(ItemKind::Const { name, ty, value }))
            }
            "mod" => {
                self.bump();
                let name = self.ident()?;
                if self.eat_p(";") {
                    // The driver reads the file this names; the `;` marks it.
                    return Ok(Some(ItemKind::Mod { name: format!("{name};"), items: vec![] }));
                }
                self.expect_open('{')?;
                let mut items = Vec::new();
                while !self.is_close('}') {
                    if self.peek() == &Tok::Eof {
                        return self.fail("an unclosed module");
                    }
                    if let Some(i) = self.item()? {
                        items.push(i);
                    }
                }
                self.bump();
                Ok(Some(ItemKind::Mod { name, items }))
            }
            "use" => {
                self.bump();
                let mut entries = Vec::new();
                self.use_tree(&mut Vec::new(), &mut entries)?;
                self.expect_p(";")?;
                Ok(Some(ItemKind::Use(entries)))
            }
            "type" => {
                self.bump();
                let name = self.ident()?;
                let generics = self.generics()?;
                self.expect_p("=")?;
                let ty = self.ty()?;
                self.expect_p(";")?;
                Ok(Some(ItemKind::TypeAlias { name, generics, ty }))
            }
            "union" if matches!(self.peek_at(1), Tok::Ident(_)) => {
                self.refuse(line, "union");
                self.bump();
                while !self.is_open('{') {
                    self.bump();
                }
                self.skip_group()?;
                Ok(None)
            }
            "macro_rules" if self.peek_at(1) == &Tok::P("!") => {
                self.bump();
                self.bump();
                let name = self.ident()?;
                let rules = self.macro_rules_body()?;
                self.eat_p(";");
                self.macros.insert(name.clone(), rules.clone());
                let _ = attrs;
                Ok(Some(ItemKind::MacroRules { name, rules }))
            }
            _ => {
                // A macro invocation at item level.
                if matches!(self.peek_at(1), Tok::P("!")) {
                    let name = word.clone();
                    if let Some(rules) = self.macros.get(&name).cloned() {
                        self.bump();
                        self.bump();
                        let args = self.skip_group()?;
                        self.eat_p(";");
                        let expanded = crate::macros::expand(&name, &rules, &args[1..args.len() - 1], line)
                            .map_err(|what| ParseError { line, what })?;
                        let mut sub = self.sub(expanded);
                        let mut items = Vec::new();
                        while sub.peek() != &Tok::Eof {
                            if let Some(i) = sub.item()? {
                                items.push(i);
                            }
                        }
                        self.next_id = sub.next_id;
                        self.refusals.append(&mut sub.refusals);
                        return Ok(Some(ItemKind::Mod { name: format!("{name}!"), items }));
                    }
                    self.refuse(line, &format!("the macro {name}! at item level"));
                    self.bump();
                    self.bump();
                    self.skip_group()?;
                    self.eat_p(";");
                    return Ok(None);
                }
                self.fail(format!("expected an item, found '{word}'"))
            }
        }
    }

    fn sub(&self, mut toks: Vec<Token>) -> Parser<'a> {
        let line = toks.last().map_or(self.line(), |t| t.line);
        toks.push(Token { tok: Tok::Eof, line, space: true });
        Parser {
            toks,
            pos: 0,
            next_id: self.next_id,
            refusals: vec![],
            cfg: self.cfg,
            macros: self.macros.clone(),
            depth: self.depth + 1,
            unnamed: None,
            param: 0,
        }
    }

    fn macro_rules_body(&mut self) -> R<Vec<(Vec<Token>, Vec<Token>)>> {
        let body = self.skip_group()?;
        let inner = &body[1..body.len() - 1];
        let mut rules = Vec::new();
        let mut i = 0;
        while i < inner.len() {
            let (matcher, next) = group_at(inner, i).ok_or(ParseError { line: self.line(), what: "a macro_rules! rule".into() })?;
            i = next;
            if inner.get(i).map(|t| &t.tok) != Some(&Tok::P("=>")) {
                return self.fail("a macro_rules! rule needs '=>'");
            }
            i += 1;
            let (body, next) = group_at(inner, i).ok_or(ParseError { line: self.line(), what: "a macro_rules! rule body".into() })?;
            i = next;
            if inner.get(i).map(|t| &t.tok) == Some(&Tok::P(";")) {
                i += 1;
            }
            rules.push((matcher[1..matcher.len() - 1].to_vec(), body[1..body.len() - 1].to_vec()));
        }
        Ok(rules)
    }

    fn use_tree(&mut self, prefix: &mut Vec<String>, out: &mut Vec<UseEntry>) -> R<()> {
        self.eat_p("::");
        let mark = prefix.len();
        loop {
            if self.is_open('{') {
                self.bump();
                while !self.is_close('}') {
                    self.use_tree(prefix, out)?;
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_close('}')?;
                break;
            }
            if self.eat_p("*") {
                out.push(UseEntry { path: prefix.clone(), alias: "*".into() });
                break;
            }
            let name = match self.bump() {
                Tok::Ident(w) => w,
                _ => return self.fail("a name in a use declaration"),
            };
            if self.eat_p("::") {
                prefix.push(name);
                continue;
            }
            if name == "self" {
                let last = prefix.last().cloned().unwrap_or_default();
                let alias = if self.eat_kw("as") { self.ident_or_underscore()? } else { last };
                out.push(UseEntry { path: prefix.clone(), alias });
                break;
            }
            let alias = if self.eat_kw("as") { self.ident_or_underscore()? } else { name.clone() };
            let mut path = prefix.clone();
            path.push(name);
            out.push(UseEntry { path, alias });
            break;
        }
        prefix.truncate(mark);
        Ok(())
    }

    fn ident_or_underscore(&mut self) -> R<String> {
        if self.eat_p("_") { Ok("_".into()) } else { self.ident() }
    }

    fn generics(&mut self) -> R<Generics> {
        let mut g = Generics::none();
        if !self.is_lt() {
            return Ok(g);
        }
        self.eat_lt();
        while !self.eat_gt() {
            if let Tok::Lifetime(_) = self.peek() {
                self.bump();
                if self.eat_p(":") {
                    while matches!(self.peek(), Tok::Lifetime(_)) {
                        self.bump();
                        if !self.eat_p("+") {
                            break;
                        }
                    }
                }
            } else if self.is_kw("const") {
                let line = self.line();
                self.refuse(line, "const generics");
                self.bump();
                self.ident()?;
                self.expect_p(":")?;
                self.ty()?;
                if self.eat_p("=") {
                    self.expr_no_struct()?;
                }
            } else {
                let name = self.ident()?;
                let mut bounds = Vec::new();
                if self.eat_p(":") {
                    bounds = self.bounds()?;
                }
                if self.eat_p("=") {
                    self.ty()?;
                }
                g.params.push((name, bounds));
            }
            if !self.eat_p(",") {
                if !self.eat_gt() {
                    return self.fail("expected '>' after generic parameters");
                }
                break;
            }
        }
        Ok(g)
    }

    /// The `for<'a>` in front of a bound or a where-clause, which only names lifetimes.
    fn for_binder(&mut self) -> R<()> {
        if self.is_kw("for") && self.peek_at(1) == &Tok::P("<") {
            self.bump();
            self.generics()?;
        }
        Ok(())
    }

    /// `A + B<C> + 'a + ?Sized + Fn(X) -> Y`
    fn bounds(&mut self) -> R<Vec<Path>> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Tok::Lifetime(_) => {
                    self.bump();
                }
                Tok::P("?") => {
                    self.bump();
                    self.path_type()?;
                }
                Tok::Ident(w) if w == "use" && self.peek_at(1) == &Tok::P("<") => {
                    // `impl Trait + use<'a, T>` only says what the type holds on to.
                    self.bump();
                    self.generic_args()?;
                }
                Tok::Ident(_) | Tok::P("::") => {
                    self.for_binder()?;
                    if self.is_kw("dyn") {
                        let line = self.line();
                        self.refuse(line, "dyn Trait");
                        self.bump();
                    }
                    let path = self.path_type()?;
                    out.push(path);
                }
                _ => break,
            }
            if !self.eat_p("+") {
                break;
            }
        }
        Ok(out)
    }

    fn where_clause(&mut self, g: &mut Generics) -> R<()> {
        if !self.eat_kw("where") {
            return Ok(());
        }
        while !self.is_open('{') && !self.is_p(";") && !self.is_p("=") && self.peek() != &Tok::Eof {
            if let Tok::Lifetime(_) = self.peek() {
                self.bump();
                self.expect_p(":")?;
                while matches!(self.peek(), Tok::Lifetime(_)) {
                    self.bump();
                    if !self.eat_p("+") {
                        break;
                    }
                }
            } else {
                self.for_binder()?;
                let target = self.ty()?;
                self.expect_p(":")?;
                let bounds = self.bounds()?;
                if let Type::Path(p) = &target
                    && p.segs.len() == 1
                    && let Some(entry) = g.params.iter_mut().find(|(n, _)| n == p.last())
                {
                    entry.1.extend(bounds);
                }
            }
            if !self.eat_p(",") {
                break;
            }
        }
        Ok(())
    }

    fn function(&mut self) -> R<FnDecl> {
        self.expect_kw("fn")?;
        let name = self.ident()?;
        let mut generics = self.generics()?;
        self.expect_open('(')?;
        let mut receiver = None;
        let mut params = Vec::new();
        // `self`, `&self`, `&mut self`, `mut self`, `self: Type`
        let save = self.pos;
        let mut by_ref = false;
        let mut mutable = false;
        if self.eat_p("&") {
            by_ref = true;
            if let Tok::Lifetime(_) = self.peek() {
                self.bump();
            }
            if self.eat_kw("mut") {
                mutable = true;
            }
        } else if self.is_kw("mut") && matches!(self.peek_at(1), Tok::Ident(w) if w == "self") {
            self.bump();
        }
        if self.is_kw("self") {
            self.bump();
            if self.eat_p(":") {
                self.ty()?;
            }
            receiver = Some(match (by_ref, mutable) {
                (false, _) => Receiver::Value,
                (true, false) => Receiver::Ref,
                (true, true) => Receiver::RefMut,
            });
            if !self.eat_p(",") && !self.is_close(')') {
                return self.fail("expected ',' after self");
            }
        } else {
            self.pos = save;
        }
        while !self.is_close(')') {
            let (_attrs, _) = self.attrs()?;
            let pat = self.pattern_no_or()?;
            self.expect_p(":")?;
            self.unnamed = Some(Vec::new());
            self.param = params.len();
            let ty = self.ty();
            generics.params.extend(self.unnamed.take().unwrap_or_default().into_iter().enumerate().map(|(i, bounds)| (format!("impl{}_{i}", params.len()), bounds)));
            let ty = ty?;
            params.push((pat, ty));
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_close(')')?;
        let ret = if self.eat_p("->") { Some(self.ty_return()?) } else { None };
        self.where_clause(&mut generics)?;
        let body = if self.eat_p(";") { None } else { Some(self.block()?) };
        Ok(FnDecl { name, generics, receiver, params, ret, body })
    }

    /// A return type, where `impl Trait` is refused unless it is a closure type.
    fn ty_return(&mut self) -> R<Type> {
        if self.is_kw("impl") {
            let line = self.line();
            let t = self.ty()?;
            if !matches!(t, Type::ImplFn(..)) {
                self.refuse(line, "impl Trait in return position");
            }
            return Ok(t);
        }
        self.ty()
    }

    fn structure(&mut self) -> R<ItemKind> {
        self.expect_kw("struct")?;
        let name = self.ident()?;
        let mut generics = self.generics()?;
        self.where_clause(&mut generics)?;
        let fields = if self.eat_p(";") {
            Fields::Unit
        } else if self.is_open('(') {
            let f = self.tuple_fields()?;
            self.where_clause(&mut generics)?;
            self.expect_p(";")?;
            f
        } else {
            self.named_fields()?
        };
        Ok(ItemKind::Struct(StructDecl { name, generics, fields }))
    }

    fn tuple_fields(&mut self) -> R<Fields> {
        self.expect_open('(')?;
        let mut tys = Vec::new();
        while !self.is_close(')') {
            let (_, keep) = self.attrs()?;
            self.visibility()?;
            let t = self.ty()?;
            if keep {
                tys.push(t);
            }
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_close(')')?;
        Ok(Fields::Tuple(tys))
    }

    fn named_fields(&mut self) -> R<Fields> {
        self.expect_open('{')?;
        let mut fields = Vec::new();
        while !self.is_close('}') {
            let (_, keep) = self.attrs()?;
            self.visibility()?;
            let name = self.ident()?;
            self.expect_p(":")?;
            let t = self.ty()?;
            if keep {
                fields.push((name, t));
            }
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_close('}')?;
        Ok(Fields::Named(fields))
    }

    fn enumeration(&mut self) -> R<ItemKind> {
        self.expect_kw("enum")?;
        let name = self.ident()?;
        let mut generics = self.generics()?;
        self.where_clause(&mut generics)?;
        self.expect_open('{')?;
        let mut variants = Vec::new();
        while !self.is_close('}') {
            let (_, keep) = self.attrs()?;
            let v = self.ident()?;
            let fields = if self.is_open('(') {
                self.tuple_fields()?
            } else if self.is_open('{') {
                self.named_fields()?
            } else {
                Fields::Unit
            };
            let disc = if self.eat_p("=") { Some(self.expr_full()?) } else { None };
            if keep {
                variants.push((v, fields, disc));
            }
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_close('}')?;
        Ok(ItemKind::Enum(EnumDecl { name, generics, variants }))
    }

    fn implementation(&mut self) -> R<ItemKind> {
        self.expect_kw("impl")?;
        let mut generics = self.generics()?;
        self.eat_p("!");
        let first = self.ty()?;
        let (trait_path, target) = if self.eat_kw("for") {
            let t = self.ty()?;
            match first {
                Type::Path(p) => (Some(p), t),
                _ => return self.fail("a trait name before 'for'"),
            }
        } else {
            (None, first)
        };
        self.where_clause(&mut generics)?;
        self.expect_open('{')?;
        let mut items = Vec::new();
        while !self.is_close('}') {
            if self.peek() == &Tok::Eof {
                return self.fail("an unclosed impl");
            }
            if let Some(i) = self.item()? {
                items.push(i);
            }
        }
        self.bump();
        Ok(ItemKind::Impl(ImplDecl { generics, trait_path, target, items }))
    }

    fn trait_decl(&mut self) -> R<ItemKind> {
        self.expect_kw("trait")?;
        let name = self.ident()?;
        let mut generics = self.generics()?;
        if self.eat_p(":") {
            self.bounds()?;
        }
        self.where_clause(&mut generics)?;
        self.expect_open('{')?;
        let mut items = Vec::new();
        while !self.is_close('}') {
            if self.peek() == &Tok::Eof {
                return self.fail("an unclosed trait");
            }
            let (attrs, keep) = self.attrs()?;
            let line = self.line();
            // `type Item;` and `const N: usize;` have no body.
            if self.is_kw("type") {
                self.bump();
                let name = self.ident()?;
                if self.eat_p(":") {
                    self.bounds()?;
                }
                let ty = if self.eat_p("=") { self.ty()? } else { Type::Infer };
                self.expect_p(";")?;
                if keep {
                    items.push(Item {
                        line,
                        public: true,
                        attrs,
                        kind: ItemKind::TypeAlias { name, generics: Generics::none(), ty },
                    });
                }
                continue;
            }
            if self.is_kw("const") && !matches!(self.peek_at(1), Tok::Ident(w) if w == "fn") {
                self.bump();
                let name = self.ident()?;
                self.expect_p(":")?;
                let ty = self.ty()?;
                let value = if self.eat_p("=") {
                    self.expr_full()?
                } else {
                    self.expr(ExprKind::Tuple(vec![]), line)
                };
                self.expect_p(";")?;
                if keep {
                    items.push(Item { line, public: true, attrs, kind: ItemKind::Const { name, ty, value } });
                }
                continue;
            }
            self.visibility()?;
            let kind = self.item_kind(line, &attrs)?;
            if let (Some(kind), true) = (kind, keep) {
                items.push(Item { line, public: true, attrs, kind });
            }
        }
        self.bump();
        Ok(ItemKind::Trait(TraitDecl { name, generics, items }))
    }

    // ---- types ----

    pub fn ty(&mut self) -> R<Type> {
        let line = self.line();
        match self.peek().clone() {
            Tok::P("&") | Tok::P("&&") => {
                let double = self.is_p("&&");
                self.bump();
                if let Tok::Lifetime(_) = self.peek() {
                    self.bump();
                }
                let mutable = self.eat_kw("mut");
                let inner = self.ty()?;
                let t = Type::Ref(Box::new(inner), mutable);
                Ok(if double { Type::Ref(Box::new(t), false) } else { t })
            }
            Tok::P("*") => {
                self.bump();
                if !self.eat_kw("const") {
                    self.eat_kw("mut");
                }
                self.refuse(line, "raw pointer");
                let inner = self.ty()?;
                Ok(Type::Ref(Box::new(inner), true))
            }
            Tok::P("!") => {
                self.bump();
                Ok(Type::Never)
            }
            Tok::P("_") => {
                self.bump();
                Ok(Type::Infer)
            }
            Tok::Open('(') => {
                self.bump();
                let mut tys = Vec::new();
                let mut comma = false;
                while !self.is_close(')') {
                    tys.push(self.ty()?);
                    if self.eat_p(",") {
                        comma = true;
                    } else {
                        break;
                    }
                }
                self.expect_close(')')?;
                if tys.len() == 1 && !comma { Ok(tys.remove(0)) } else { Ok(Type::Tuple(tys)) }
            }
            Tok::Open('[') => {
                self.bump();
                let inner = self.ty()?;
                if self.eat_p(";") {
                    let n = self.expr_full()?;
                    self.expect_close(']')?;
                    Ok(Type::Array(Box::new(inner), Box::new(n)))
                } else {
                    self.expect_close(']')?;
                    Ok(Type::Slice(Box::new(inner)))
                }
            }
            Tok::Ident(w) if w == "dyn" => {
                self.bump();
                self.refuse(line, "dyn Trait");
                let bounds = self.bounds()?;
                Ok(Type::Path(bounds.into_iter().next().unwrap_or_else(|| Path::one("dyn", line))))
            }
            Tok::Ident(w) if w == "impl" => {
                self.bump();
                let bounds = self.bounds()?;
                if let Some(p) = bounds.first()
                    && matches!(p.last(), "Fn" | "FnMut" | "FnOnce")
                {
                    let mut args = p.segs.last().unwrap().args.clone();
                    let ret = args.pop().unwrap_or(Type::Tuple(vec![]));
                    return Ok(Type::ImplFn(args, Box::new(ret)));
                }
                // In a parameter, `impl Trait` is a type parameter without a name.
                if let Some(unnamed) = &mut self.unnamed {
                    unnamed.push(bounds);
                    let name = format!("impl{}_{}", self.param, unnamed.len() - 1);
                    return Ok(Type::Path(Path::one(&name, line)));
                }
                self.refuse(line, "impl Trait");
                Ok(Type::Infer)
            }
            Tok::Ident(w) if w == "fn" || w == "unsafe" || w == "extern" => {
                if w != "fn" {
                    self.refuse(line, &w);
                    self.bump();
                    if let Tok::Str(_) = self.peek() {
                        self.bump();
                    }
                }
                self.expect_kw("fn")?;
                self.expect_open('(')?;
                let mut args = Vec::new();
                while !self.is_close(')') {
                    // `fn(x: i32)` names are allowed.
                    if matches!(self.peek(), Tok::Ident(_)) && self.peek_at(1) == &Tok::P(":") {
                        self.bump();
                        self.bump();
                    }
                    args.push(self.ty()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_close(')')?;
                let ret = if self.eat_p("->") { self.ty()? } else { Type::Tuple(vec![]) };
                Ok(Type::Fn(args, Box::new(ret)))
            }
            Tok::Ident(_) | Tok::P("::") | Tok::P("<") | Tok::P("<<") => Ok(Type::Path(self.path_type()?)),
            _ => self.fail(format!("expected a type, found {}", self.describe())),
        }
    }

    /// A path in type position: `std::collections::HashMap<K, V>`, `Fn(A) -> B`, `<T as Trait>::Out`.
    fn path_type(&mut self) -> R<Path> {
        let line = self.line();
        let mut segs = Vec::new();
        self.eat_p("::");
        if self.is_lt() {
            // `<T as Trait>::Name`
            self.eat_lt();
            let inner = self.ty()?;
            let mut trait_name = None;
            if self.eat_kw("as") {
                trait_name = Some(self.path_type()?);
            }
            if !self.eat_gt() {
                return self.fail("expected '>'");
            }
            let _ = trait_name;
            let base = match inner {
                Type::Path(p) => p,
                _ => {
                    self.refuse(line, "an associated type of a trait on a reference or tuple type (<&T as Trait>::Name)");
                    Path::one("_", line)
                }
            };
            segs.extend(base.segs);
            while self.eat_p("::") {
                let name = self.ident_or_self()?;
                segs.push(Seg { name, args: vec![] });
            }
            return Ok(Path { segs, line });
        }
        loop {
            let name = self.ident_or_self()?;
            let mut args = Vec::new();
            if matches!(name.as_str(), "Fn" | "FnMut" | "FnOnce") && self.is_open('(') {
                self.bump();
                while !self.is_close(')') {
                    args.push(self.ty()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_close(')')?;
                let ret = if self.eat_p("->") { self.ty()? } else { Type::Tuple(vec![]) };
                args.push(ret);
            } else if self.is_lt() || (self.is_p("::") && self.peek_at(1) == &Tok::P("<")) {
                self.eat_p("::");
                args = self.generic_args()?;
            }
            segs.push(Seg { name, args });
            if self.is_p("::") && matches!(self.peek_at(1), Tok::Ident(_)) {
                self.bump();
                continue;
            }
            break;
        }
        Ok(Path { segs, line })
    }

    fn ident_or_self(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(w) if !is_reserved(&w) || matches!(w.as_str(), "self" | "Self" | "super" | "crate") => {
                self.bump();
                Ok(w)
            }
            _ => self.fail(format!("expected a name, found {}", self.describe())),
        }
    }

    /// `<A, B, Item = C, 'a>` with the `<` next.
    fn generic_args(&mut self) -> R<Vec<Type>> {
        let mut args = Vec::new();
        self.eat_lt();
        while !self.eat_gt() {
            match self.peek().clone() {
                Tok::Lifetime(_) => {
                    self.bump();
                }
                Tok::Ident(_) if self.peek_at(1) == &Tok::P("=") => {
                    // An associated type binding, `Iterator<Item = u32>`: the type is what matters.
                    self.bump();
                    self.bump();
                    args.push(self.ty()?);
                }
                Tok::Int(..) | Tok::Open('{') => {
                    let line = self.line();
                    self.refuse(line, "const generics");
                    self.expr_primary()?;
                }
                Tok::Ident(w) if w == "true" || w == "false" => {
                    let line = self.line();
                    self.refuse(line, "const generics");
                    self.expr_primary()?;
                }
                _ => args.push(self.ty()?),
            }
            if !self.eat_p(",") {
                if !self.eat_gt() {
                    return self.fail("expected '>' after generic arguments");
                }
                break;
            }
        }
        Ok(args)
    }

    // ---- patterns ----

    pub fn pattern(&mut self) -> R<Pat> {
        let line = self.line();
        self.eat_p("|");
        let first = self.pattern_no_or()?;
        if self.is_p("|") {
            let mut alts = vec![first];
            while self.eat_p("|") {
                alts.push(self.pattern_no_or()?);
            }
            return Ok(self.pat(PatKind::Or(alts), line));
        }
        Ok(first)
    }

    fn pattern_no_or(&mut self) -> R<Pat> {
        let line = self.line();
        match self.peek().clone() {
            Tok::P("_") => {
                self.bump();
                Ok(self.pat(PatKind::Wild, line))
            }
            Tok::P("..") => {
                self.bump();
                Ok(self.pat(PatKind::Rest, line))
            }
            Tok::P("&") | Tok::P("&&") => {
                self.bump();
                self.eat_kw("mut");
                let inner = self.pattern_no_or()?;
                Ok(self.pat(PatKind::Ref(Box::new(inner)), line))
            }
            Tok::Open('(') => {
                self.bump();
                let mut pats = Vec::new();
                let mut comma = false;
                while !self.is_close(')') {
                    pats.push(self.pattern()?);
                    if self.eat_p(",") {
                        comma = true;
                    } else {
                        break;
                    }
                }
                self.expect_close(')')?;
                if pats.len() == 1 && !comma && !matches!(pats[0].kind, PatKind::Rest) {
                    Ok(pats.remove(0))
                } else {
                    Ok(self.pat(PatKind::Tuple(pats), line))
                }
            }
            Tok::Open('[') => {
                self.bump();
                let mut pats = Vec::new();
                while !self.is_close(']') {
                    pats.push(self.pattern()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_close(']')?;
                Ok(self.pat(PatKind::Slice(pats), line))
            }
            Tok::Ident(w) if w == "ref" || w == "mut" => {
                let by_ref = self.eat_kw("ref");
                let mutable = self.eat_kw("mut");
                let name = self.ident()?;
                let sub = if self.eat_p("@") { Some(Box::new(self.pattern_no_or()?)) } else { None };
                Ok(self.pat(PatKind::Bind { name, by_ref, mutable, sub }, line))
            }
            Tok::Ident(w) if w == "box" => self.fail("a box pattern"),
            Tok::Ident(w) if w == "true" || w == "false" => {
                self.bump();
                let e = self.expr(ExprKind::Lit(Lit::Bool(w == "true")), line);
                Ok(self.pat(PatKind::Lit(Box::new(e)), line))
            }
            Tok::Ident(_) | Tok::P("::") | Tok::P("<") => {
                // A binding, or a path (constant, unit variant), tuple struct, or struct pattern.
                let single = matches!(self.peek_at(1), Tok::Ident(_) | Tok::P("@"))
                    || !matches!(self.peek_at(1), Tok::P("::") | Tok::Open('(') | Tok::Open('{') | Tok::P("..=") | Tok::P("..") | Tok::P("..."));
                if let Tok::Ident(name) = self.peek().clone()
                    && single
                    && !is_reserved(&name)
                    && !starts_upper(&name)
                {
                    self.bump();
                    let sub = if self.eat_p("@") { Some(Box::new(self.pattern_no_or()?)) } else { None };
                    return Ok(self.pat(PatKind::Bind { name, by_ref: false, mutable: false, sub }, line));
                }
                let path = self.expr_path()?;
                if self.is_open('(') {
                    self.bump();
                    let mut pats = Vec::new();
                    while !self.is_close(')') {
                        pats.push(self.pattern()?);
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_close(')')?;
                    return Ok(self.pat(PatKind::TupleStruct(path, pats), line));
                }
                if self.is_open('{') {
                    self.bump();
                    let mut fields = Vec::new();
                    let mut rest = false;
                    while !self.is_close('}') {
                        if self.eat_p("..") {
                            rest = true;
                            break;
                        }
                        let by_ref = self.eat_kw("ref");
                        let mutable = self.eat_kw("mut");
                        let fname = self.ident()?;
                        let fp = if self.eat_p(":") {
                            self.pattern()?
                        } else {
                            self.pat(PatKind::Bind { name: fname.clone(), by_ref, mutable, sub: None }, line)
                        };
                        fields.push((fname, fp));
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_close('}')?;
                    return Ok(self.pat(PatKind::Struct(path, fields, rest), line));
                }
                if self.is_p("..=") || self.is_p("...") || self.is_p("..") {
                    let inclusive = !self.is_p("..");
                    self.bump();
                    let lo = self.expr(ExprKind::Path(path), line);
                    let hi = if self.pattern_bound_next() { Some(Box::new(self.pattern_bound()?)) } else { None };
                    return Ok(self.pat(PatKind::Range(Some(Box::new(lo)), hi, inclusive), line));
                }
                // An upper-case name alone is a constant or unit variant; a lone lowercase was handled.
                Ok(self.pat(PatKind::Path(path), line))
            }
            Tok::Int(..) | Tok::Float(..) | Tok::Str(_) | Tok::Char(_) | Tok::Byte(_) | Tok::P("-") | Tok::ByteStr(_) => {
                let lo = self.pattern_bound()?;
                if self.is_p("..=") || self.is_p("...") || self.is_p("..") {
                    let inclusive = !self.is_p("..");
                    self.bump();
                    let hi = if self.pattern_bound_next() { Some(Box::new(self.pattern_bound()?)) } else { None };
                    return Ok(self.pat(PatKind::Range(Some(Box::new(lo)), hi, inclusive), line));
                }
                Ok(self.pat(PatKind::Lit(Box::new(lo)), line))
            }
            Tok::P("..=") => {
                self.bump();
                let hi = self.pattern_bound()?;
                Ok(self.pat(PatKind::Range(None, Some(Box::new(hi)), true), line))
            }
            _ => self.fail(format!("expected a pattern, found {}", self.describe())),
        }
    }

    fn pattern_bound_next(&self) -> bool {
        matches!(self.peek(), Tok::Int(..) | Tok::Float(..) | Tok::Char(_) | Tok::Byte(_) | Tok::P("-") | Tok::Ident(_) | Tok::Str(_))
    }

    fn pattern_bound(&mut self) -> R<Expr> {
        let line = self.line();
        let neg = self.eat_p("-");
        let e = match self.peek().clone() {
            Tok::Ident(_) => {
                let p = self.expr_path()?;
                self.expr(ExprKind::Path(p), line)
            }
            _ => self.literal()?,
        };
        Ok(if neg { self.expr(ExprKind::Unary("-", Box::new(e)), line) } else { e })
    }

    fn literal(&mut self) -> R<Expr> {
        let line = self.line();
        // `b"ab"` is `&[b'a', b'b']`.
        if let Tok::ByteStr(bytes) = self.peek().clone() {
            self.bump();
            let items = bytes.into_iter().map(|b| self.expr(ExprKind::Lit(Lit::Byte(b)), line)).collect();
            let array = self.expr(ExprKind::Array(items), line);
            return Ok(self.expr(ExprKind::Ref(Box::new(array), false), line));
        }
        let lit = match self.bump() {
            Tok::Int(d, s) => Lit::Int(d, s),
            Tok::Float(d, s) => Lit::Float(d, s),
            Tok::Str(s) => Lit::Str(s),
            Tok::Char(c) => Lit::Char(c),
            Tok::Byte(b) => Lit::Byte(b),
            Tok::Ident(w) if w == "true" => Lit::Bool(true),
            Tok::Ident(w) if w == "false" => Lit::Bool(false),
            _ => return self.fail("expected a literal"),
        };
        Ok(self.expr(ExprKind::Lit(lit), line))
    }

    // ---- blocks and statements ----

    pub fn block(&mut self) -> R<Block> {
        let line = self.line();
        self.expect_open('{')?;
        self.depth += 1;
        if self.depth > 200 {
            return self.fail("code nested too deeply");
        }
        let mut stmts = Vec::new();
        let mut tail = None;
        while !self.is_close('}') {
            if self.peek() == &Tok::Eof {
                return self.fail("an unclosed block");
            }
            if self.eat_p(";") {
                continue;
            }
            let (attrs, keep) = self.attrs()?;
            let sline = self.line();
            // Items inside a function.
            if self.starts_item() {
                let public = self.visibility()?;
                if let Some(kind) = self.item_kind(sline, &attrs)?
                    && keep
                {
                    stmts.push(Stmt::Item(Item { line: sline, public, attrs, kind }));
                }
                continue;
            }
            if self.is_kw("let") {
                self.bump();
                let pat = self.pattern()?;
                let ty = if self.eat_p(":") { Some(self.ty()?) } else { None };
                let mut init = None;
                let mut other = None;
                if self.eat_p("=") {
                    init = Some(self.expr_full()?);
                    if self.is_kw("else") {
                        self.bump();
                        other = Some(self.block()?);
                    }
                }
                self.expect_p(";")?;
                if keep {
                    stmts.push(Stmt::Let { pat, ty, init, other, line: sline });
                }
                continue;
            }
            let e = self.stmt_expr()?;
            if self.eat_p(";") {
                if keep {
                    stmts.push(Stmt::Expr(e));
                }
            } else if self.is_close('}') {
                if keep {
                    tail = Some(Box::new(e));
                }
            } else if is_block_like(&e) {
                if keep {
                    stmts.push(Stmt::Expr(e));
                }
            } else {
                return self.fail(format!("expected ';' or '}}', found {}", self.describe()));
            }
        }
        self.bump();
        self.depth -= 1;
        Ok(Block { stmts, tail, line })
    }

    fn starts_item(&self) -> bool {
        match self.peek() {
            Tok::Ident(w) => match w.as_str() {
                "fn" | "struct" | "enum" | "impl" | "trait" | "mod" | "use" | "type" | "static" | "pub" | "extern" => true,
                "const" => !matches!(self.peek_at(1), Tok::Open('{')),
                "unsafe" => matches!(self.peek_at(1), Tok::Ident(n) if n == "fn" || n == "impl" || n == "trait"),
                "async" => matches!(self.peek_at(1), Tok::Ident(n) if n == "fn"),
                "macro_rules" => self.peek_at(1) == &Tok::P("!"),
                _ => false,
            },
            _ => false,
        }
    }

    /// An expression statement: a block-like expression is complete without a semicolon.
    fn stmt_expr(&mut self) -> R<Expr> {
        let blocklike = match self.peek() {
            Tok::Ident(w) => matches!(w.as_str(), "if" | "match" | "while" | "loop" | "for" | "unsafe"),
            Tok::Open('{') => true,
            Tok::Lifetime(_) => true,
            _ => false,
        };
        if blocklike {
            let e = self.expr_primary()?;
            // `match x {} .method()` and `{...}?` continue the expression.
            if matches!(self.peek(), Tok::P(".") | Tok::P("?")) {
                let e = self.postfix(e)?;
                return self.binary_rest(e, 0, false);
            }
            return Ok(e);
        }
        self.expr_full()
    }

    // ---- expressions ----

    pub fn expr_full(&mut self) -> R<Expr> {
        self.expr_bp(false)
    }

    fn expr_no_struct(&mut self) -> R<Expr> {
        self.expr_bp(true)
    }

    fn expr_bp(&mut self, no_struct: bool) -> R<Expr> {
        self.depth += 1;
        if self.depth > 200 {
            return self.fail("an expression nested too deeply");
        }
        let line = self.line();
        let lhs = self.range_expr(no_struct)?;
        let result = if self.is_p("=") {
            self.bump();
            let rhs = self.expr_bp(no_struct)?;
            self.expr(ExprKind::Assign(Box::new(lhs), Box::new(rhs)), line)
        } else if let Tok::P(p) = self.peek().clone()
            && let Some(op) = assign_op(p)
        {
            self.bump();
            let rhs = self.expr_bp(no_struct)?;
            self.expr(ExprKind::AssignOp(op, Box::new(lhs), Box::new(rhs)), line)
        } else {
            lhs
        };
        self.depth -= 1;
        Ok(result)
    }

    fn range_expr(&mut self, no_struct: bool) -> R<Expr> {
        let line = self.line();
        if self.is_p("..") || self.is_p("..=") {
            let inclusive = self.is_p("..=");
            self.bump();
            let hi = if self.expr_starts(no_struct) { Some(Box::new(self.binary(0, no_struct)?)) } else { None };
            return Ok(self.expr(ExprKind::Range(None, hi, inclusive), line));
        }
        let lo = self.binary(0, no_struct)?;
        if self.is_p("..") || self.is_p("..=") {
            let inclusive = self.is_p("..=");
            self.bump();
            let hi = if self.expr_starts(no_struct) { Some(Box::new(self.binary(0, no_struct)?)) } else { None };
            return Ok(self.expr(ExprKind::Range(Some(Box::new(lo)), hi, inclusive), line));
        }
        Ok(lo)
    }

    fn expr_starts(&self, no_struct: bool) -> bool {
        match self.peek() {
            Tok::Eof | Tok::Close(_) => false,
            Tok::P(p) => matches!(*p, "-" | "!" | "*" | "&" | "&&" | "|" | "||" | "<" | "::" | "_"),
            Tok::Open('{') => !no_struct,
            Tok::Ident(w) => !matches!(w.as_str(), "as" | "else"),
            _ => true,
        }
    }

    fn binary(&mut self, min: u8, no_struct: bool) -> R<Expr> {
        let lhs = self.unary(no_struct)?;
        self.binary_rest(lhs, min, no_struct)
    }

    fn binary_rest(&mut self, mut lhs: Expr, min: u8, no_struct: bool) -> R<Expr> {
        loop {
            let line = self.line();
            if self.is_kw("as") {
                if 11 < min {
                    break;
                }
                self.bump();
                let t = self.ty()?;
                lhs = self.expr(ExprKind::Cast(Box::new(lhs), t), line);
                continue;
            }
            let Tok::P(op) = self.peek().clone() else { break };
            let Some((prec, name)) = binary_op(op) else { break };
            if prec < min {
                break;
            }
            self.bump();
            let rhs = self.binary(prec + 1, no_struct)?;
            lhs = self.expr(ExprKind::Binary(name, Box::new(lhs), Box::new(rhs)), line);
        }
        Ok(lhs)
    }

    fn unary(&mut self, no_struct: bool) -> R<Expr> {
        let line = self.line();
        match self.peek().clone() {
            Tok::P("-") => {
                self.bump();
                let e = self.unary(no_struct)?;
                Ok(self.expr(ExprKind::Unary("-", Box::new(e)), line))
            }
            Tok::P("!") => {
                self.bump();
                let e = self.unary(no_struct)?;
                Ok(self.expr(ExprKind::Unary("!", Box::new(e)), line))
            }
            Tok::P("*") => {
                self.bump();
                let e = self.unary(no_struct)?;
                Ok(self.expr(ExprKind::Deref(Box::new(e)), line))
            }
            Tok::P("&") | Tok::P("&&") => {
                let double = self.is_p("&&");
                self.bump();
                let mutable = self.eat_kw("mut");
                if self.is_kw("raw") && matches!(self.peek_at(1), Tok::Ident(w) if w == "const" || w == "mut") {
                    self.refuse(line, "raw pointer");
                    self.bump();
                    self.bump();
                }
                let e = self.unary(no_struct)?;
                let r = self.expr(ExprKind::Ref(Box::new(e), mutable), line);
                Ok(if double { self.expr(ExprKind::Ref(Box::new(r), false), line) } else { r })
            }
            _ => {
                let e = self.primary_postfix(no_struct)?;
                Ok(e)
            }
        }
    }

    fn primary_postfix(&mut self, no_struct: bool) -> R<Expr> {
        let e = if no_struct { self.expr_primary_ns()? } else { self.expr_primary()? };
        self.postfix(e)
    }

    fn postfix(&mut self, mut e: Expr) -> R<Expr> {
        loop {
            let line = self.line();
            match self.peek().clone() {
                Tok::P("?") => {
                    self.bump();
                    e = self.expr(ExprKind::Try(Box::new(e)), line);
                }
                Tok::P(".") => {
                    self.bump();
                    match self.peek().clone() {
                        Tok::Ident(w) if w == "await" => {
                            self.bump();
                            self.refuse(line, "await");
                        }
                        Tok::Ident(name) => {
                            self.bump();
                            let mut turbofish = Vec::new();
                            if self.is_p("::") && self.peek_at(1) == &Tok::P("<") {
                                self.bump();
                                turbofish = self.generic_args()?;
                            }
                            if self.is_open('(') {
                                let args = self.call_args()?;
                                e = self.expr(ExprKind::Method { recv: Box::new(e), name, turbofish, args }, line);
                            } else {
                                e = self.expr(ExprKind::Field(Box::new(e), name), line);
                            }
                        }
                        Tok::Int(d, _) => {
                            self.bump();
                            e = self.expr(ExprKind::Field(Box::new(e), d), line);
                        }
                        // `t.0.1` lexes as the float `0.1`.
                        Tok::Float(d, _) => {
                            self.bump();
                            let mut parts = d.split('.');
                            let first = parts.next().unwrap_or("0").to_string();
                            e = self.expr(ExprKind::Field(Box::new(e), first), line);
                            if let Some(second) = parts.next() {
                                e = self.expr(ExprKind::Field(Box::new(e), second.to_string()), line);
                            }
                        }
                        _ => return self.fail("expected a field or method after '.'"),
                    }
                }
                Tok::Open('(') => {
                    let args = self.call_args()?;
                    e = self.expr(ExprKind::Call(Box::new(e), args), line);
                }
                Tok::Open('[') => {
                    self.bump();
                    let i = self.expr_full()?;
                    self.expect_close(']')?;
                    e = self.expr(ExprKind::Index(Box::new(e), Box::new(i)), line);
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn call_args(&mut self) -> R<Vec<Expr>> {
        self.expect_open('(')?;
        let mut args = Vec::new();
        while !self.is_close(')') {
            args.push(self.expr_full()?);
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_close(')')?;
        Ok(args)
    }

    fn expr_path(&mut self) -> R<Path> {
        let line = self.line();
        let mut segs = Vec::new();
        self.eat_p("::");
        if self.is_lt() {
            // `<T as Trait>::method`, `<Vec<i32>>::new`
            self.eat_lt();
            let inner = self.ty()?;
            if self.eat_kw("as") {
                self.path_type()?;
            }
            if !self.eat_gt() {
                return self.fail("expected '>'");
            }
            match inner {
                Type::Path(p) => segs.extend(p.segs),
                other => {
                    let name = match other {
                        Type::Slice(_) | Type::Array(..) => "Vec",
                        Type::Tuple(_) => "tuple",
                        _ => "?",
                    };
                    segs.push(Seg { name: name.into(), args: vec![] });
                }
            }
            while self.eat_p("::") {
                let name = self.ident_or_self()?;
                segs.push(Seg { name, args: vec![] });
            }
            return Ok(Path { segs, line });
        }
        loop {
            let name = self.ident_or_self()?;
            let mut args = Vec::new();
            if self.is_p("::") && self.peek_at(1) == &Tok::P("<") {
                self.bump();
                args = self.generic_args()?;
            }
            segs.push(Seg { name, args });
            if self.is_p("::") && matches!(self.peek_at(1), Tok::Ident(_) | Tok::P("<")) {
                self.bump();
                if self.is_lt() {
                    let last = segs.last_mut().unwrap();
                    last.args = self.generic_args()?;
                    if self.is_p("::") && matches!(self.peek_at(1), Tok::Ident(_)) {
                        self.bump();
                        continue;
                    }
                    break;
                }
                continue;
            }
            break;
        }
        Ok(Path { segs, line })
    }

    fn expr_primary_ns(&mut self) -> R<Expr> {
        self.primary(true)
    }

    fn expr_primary(&mut self) -> R<Expr> {
        self.primary(false)
    }

    fn primary(&mut self, no_struct: bool) -> R<Expr> {
        // An attribute on an expression, as in `fold(init, #[inline] |a, b| a + b)`, changes nothing here.
        while self.is_p("#") && self.peek_at(1) == &Tok::Open('[') {
            self.bump();
            let group = self.skip_group()?;
            if matches!(group.get(1).map(|t| &t.tok), Some(Tok::Ident(w)) if w == "cfg" || w == "cfg_attr") {
                // It would decide whether the expression exists, which is not carried over.
                self.refuse(self.line(), "a #[cfg] on an expression");
            }
        }
        let line = self.line();
        match self.peek().clone() {
            Tok::Int(..) | Tok::Float(..) | Tok::Str(_) | Tok::Char(_) | Tok::Byte(_) | Tok::ByteStr(_) => self.literal(),
            Tok::Open('(') => {
                self.bump();
                let mut es = Vec::new();
                let mut comma = false;
                while !self.is_close(')') {
                    es.push(self.expr_full()?);
                    if self.eat_p(",") {
                        comma = true;
                    } else {
                        break;
                    }
                }
                self.expect_close(')')?;
                if es.len() == 1 && !comma { Ok(es.remove(0)) } else { Ok(self.expr(ExprKind::Tuple(es), line)) }
            }
            Tok::Open('[') => {
                self.bump();
                if self.is_close(']') {
                    self.bump();
                    return Ok(self.expr(ExprKind::Array(vec![]), line));
                }
                let first = self.expr_full()?;
                if self.eat_p(";") {
                    let n = self.expr_full()?;
                    self.expect_close(']')?;
                    return Ok(self.expr(ExprKind::Repeat(Box::new(first), Box::new(n)), line));
                }
                let mut es = vec![first];
                while self.eat_p(",") {
                    if self.is_close(']') {
                        break;
                    }
                    es.push(self.expr_full()?);
                }
                self.expect_close(']')?;
                Ok(self.expr(ExprKind::Array(es), line))
            }
            Tok::Open('{') => {
                let b = self.block()?;
                Ok(self.expr(ExprKind::Block(b, None), line))
            }
            Tok::Lifetime(label) => {
                self.bump();
                self.expect_p(":")?;
                match self.peek().clone() {
                    Tok::Ident(w) if w == "loop" => {
                        self.bump();
                        let b = self.block()?;
                        Ok(self.expr(ExprKind::Loop(b, Some(label)), line))
                    }
                    Tok::Ident(w) if w == "while" => {
                        self.bump();
                        let c = self.condition()?;
                        let b = self.block()?;
                        Ok(self.expr(ExprKind::While(Box::new(c), b, Some(label)), line))
                    }
                    Tok::Ident(w) if w == "for" => {
                        self.bump();
                        self.for_loop(line, Some(label))
                    }
                    Tok::Open('{') => {
                        let b = self.block()?;
                        Ok(self.expr(ExprKind::Block(b, Some(label)), line))
                    }
                    _ => self.fail("a label must come before a loop or block"),
                }
            }
            Tok::P("|") | Tok::P("||") => self.closure(false),
            Tok::P("<") | Tok::P("::") => {
                let p = self.expr_path()?;
                self.path_tail(p, no_struct, line)
            }
            Tok::Ident(w) => self.keyword_expr(&w, no_struct, line),
            _ => self.fail(format!("expected an expression, found {}", self.describe())),
        }
    }

    fn keyword_expr(&mut self, w: &str, no_struct: bool, line: u32) -> R<Expr> {
        match w {
            "true" | "false" => self.literal(),
            "if" => {
                self.bump();
                self.if_rest(line)
            }
            "match" => {
                self.bump();
                let scrutinee = self.expr_no_struct()?;
                self.expect_open('{')?;
                let mut arms = Vec::new();
                while !self.is_close('}') {
                    let (_, keep) = self.attrs()?;
                    let pat = self.pattern()?;
                    let guard = if self.eat_kw("if") { Some(self.expr_full()?) } else { None };
                    self.expect_p("=>")?;
                    let body = self.stmt_expr_arm()?;
                    if keep {
                        arms.push(Arm { pat, guard, body });
                    }
                    if !self.eat_p(",") && !self.is_close('}') && !is_block_like(&arms.last().map_or_else(|| body_dummy(line), |a| a.body.clone())) {
                        return self.fail("expected ',' after a match arm");
                    }
                }
                self.expect_close('}')?;
                Ok(self.expr(ExprKind::Match(Box::new(scrutinee), arms), line))
            }
            "while" => {
                self.bump();
                let c = self.condition()?;
                let b = self.block()?;
                Ok(self.expr(ExprKind::While(Box::new(c), b, None), line))
            }
            "loop" => {
                self.bump();
                let b = self.block()?;
                Ok(self.expr(ExprKind::Loop(b, None), line))
            }
            "for" => {
                self.bump();
                self.for_loop(line, None)
            }
            "unsafe" => {
                self.bump();
                self.refuse(line, "unsafe");
                let b = self.block()?;
                Ok(self.expr(ExprKind::Block(b, None), line))
            }
            "async" => {
                self.bump();
                self.refuse(line, "async");
                self.eat_kw("move");
                let b = self.block()?;
                Ok(self.expr(ExprKind::Block(b, None), line))
            }
            "move" => self.closure(true),
            "return" => {
                self.bump();
                let v = if self.expr_starts(no_struct) { Some(Box::new(self.expr_bp(no_struct)?)) } else { None };
                Ok(self.expr(ExprKind::Return(v), line))
            }
            "break" => {
                self.bump();
                let label = if let Tok::Lifetime(l) = self.peek().clone() {
                    self.bump();
                    Some(l)
                } else {
                    None
                };
                let v = if self.expr_starts(no_struct) { Some(Box::new(self.expr_bp(no_struct)?)) } else { None };
                Ok(self.expr(ExprKind::Break(label, v), line))
            }
            "continue" => {
                self.bump();
                let label = if let Tok::Lifetime(l) = self.peek().clone() {
                    self.bump();
                    Some(l)
                } else {
                    None
                };
                Ok(self.expr(ExprKind::Continue(label), line))
            }
            "let" => {
                self.bump();
                let pat = self.pattern()?;
                self.expect_p("=")?;
                // The scrutinee stops before `&&` and `||`, which chain conditions.
                let value = self.binary(7, true)?;
                Ok(self.expr(ExprKind::Let(pat, Box::new(value)), line))
            }
            "const" if self.peek_at(1) == &Tok::Open('{') => {
                self.bump();
                let b = self.block()?;
                Ok(self.expr(ExprKind::Block(b, None), line))
            }
            _ => {
                let p = self.expr_path()?;
                self.path_tail(p, no_struct, line)
            }
        }
    }

    fn stmt_expr_arm(&mut self) -> R<Expr> {
        // A match arm body: a block is complete at its brace, anything else is a full expression.
        if self.is_open('{') {
            let e = self.expr_primary()?;
            if matches!(self.peek(), Tok::P(".") | Tok::P("?")) {
                let e = self.postfix(e)?;
                return self.binary_rest(e, 0, false);
            }
            return Ok(e);
        }
        self.expr_full()
    }

    fn if_rest(&mut self, line: u32) -> R<Expr> {
        let cond = self.condition()?;
        let then = self.block()?;
        let other = if self.eat_kw("else") {
            let l = self.line();
            if self.eat_kw("if") {
                Some(Box::new(self.if_rest(l)?))
            } else {
                let b = self.block()?;
                Some(Box::new(self.expr(ExprKind::Block(b, None), l)))
            }
        } else {
            None
        };
        Ok(self.expr(ExprKind::If(Box::new(cond), then, other), line))
    }

    fn condition(&mut self) -> R<Expr> {
        self.expr_no_struct()
    }

    fn for_loop(&mut self, line: u32, label: Option<String>) -> R<Expr> {
        let pat = self.pattern()?;
        self.expect_kw("in")?;
        let iter = self.expr_no_struct()?;
        let body = self.block()?;
        Ok(self.expr(ExprKind::For(pat, Box::new(iter), body, label), line))
    }

    fn closure(&mut self, moved: bool) -> R<Expr> {
        let line = self.line();
        if moved {
            self.bump();
        }
        let mut params = Vec::new();
        if self.eat_p("||") {
        } else {
            self.expect_p("|")?;
            while !self.is_p("|") {
                let pat = self.pattern_no_or()?;
                let ty = if self.eat_p(":") { Some(self.ty()?) } else { None };
                params.push((pat, ty));
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("|")?;
        }
        let ret = if self.eat_p("->") { Some(self.ty()?) } else { None };
        let body = if ret.is_some() {
            let l = self.line();
            let b = self.block()?;
            self.expr(ExprKind::Block(b, None), l)
        } else {
            self.expr_full()?
        };
        Ok(self.expr(ExprKind::Closure { params, ret, body: Box::new(body) }, line))
    }

    /// After a path: a struct literal, a macro call, or the path itself.
    fn path_tail(&mut self, path: Path, no_struct: bool, line: u32) -> R<Expr> {
        if self.is_p("!") && !matches!(self.peek_at(1), Tok::P("=")) && matches!(self.peek_at(1), Tok::Open(_)) {
            self.bump();
            return self.macro_call(path, line);
        }
        if self.is_open('{') && !no_struct && looks_like_struct_literal(&self.toks, self.pos, &path) {
            self.bump();
            let mut fields = Vec::new();
            let mut base = None;
            while !self.is_close('}') {
                if self.eat_p("..") {
                    base = Some(Box::new(self.expr_full()?));
                    break;
                }
                let (_, keep) = self.attrs()?;
                let fline = self.line();
                let name = match self.bump() {
                    Tok::Ident(w) => w,
                    Tok::Int(d, _) => d,
                    _ => return self.fail("expected a field name"),
                };
                let value = if self.eat_p(":") {
                    self.expr_full()?
                } else {
                    let p = Path::one(&name, fline);
                    self.expr(ExprKind::Path(p), fline)
                };
                if keep {
                    fields.push((name, value));
                }
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_close('}')?;
            return Ok(self.expr(ExprKind::Struct { path, fields, base }, line));
        }
        Ok(self.expr(ExprKind::Path(path), line))
    }

    // ---- macros ----

    fn macro_call(&mut self, path: Path, line: u32) -> R<Expr> {
        let name = path.last().to_string();
        let open = match self.peek() {
            Tok::Open(c) => *c,
            _ => return self.fail("a macro needs brackets"),
        };
        if let Some(rules) = self.macros.get(&name).cloned() {
            let group = self.skip_group()?;
            let expanded = crate::macros::expand(&name, &rules, &group[1..group.len() - 1], line)
                .map_err(|what| ParseError { line, what })?;
            let mut sub = self.sub(expanded);
            // Statements and a final expression: wrap as a block.
            let mut stmts = Vec::new();
            let mut tail = None;
            while sub.peek() != &Tok::Eof {
                if sub.eat_p(";") {
                    continue;
                }
                if sub.starts_item() {
                    let public = sub.visibility()?;
                    if let Some(kind) = sub.item_kind(line, &[])? {
                        stmts.push(Stmt::Item(Item { line, public, attrs: vec![], kind }));
                    }
                    continue;
                }
                if sub.is_kw("let") {
                    sub.bump();
                    let pat = sub.pattern()?;
                    let ty = if sub.eat_p(":") { Some(sub.ty()?) } else { None };
                    let init = if sub.eat_p("=") { Some(sub.expr_full()?) } else { None };
                    sub.expect_p(";")?;
                    stmts.push(Stmt::Let { pat, ty, init, other: None, line });
                    continue;
                }
                let e = sub.stmt_expr()?;
                if sub.eat_p(";") {
                    stmts.push(Stmt::Expr(e));
                } else if sub.peek() == &Tok::Eof {
                    tail = Some(Box::new(e));
                } else if is_block_like(&e) {
                    stmts.push(Stmt::Expr(e));
                } else {
                    return sub.fail("expected ';' in an expanded macro");
                }
            }
            self.next_id = sub.next_id;
            self.refusals.append(&mut sub.refusals);
            let single = stmts.is_empty() && tail.is_some();
            if single {
                return Ok(*tail.unwrap());
            }
            return Ok(self.expr(ExprKind::Block(Block { stmts, tail, line }, None), line));
        }
        match name.as_str() {
            "println" | "print" | "eprintln" | "eprint" | "format" | "panic" | "unreachable" | "todo" | "unimplemented" | "write" | "writeln" => {
                self.bump();
                let mut args = Vec::new();
                let close = closer(open);
                // write!(dest, ...) takes a destination first.
                if matches!(name.as_str(), "write" | "writeln") {
                    args.push(self.expr_full()?);
                    if !self.eat_p(",") && !self.is_close(close) {
                        return self.fail("expected ',' in write!");
                    }
                }
                let mut fmt_args = self.format_args(close)?;
                args.append(&mut fmt_args);
                self.expect_close(close)?;
                Ok(self.expr(ExprKind::Macro(name, args), line))
            }
            "assert" | "debug_assert" => {
                self.bump();
                let close = closer(open);
                let mut args = vec![self.expr_full()?];
                if self.eat_p(",") && !self.is_close(close) {
                    args.append(&mut self.format_args(close)?);
                }
                self.expect_close(close)?;
                Ok(self.expr(ExprKind::Macro("assert".into(), args), line))
            }
            "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => {
                self.bump();
                let close = closer(open);
                let mut args = vec![self.expr_full()?];
                self.expect_p(",")?;
                args.push(self.expr_full()?);
                if self.eat_p(",") && !self.is_close(close) {
                    args.append(&mut self.format_args(close)?);
                }
                self.expect_close(close)?;
                let n = if name.ends_with("_eq") { "assert_eq" } else { "assert_ne" };
                Ok(self.expr(ExprKind::Macro(n.into(), args), line))
            }
            "vec" => {
                self.bump();
                let close = closer(open);
                if self.is_close(close) {
                    self.bump();
                    return Ok(self.expr(ExprKind::Macro("vec".into(), vec![]), line));
                }
                let first = self.expr_full()?;
                if self.eat_p(";") {
                    let n = self.expr_full()?;
                    self.expect_close(close)?;
                    return Ok(self.expr(ExprKind::Macro("vec_repeat".into(), vec![first, n]), line));
                }
                let mut args = vec![first];
                while self.eat_p(",") {
                    if self.is_close(close) {
                        break;
                    }
                    args.push(self.expr_full()?);
                }
                self.expect_close(close)?;
                Ok(self.expr(ExprKind::Macro("vec".into(), args), line))
            }
            "matches" => {
                self.bump();
                let close = closer(open);
                let e = self.expr_full()?;
                self.expect_p(",")?;
                let pat = self.pattern()?;
                let guard = if self.eat_kw("if") { Some(self.expr_full()?) } else { None };
                self.eat_p(",");
                self.expect_close(close)?;
                let t = self.expr(ExprKind::Lit(Lit::Bool(true)), line);
                let f = self.expr(ExprKind::Lit(Lit::Bool(false)), line);
                let wild = self.pat(PatKind::Wild, line);
                Ok(self.expr(
                    ExprKind::Match(Box::new(e), vec![Arm { pat, guard, body: t }, Arm { pat: wild, guard: None, body: f }]),
                    line,
                ))
            }
            "dbg" => {
                self.bump();
                let close = closer(open);
                let e = self.expr_full()?;
                self.expect_close(close)?;
                Ok(self.expr(ExprKind::Macro("dbg".into(), vec![e]), line))
            }
            "line" | "column" | "file" | "module_path" | "stringify" | "concat" | "env" | "include_str" | "include" | "cfg" | "compile_error" => {
                self.refuse(line, &format!("the macro {name}!"));
                self.skip_group()?;
                Ok(self.expr(ExprKind::Tuple(vec![]), line))
            }
            _ => {
                self.refuse(line, &format!("the macro {name}!"));
                self.skip_group()?;
                Ok(self.expr(ExprKind::Tuple(vec![]), line))
            }
        }
    }

    /// The arguments of a formatting macro up to its closing bracket (not consumed): a format string,
    /// then values. Names inside the string (`{x}`) are turned into extra arguments, and every
    /// placeholder is rewritten to refer to its argument by position.
    fn format_args(&mut self, close: char) -> R<Vec<Expr>> {
        if self.is_close(close) {
            return Ok(vec![]);
        }
        let line = self.line();
        let first = self.expr_full()?;
        let template = match &first.kind {
            ExprKind::Lit(Lit::Str(s)) => s.clone(),
            // `panic!(msg)` with a non-literal message, as in the 2018 edition.
            _ => {
                let mut v = vec![];
                let fmt = self.expr(ExprKind::Lit(Lit::Str("{}".into())), line);
                v.push(fmt);
                v.push(first);
                return Ok(v);
            }
        };
        let mut positional: Vec<Expr> = Vec::new();
        let mut named: Vec<(String, usize)> = Vec::new();
        while self.eat_p(",") {
            if self.is_close(close) {
                break;
            }
            if let (Tok::Ident(n), Tok::P("=")) = (self.peek().clone(), self.peek_at(1).clone())
                && self.peek_at(2) != &Tok::P("=")
            {
                self.bump();
                self.bump();
                named.push((n, positional.len()));
                positional.push(self.expr_full()?);
            } else {
                positional.push(self.expr_full()?);
            }
        }
        let rewritten = rewrite_format(&template, positional.len(), &mut named, &mut |name| {
            let p = Path::one(name, line);
            let e = Expr { kind: ExprKind::Path(p), line, id: 0 };
            positional.push(e);
            positional.len() - 1
        })
        .map_err(|what| ParseError { line, what })?;
        let mut out = vec![self.expr(ExprKind::Lit(Lit::Str(rewritten)), line)];
        for mut e in positional {
            if e.id == 0 {
                e.id = self.id();
            }
            out.push(e);
        }
        Ok(out)
    }
}

fn body_dummy(line: u32) -> Expr {
    Expr { kind: ExprKind::Tuple(vec![]), line, id: 0 }
}

fn closer(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        _ => '}',
    }
}

/// Rewrites a format template so each `{...}` names its argument by position, adding an argument
/// for each inline name through `add`. `{{` and `}}` stay.
fn rewrite_format(
    template: &str,
    given: usize,
    named: &mut Vec<(String, usize)>,
    add: &mut dyn FnMut(&str) -> usize,
) -> Result<String, String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut next_pos = 0;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '{' if chars.get(i + 1) == Some(&'{') => {
                out.push_str("{{");
                i += 2;
            }
            '}' if chars.get(i + 1) == Some(&'}') => {
                out.push_str("}}");
                i += 2;
            }
            '{' => {
                let end = chars[i..].iter().position(|c| *c == '}').ok_or("an unclosed '{' in a format string")? + i;
                let inner: String = chars[i + 1..end].iter().collect();
                let (arg, spec) = match inner.split_once(':') {
                    Some((a, s)) => (a.to_string(), s.to_string()),
                    None => (inner.clone(), String::new()),
                };
                let index = if arg.is_empty() {
                    let n = next_pos;
                    next_pos += 1;
                    n
                } else if let Ok(n) = arg.parse::<usize>() {
                    n
                } else if let Some((_, idx)) = named.iter().find(|(n, _)| *n == arg) {
                    *idx
                } else {
                    let idx = add(&arg);
                    named.push((arg.clone(), idx));
                    idx
                };
                // A width or precision taken from an argument: `{:>width$}`, `{:.prec$}`, `{:.*}`.
                let mut spec2 = String::new();
                let sc: Vec<char> = spec.chars().collect();
                let mut k = 0;
                while k < sc.len() {
                    // Name or number followed by `$`.
                    if (sc[k].is_alphabetic() || sc[k] == '_' || sc[k].is_ascii_digit()) && {
                        let mut j = k;
                        while j < sc.len() && (sc[j].is_alphanumeric() || sc[j] == '_') {
                            j += 1;
                        }
                        sc.get(j) == Some(&'$')
                    } {
                        let mut j = k;
                        while sc[j] != '$' {
                            j += 1;
                        }
                        let word: String = sc[k..j].iter().collect();
                        let idx = if let Ok(n) = word.parse::<usize>() {
                            n
                        } else if let Some((_, idx)) = named.iter().find(|(n, _)| *n == word) {
                            *idx
                        } else {
                            let idx = add(&word);
                            named.push((word.clone(), idx));
                            idx
                        };
                        spec2.push_str(&format!("{idx}$"));
                        k = j + 1;
                        continue;
                    }
                    if sc[k] == '*' && k > 0 && sc[k - 1] == '.' {
                        return Err("the '.*' precision in a format string".into());
                    }
                    spec2.push(sc[k]);
                    k += 1;
                }
                let _ = given;
                if spec2.is_empty() {
                    out.push_str(&format!("{{{index}}}"));
                } else {
                    out.push_str(&format!("{{{index}:{spec2}}}"));
                }
                i = end + 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

fn group_at(toks: &[Token], start: usize) -> Option<(Vec<Token>, usize)> {
    let mut depth = 0;
    let mut i = start;
    loop {
        match &toks.get(i)?.tok {
            Tok::Open(_) => depth += 1,
            Tok::Close(_) => depth -= 1,
            _ => {
                if depth == 0 {
                    return None;
                }
            }
        }
        i += 1;
        if depth == 0 {
            return Some((toks[start..i].to_vec(), i));
        }
    }
}

fn is_reserved(w: &str) -> bool {
    matches!(
        w,
        "as" | "break" | "const" | "continue" | "else" | "enum" | "extern" | "fn" | "for" | "if" | "impl" | "in" | "let"
            | "loop" | "match" | "mod" | "move" | "mut" | "pub" | "ref" | "return" | "static" | "struct" | "trait" | "type"
            | "unsafe" | "use" | "where" | "while" | "async" | "await" | "dyn" | "true" | "false"
    )
}

fn starts_upper(w: &str) -> bool {
    w.chars().next().is_some_and(|c| c.is_uppercase())
}

fn assign_op(p: &str) -> Option<&'static str> {
    Some(match p {
        "+=" => "+",
        "-=" => "-",
        "*=" => "*",
        "/=" => "/",
        "%=" => "%",
        "^=" => "^",
        "&=" => "&",
        "|=" => "|",
        "<<=" => "<<",
        ">>=" => ">>",
        _ => return None,
    })
}

fn binary_op(p: &str) -> Option<(u8, &'static str)> {
    Some(match p {
        "||" => (1, "||"),
        "&&" => (2, "&&"),
        "==" => (3, "=="),
        "!=" => (3, "!="),
        "<" => (3, "<"),
        ">" => (3, ">"),
        "<=" => (3, "<="),
        ">=" => (3, ">="),
        "|" => (4, "|"),
        "^" => (5, "^"),
        "&" => (6, "&"),
        "<<" => (7, "<<"),
        ">>" => (7, ">>"),
        "+" => (8, "+"),
        "-" => (8, "-"),
        "*" => (9, "*"),
        "/" => (9, "/"),
        "%" => (9, "%"),
        _ => return None,
    })
}

/// Whether an expression ends with a block, so a statement of it needs no semicolon.
pub fn is_block_like(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::If(..) | ExprKind::Match(..) | ExprKind::While(..) | ExprKind::Loop(..) | ExprKind::For(..) | ExprKind::Block(..)
    )
}

/// After `Path` and before `{`: `Point { x: 1 }` but not `if x == y { ... }`'s block. With no
/// restriction in force, a `{` after a path is a struct literal when it is empty, or starts with
/// `name:`, `name,`, `name }`, or `..`.
fn looks_like_struct_literal(toks: &[Token], at: usize, path: &Path) -> bool {
    let after = |n: usize| toks.get(at + n).map(|t| &t.tok);
    match (after(1), after(2)) {
        (Some(Tok::Close('}')), _) => starts_upper(path.last()),
        (Some(Tok::P("..")), _) => true,
        (Some(Tok::Ident(_)), Some(Tok::P(":"))) => true,
        (Some(Tok::Ident(_)), Some(Tok::P(","))) | (Some(Tok::Ident(_)), Some(Tok::Close('}'))) => starts_upper(path.last()),
        (Some(Tok::Int(..)), Some(Tok::P(":"))) => true,
        _ => false,
    }
}

/// How many tokens of `input` the macro fragment `kind` (`expr`, `ty`, `pat`, ...) takes.
pub fn fragment_len(kind: &str, input: &[Token]) -> Option<usize> {
    let cfg = Cfg::default();
    let mut toks = input.to_vec();
    let line = input.last().map_or(0, |t| t.line);
    toks.push(Token { tok: Tok::Eof, line, space: true });
    let mut p = Parser { toks, pos: 0, next_id: 0, refusals: vec![], cfg: &cfg, macros: HashMap::new(), depth: 0, unnamed: None, param: 0 };
    let ok = match kind {
        "expr" => p.expr_full().is_ok(),
        "ty" => p.ty().is_ok(),
        "pat" | "pat_param" => p.pattern().is_ok(),
        "path" => p.path_type().is_ok(),
        "stmt" => {
            if p.is_kw("let") {
                p.bump();
                p.pattern().is_ok() && (!p.eat_p(":") || p.ty().is_ok()) && (!p.eat_p("=") || p.expr_full().is_ok())
            } else {
                p.expr_full().is_ok()
            }
        }
        "item" => p.item().is_ok(),
        "meta" => p.path_type().is_ok() && {
            if p.is_open('(') || p.is_open('[') || p.is_open('{') {
                p.skip_group().is_ok()
            } else if p.eat_p("=") {
                p.expr_full().is_ok()
            } else {
                true
            }
        },
        _ => false,
    };
    ok.then_some(p.pos)
}
