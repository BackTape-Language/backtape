//! Writes BackTape from checked Rust. Each use of a generic function or type with different types
//! is its own function or type here, found by following calls from `main` (or, for a library, from
//! the public functions).
//!
//! Rust enums with data become records with a tag and optional fields; enums without data become
//! numbers. References are erased, so a value is copied only where Rust would copy it and the
//! original can still be seen.

// Names and lines kept for diagnostics.
#![allow(dead_code)]

#[path = "emit_calls.rs"]
mod calls;
#[path = "emit_data.rs"]
mod data;
#[path = "emit_fmt.rs"]
mod fmt;
#[path = "emit_iter.rs"]
mod iter;
#[path = "emit_pat.rs"]
mod pat;

use crate::ast::*;
use crate::check::{self, Checked, Instance, PatRes, Resolved};
use crate::program::*;
use crate::types::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Marks a place where a function's name goes, until it is known whether it needs `!`.
const MARK: char = '\u{1}';

const RESERVED: &[&str] = &[
    "and", "or", "not", "if", "else", "while", "for", "in", "break", "continue", "return", "fn", "type", "true", "false", "each",
    "where", "gpu", "match", "extern", "os", "export", "with", "enum", "import", "none", "print", "show", "read", "write", "open",
    "create", "append", "input", "eof", "args", "exit", "clock", "sleep", "random", "syscall", "len", "push", "pop", "sum", "min",
    "max", "abs", "sqrt", "floor", "ceil", "round", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "log", "log2",
    "log10", "pow", "str", "int", "float", "bool", "sort", "split", "lines", "words", "join", "trim", "upper", "lower", "find",
    "contains", "slice", "repeat", "chr", "ord", "range", "copy", "assert", "get", "remove", "keys", "values", "filter", "chunks",
    "stderr", "stdin", "stdout", "peek8", "peek16", "peek32", "peek64", "poke8", "poke16", "poke32", "poke64", "bytes", "addr",
    "ushr", "udiv", "urem", "umulh", "mulh", "wadd", "wsub", "wmul", "ult", "ule", "bits", "frombits", "File",
];

pub struct Inst {
    pub def: usize,
    pub targs: Vec<Ty>,
    pub self_ty: Option<Ty>,
    pub name: String,
}

pub struct FnOut {
    pub name: String,
    pub head: String,
    pub body: String,
    pub effect: bool,
    pub calls: Vec<usize>,
    pub line: u32,
}

pub struct Emitter<'p> {
    pub prog: &'p Program,
    pub insts: Vec<Inst>,
    by_key: HashMap<String, usize>,
    queue: VecDeque<usize>,
    pub used: HashSet<String>,
    pub types: Vec<String>,
    pub type_names: HashMap<Ty, String>,
    /// Helper functions written in BackTape, by name.
    pub helpers: BTreeMap<String, String>,
    pub fns: Vec<Option<FnOut>>,
    pub errors: Vec<(u32, String)>,
}

pub struct LoopCtx {
    pub label: Option<String>,
    /// Where `break value` puts its value.
    pub result: Option<String>,
    /// Flags set by a `break` or `continue` that leaves loops inside this one.
    pub brk: Option<String>,
    pub cnt: Option<String>,
    /// A flag an iterator pipeline with several loops checks to stop all of them.
    pub stop: Option<String>,
}

/// The state of one function being written.
pub struct F<'e, 'p> {
    pub g: &'e mut Emitter<'p>,
    pub c: Checked,
    pub lines: Vec<String>,
    pub names: HashMap<usize, String>,
    pub used: HashSet<String>,
    /// Locals that hold a reference, so reading them never copies.
    pub refs: HashSet<usize>,
    /// The last expression that reads each local, and the loop depth where it was declared.
    pub last_use: HashMap<usize, Id>,
    pub decl_depth: HashMap<usize, usize>,
    pub loops: Vec<LoopCtx>,
    pub effect: bool,
    pub calls: Vec<usize>,
    pub ret: Ty,
    /// Where `write!(f, ...)` collects text, inside `Display::fmt`.
    pub formatter: Option<(usize, String)>,
    /// Inside a closure written as a BackTape closure: no `?`, no effects.
    pub in_closure: bool,
    /// The method call whose result nothing uses.
    pub discard: Option<Id>,
}

pub struct Output {
    pub text: String,
    pub errors: Vec<(u32, String)>,
}

/// Translates a crate. With a `main`, everything reachable from it; otherwise every public function
/// that is not generic.
/// `files` are the sources by the number carried in each line, for the comments saying where a
/// function came from. `all` takes the private ones too.
pub fn translate(prog: &Program, files: &[String], all: bool) -> Output {
    let mut g = Emitter {
        prog,
        insts: vec![],
        by_key: HashMap::new(),
        queue: VecDeque::new(),
        used: RESERVED.iter().map(|s| s.to_string()).collect(),
        types: vec![],
        type_names: HashMap::new(),
        helpers: BTreeMap::new(),
        fns: vec![],
        errors: vec![],
    };
    let main = match prog.mods[0].values.get("main") {
        Some(Res::Fn(f)) => Some(*f),
        _ => None,
    };
    let mut main_inst = None;
    let mut left_out: Vec<(u32, String)> = vec![];
    let mut exported = false;
    if let Some(m) = main {
        main_inst = Some(g.instance(m, vec![], None));
    } else {
        for def in 0..prog.fns.len() {
            let f = &prog.fns[def];
            if (f.public || all && f.line / crate::LINES_PER_FILE < 999) && prog.mods[f.module].root == 0 && f.trait_id.is_none() && f.decl.body.is_some() {
                // BackTape has one string, so `impl AsRef<str>` can only mean it.
                let text = |bounds: &[Path]| {
                    bounds.iter().any(|b| matches!((b.last(), b.segs.last().and_then(|s| s.args.first())), ("AsRef", Some(Type::Path(a))) if a.last() == "str") || matches!((b.last(), b.segs.last().and_then(|s| s.args.first())), ("Into", Some(Type::Path(a))) if a.last() == "String"))
                };
                let generics = check::generic_names(prog, def);
                if generics.is_empty() || f.impl_id.is_none() && f.decl.generics.params.iter().all(|(_, b)| text(b)) {
                    g.instance(def, vec![Ty::Str; generics.len()], None);
                    exported = true;
                } else {
                    left_out.push((f.line, f.name.clone()));
                }
            }
        }
    }
    while let Some(i) = g.queue.pop_front() {
        g.function(i);
        if g.insts.len() > 2000 {
            g.errors.push((0, "a generic function that keeps making new types".into()));
            break;
        }
    }
    let mut text = g.assemble(main_inst, files);
    if let Some((line, name)) = left_out.first()
        && !exported
    {
        g.errors.push((*line, format!("every public function is generic (the first is {name}), so there would be nothing to call: a library function that is generic")));
    } else if !left_out.is_empty() {
        let names: Vec<&str> = left_out.iter().map(|l| l.1.as_str()).collect();
        let at = text.find('\n').map_or(text.len(), |i| i + 1);
        text.insert_str(at, &format!("// Not translated, because they are generic: {}.\n", names.join(", ")));
    }
    let mut errors = std::mem::take(&mut g.errors);
    errors.sort();
    errors.dedup();
    Output { text, errors }
}

impl<'p> Emitter<'p> {
    pub fn unique(&mut self, base: &str) -> String {
        let base = clean(base);
        let mut name = base.clone();
        let mut n = 2;
        while self.used.contains(&name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        self.used.insert(name.clone());
        name
    }

    pub fn error(&mut self, line: u32, what: impl Into<String>) {
        self.errors.push((line, what.into()));
    }

    /// The instance of a function for these types, queued for writing the first time.
    pub fn instance(&mut self, def: usize, targs: Vec<Ty>, self_ty: Option<Ty>) -> usize {
        let key = format!("{def}:{targs:?}:{self_ty:?}");
        if let Some(i) = self.by_key.get(&key) {
            return *i;
        }
        let f = &self.prog.fns[def];
        // `pub use inner::quad;` at the root publishes it under that name.
        let root = &self.prog.mods[0];
        let published = (self_ty.is_none() && f.impl_id.is_none())
            .then(|| root.uses.iter().find(|(name, path)| self.prog.resolve_from(0, path, true, 0) == Found::Item(Res::Fn(def)) && !name.is_empty()))
            .flatten()
            .map(|(name, _)| name.clone());
        let owner = match (&self_ty, f.impl_id.or(f.trait_id)) {
            (Some(Ty::Adt(id, _)), _) => Some(self.prog.adts[*id].name.clone()),
            (Some(t), Some(_)) => Some(self.mangle(&t.clone())),
            _ => None,
        };
        let base = match owner {
            _ if published.is_some() => published.unwrap_or_default(),
            Some(o) => format!("{o}_{}", f.name),
            None if f.module != 0 => format!("{}_{}", self.prog.mods[f.module].name, f.name),
            None => f.name.clone(),
        };
        let name = self.unique(&base);
        let id = self.insts.len();
        self.insts.push(Inst { def, targs, self_ty, name });
        self.fns.push(None);
        self.by_key.insert(key, id);
        self.queue.push_back(id);
        id
    }

    fn function(&mut self, i: usize) {
        let (def, targs, self_ty, name) = {
            let x = &self.insts[i];
            (x.def, x.targs.clone(), x.self_ty.clone(), x.name.clone())
        };
        let prog = self.prog;
        let c = check::check(prog, &Instance { def, targs, self_ty: self_ty.clone() });
        if !c.errors.is_empty() {
            self.errors.extend(c.errors.iter().cloned());
            return;
        }
        let f = &prog.fns[def];
        let decl = &f.decl;
        let body = decl.body.as_ref().expect("only functions with bodies are queued");
        let ret = c.infer.finish(&c.ret);
        // `impl Display for T { fn fmt(&self, f) }` returns the text it writes.
        let is_fmt = f.name == "fmt"
            && f.impl_id.is_some_and(|x| prog.impls[x].trait_path.as_ref().is_some_and(|p| matches!(p.last(), "Display" | "Debug")));
        let params = c.params.clone();
        let locals_len = c.locals.len();
        let mut fx = F {
            g: self,
            c,
            lines: vec![],
            names: HashMap::new(),
            used: HashSet::new(),
            refs: HashSet::new(),
            last_use: HashMap::new(),
            decl_depth: HashMap::new(),
            loops: vec![],
            effect: false,
            calls: vec![],
            ret: ret.clone(),
            formatter: None,
            in_closure: false,
            discard: None,
        };
        let _ = locals_len;
        fx.find_uses(body);
        let mut heads = Vec::new();
        let mut preamble: Vec<String> = Vec::new();
        let has_self = decl.receiver.is_some();
        for (k, id) in params.iter().enumerate() {
            if has_self && k == 0 {
                if decl.receiver != Some(Receiver::Value) {
                    fx.refs.insert(*id);
                }
                let name = fx.name_local_as(*id, "self_");
                let t = fx.local_ty(*id);
                let t = fx.g.bt_type(&t, f.line);
                heads.push(format!("{name}: {t}"));
                continue;
            }
            let (pat, ty) = &decl.params[k - has_self as usize];
            if is_fmt {
                // The formatter: text collected and returned.
                let out = fx.fresh("out");
                preamble.push(format!("{out} := \"\""));
                fx.formatter = Some((*id, out));
                continue;
            }
            let ty_bt = {
                let t = fx.param_ty(*id, pat);
                fx.g.bt_type(&t, f.line)
            };
            let is_ref = matches!(ty, Type::Ref(..));
            match &pat.kind {
                PatKind::Bind { .. } => {
                    if is_ref {
                        fx.refs.insert(*id);
                    }
                    let n = fx.name_local(*id);
                    heads.push(format!("{n}: {ty_bt}"));
                }
                _ => {
                    let n = fx.fresh("arg");
                    heads.push(format!("{n}: {ty_bt}"));
                    let t = fx.pat_ty(pat);
                    let saved = std::mem::take(&mut fx.lines);
                    fx.destructure(pat, &n, &t);
                    preamble.append(&mut fx.lines);
                    fx.lines = saved;
                }
            }
        }
        fx.lines = preamble;
        let value_ret = if is_fmt { Ty::Str } else { ret.clone() };
        if is_fmt {
            fx.block_stmts(body, None);
            let out = fx.formatter.as_ref().unwrap().1.clone();
            fx.lines.push(out);
        } else if value_ret == Ty::Unit {
            fx.block_stmts(body, None);
        } else {
            fx.block_stmts(body, Some(&value_ret));
        }
        let lines = std::mem::take(&mut fx.lines);
        let effect = fx.effect;
        let calls = fx.calls.clone();
        let suffix = if value_ret == Ty::Unit { String::new() } else { format!(" -> {}", self.bt_type(&value_ret, f.line)) };
        self.fns[i] = Some(FnOut {
            name,
            head: format!("({}){}", heads.join(", "), suffix),
            body: lines.join("\n"),
            effect,
            calls,
            line: f.line,
        });
    }

    fn assemble(&mut self, main: Option<usize>, files: &[String]) -> String {
        // A function needs `!` if it prints, or calls one that does.
        let mut effect: Vec<bool> = self.fns.iter().map(|f| f.as_ref().is_some_and(|f| f.effect)).collect();
        loop {
            let mut changed = false;
            for (i, f) in self.fns.iter().enumerate() {
                if let Some(f) = f
                    && !effect[i]
                    && f.calls.iter().any(|c| effect[*c])
                {
                    effect[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let full: Vec<String> = self
            .insts
            .iter()
            .enumerate()
            .map(|(i, x)| if effect[i] { format!("{}!", x.name) } else { x.name.clone() })
            .collect();
        // Not "Translated from": that header means arithmetic wraps, and here it stops as Rust does.
        let mut out = format!("// From Rust, by bt-feature-rust {}.\n\n", env!("CARGO_PKG_VERSION"));
        for t in &self.types {
            out.push_str(t);
            out.push('\n');
        }
        for h in self.helpers.values() {
            out.push_str(&indent(h));
            out.push('\n');
        }
        for (i, f) in self.fns.iter().enumerate() {
            let Some(f) = f else { continue };
            if let Some(file) = files.get((f.line / crate::LINES_PER_FILE) as usize) {
                out.push_str(&format!("// from {file}:{}\n", f.line % crate::LINES_PER_FILE));
            }
            let text = format!("fn {}{} {{\n{}\n}}", full[i], f.head, f.body);
            out.push_str(&indent(&names(&text, &full)));
            out.push('\n');
        }
        if let Some(m) = main
            && self.fns[m].is_some()
        {
            let ret = &self.fns[m].as_ref().unwrap().head;
            if ret.contains(" -> ") {
                out.push_str(&format!("result := {}()\nif not result.ok {{\n    write!(stderr, \"Error\\n\")\n    exit!(1)\n}}\n", full[m]));
            } else {
                out.push_str(&format!("{}()\n", full[m]));
            }
        }
        out
    }
}

/// Puts the final names in place of the marks.
fn names(text: &str, full: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split(MARK);
    out.push_str(parts.next().unwrap_or(""));
    while let (Some(id), Some(after)) = (parts.next(), parts.next()) {
        out.push_str(&full[id.parse::<usize>().unwrap()]);
        out.push_str(after);
    }
    out
}

/// Indents by the braces outside strings.
pub fn indent(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() {
            continue;
        }
        let (mut open, mut close, mut leading) = (0usize, 0usize, 0usize);
        let mut quoted = false;
        let mut chars = line.chars();
        let mut at_start = true;
        while let Some(c) = chars.next() {
            match c {
                '\\' if quoted => {
                    chars.next();
                }
                '"' => quoted = !quoted,
                '{' if !quoted => open += 1,
                '}' if !quoted => {
                    close += 1;
                    if at_start {
                        leading += 1;
                    }
                }
                _ => {}
            }
            if c != '}' {
                at_start = false;
            }
        }
        for _ in 0..depth.saturating_sub(leading) {
            out.push_str("    ");
        }
        out.push_str(line);
        out.push('\n');
        depth = (depth + open).saturating_sub(close);
    }
    out
}

pub fn clean(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    let n = if n.chars().next().is_some_and(|c| c.is_ascii_digit()) { format!("x{n}") } else { n };
    match n.as_str() {
        "" | "_" => "x".into(),
        _ => n,
    }
}

/// A BackTape string literal.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl<'e, 'p> F<'e, 'p> {
    pub fn line(&mut self, s: impl Into<String>) {
        self.lines.push(s.into());
    }

    pub fn error(&mut self, line: u32, what: impl Into<String>) {
        self.g.error(line, what);
    }

    pub fn fresh(&mut self, base: &str) -> String {
        let base = clean(base);
        let mut name = base.clone();
        let mut n = 2;
        while self.used.contains(&name) || self.g.used.contains(&name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        self.used.insert(name.clone());
        name
    }

    pub fn name_local(&mut self, id: usize) -> String {
        if let Some(n) = self.names.get(&id) {
            return n.clone();
        }
        let base = self.c.locals[id].name.clone();
        let n = self.fresh(&base);
        self.names.insert(id, n.clone());
        self.decl_depth.insert(id, self.loops.len());
        n
    }

    fn name_local_as(&mut self, id: usize, base: &str) -> String {
        let n = self.fresh(base);
        self.names.insert(id, n.clone());
        self.decl_depth.insert(id, 0);
        n
    }

    /// The final type of an expression.
    pub fn ty(&self, e: &Expr) -> Ty {
        match self.c.expr_ty.get(&e.id) {
            Some(t) => self.c.infer.finish(t),
            None => Ty::Unit,
        }
    }

    pub fn pat_ty(&self, p: &Pat) -> Ty {
        match self.c.pat_ty.get(&p.id) {
            Some(t) => self.c.infer.finish(t),
            None => Ty::Unit,
        }
    }

    pub fn local_ty(&self, id: usize) -> Ty {
        self.c.infer.finish(&self.c.locals[id].ty)
    }

    fn param_ty(&self, id: usize, pat: &Pat) -> Ty {
        if id == usize::MAX { self.pat_ty(pat) } else { self.local_ty(id) }
    }

    pub fn finish(&self, t: &Ty) -> Ty {
        self.c.infer.finish(t)
    }

    /// The text of the lines `f` writes, then its value, as a block.
    pub fn nested(&mut self, f: impl FnOnce(&mut Self) -> Option<String>) -> String {
        let saved = std::mem::take(&mut self.lines);
        let v = f(self);
        if let Some(v) = v {
            self.lines.push(v);
        }
        let body = std::mem::replace(&mut self.lines, saved);
        if body.is_empty() { "{ }".into() } else { format!("{{\n{}\n}}", body.join("\n")) }
    }

    // ---- which locals are read later ----

    fn find_uses(&mut self, b: &Block) {
        let res = &self.c.res;
        let mut out: HashMap<usize, Id> = HashMap::new();
        walk_block(b, &mut |e| {
            if let Some(Resolved::Local(id)) = res.get(&e.id) {
                let at = out.entry(*id).or_insert(0);
                *at = (*at).max(e.id);
            }
        });
        self.last_use = out;
    }

    /// Whether a read of `e` must copy: Rust copies here and the original can be seen again.
    pub fn owned(&mut self, e: &Expr, v: String) -> String {
        let t = self.ty(e);
        // A borrow is the value itself, never a copy of it.
        if !self.g.is_aggregate(&t) || matches!(e.kind, ExprKind::Ref(..)) {
            return v;
        }
        let needs = match &strip(e).kind {
            ExprKind::Path(_) => match self.c.res.get(&strip(e).id) {
                Some(Resolved::Local(id)) => {
                    let id = *id;
                    if self.refs.contains(&id) {
                        false
                    } else {
                        let outer_loop = self.decl_depth.get(&id).is_some_and(|d| *d < self.loops.len());
                        outer_loop || self.last_use.get(&id).is_some_and(|u| *u > strip(e).id)
                    }
                }
                _ => false,
            },
            ExprKind::Field(..) | ExprKind::Index(..) => true,
            ExprKind::Deref(_) => true,
            _ => false,
        };
        if needs { self.g.clone_value(&t, &v) } else { v }
    }

    // ---- blocks and statements ----

    /// Writes a block's statements; with `want`, its last value is the result.
    pub fn block_stmts(&mut self, b: &Block, want: Option<&Ty>) {
        for s in &b.stmts {
            self.statement(s);
        }
        match (&b.tail, want) {
            (Some(e), Some(_)) => {
                let v = self.expr(e);
                let v = self.owned(e, v);
                if !v.is_empty() {
                    self.line(v);
                }
            }
            (Some(e), None) => self.stmt_expr(e),
            _ => {}
        }
    }

    /// A block used for its value.
    pub fn block_value(&mut self, b: &Block, t: &Ty) -> String {
        let t = t.clone();
        self.nested(move |f| {
            if t == Ty::Unit {
                f.block_stmts(b, None);
                None
            } else {
                f.block_stmts(b, Some(&t));
                None
            }
        })
    }

    pub fn statement(&mut self, s: &Stmt) {
        match s {
            Stmt::Let { pat, init, other, line, .. } => {
                let t = self.pat_ty(pat);
                match (init, other) {
                    (None, _) => {
                        // Declared now, assigned later: give it something of the right type.
                        match &pat.kind {
                            PatKind::Bind { .. } => {
                                if let Some(PatRes::Local(id)) = self.c.pat_res.get(&pat.id).cloned() {
                                    let n = self.name_local(id);
                                    let z = self.g.zero(&t, *line);
                                    let ty = self.g.bt_type(&t, *line);
                                    self.line(format!("{n}: {ty} := {z}"));
                                }
                            }
                            _ => self.error(*line, "a pattern declared without a value"),
                        }
                    }
                    (Some(e), None) => {
                        if matches!(strip(e).kind, ExprKind::Closure { .. }) && !matches!(e.kind, ExprKind::Closure { .. }) {
                            self.error(*line, "a borrowed closure");
                        }
                        let v = self.expr(e);
                        let is_ref = matches!(e.kind, ExprKind::Ref(..));
                        let v = if is_ref { v } else { self.owned(e, v) };
                        match &pat.kind {
                            PatKind::Bind { sub: None, .. } if matches!(self.c.pat_res.get(&pat.id), Some(PatRes::Local(_))) => {
                                let Some(PatRes::Local(id)) = self.c.pat_res.get(&pat.id).cloned() else { unreachable!() };
                                if is_ref {
                                    self.refs.insert(id);
                                }
                                let n = self.name_local(id);
                                if t == Ty::Unit {
                                    if !v.is_empty() {
                                        self.line(v);
                                    }
                                } else if needs_annotation(&t, &v) {
                                    let ty = self.g.bt_type(&t, *line);
                                    self.line(format!("{n}: {ty} := {v}"));
                                } else {
                                    self.line(format!("{n} := {v}"));
                                }
                            }
                            PatKind::Wild => {
                                if t != Ty::Unit && !v.is_empty() {
                                    let n = self.fresh("unused");
                                    self.line(format!("{n} := {v}"));
                                } else if !v.is_empty() {
                                    self.line(v);
                                }
                            }
                            _ => {
                                let v = self.bind_temp(v, &t, *line);
                                if is_ref && let Some(PatRes::Local(id)) = self.c.pat_res.get(&pat.id) {
                                    self.refs.insert(*id);
                                }
                                self.destructure(pat, &v, &t);
                            }
                        }
                    }
                    (Some(e), Some(else_block)) => {
                        let v = self.expr(e);
                        let v = self.bind_temp(v, &t, *line);
                        let (cond, binds) = self.pattern(pat, &v, &t);
                        let no = self.nested(|f| {
                            f.block_stmts(else_block, None);
                            None
                        });
                        self.line(format!("if not ({cond}) {no}"));
                        self.apply_binds(binds);
                    }
                }
            }
            Stmt::Expr(e) => self.stmt_expr(e),
            Stmt::Item(_) => {}
        }
    }

    /// An expression evaluated for what it does.
    pub fn stmt_expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::If(..) | ExprKind::Match(..) | ExprKind::Block(..) => {
                let v = self.control(e, false);
                if !v.is_empty() && v != "{ }" {
                    self.line(v);
                }
            }
            _ => {
                self.discard = Some(e.id);
                let v = self.expr(e);
                self.discard = None;
                if !v.is_empty() && !is_atom(&v) {
                    let t = self.ty(e);
                    if (v.contains('(') && v.ends_with(')')) && (t == Ty::Unit || t == Ty::Never) {
                        self.line(v);
                    } else if t != Ty::Unit && t != Ty::Never {
                        let n = self.fresh("unused");
                        self.line(format!("{n} := {v}"));
                    } else {
                        self.line(v);
                    }
                }
            }
        }
    }

    /// Keeps a value in a variable unless it is one already.
    pub fn bind_temp(&mut self, v: String, t: &Ty, line: u32) -> String {
        if is_atom(&v) {
            return v;
        }
        let n = self.fresh("t");
        if needs_annotation(t, &v) {
            let ty = self.g.bt_type(t, line);
            self.line(format!("{n}: {ty} := {v}"));
        } else {
            self.line(format!("{n} := {v}"));
        }
        n
    }

    /// Several operands, left to right: an earlier one is kept in a variable if a later one needs
    /// statements that could change it.
    pub fn operands(&mut self, es: &[&Expr]) -> Vec<String> {
        self.operands_lent(es, &[])
    }

    /// As `operands`; the ones marked `lent` go to a parameter that borrows, so are never copied.
    pub fn operands_lent(&mut self, es: &[&Expr], lent: &[bool]) -> Vec<String> {
        let mut parts: Vec<(Vec<String>, String)> = Vec::new();
        for (i, e) in es.iter().enumerate() {
            let saved = std::mem::take(&mut self.lines);
            let v = self.expr(e);
            let v = if lent.get(i) == Some(&true) { v } else { self.owned(e, v) };
            let pre = std::mem::replace(&mut self.lines, saved);
            parts.push((pre, v));
        }
        let mut out = Vec::new();
        for i in 0..parts.len() {
            let pre = std::mem::take(&mut parts[i].0);
            self.lines.extend(pre);
            let mut v = parts[i].1.clone();
            let later_writes = parts[i + 1..].iter().any(|(pre, v)| !pre.is_empty() || v.contains(MARK));
            if later_writes && !is_literal(&v) {
                let t = self.ty(es[i]);
                let n = self.fresh("t");
                if needs_annotation(&t, &v) {
                    let ty = self.g.bt_type(&t, es[i].line);
                    self.line(format!("{n}: {ty} := {v}"));
                } else {
                    self.line(format!("{n} := {v}"));
                }
                v = n;
            }
            out.push(v);
        }
        out
    }

    // ---- expressions ----

    /// `if`, `match` and blocks, as a value when `value` is set.
    fn control(&mut self, e: &Expr, value: bool) -> String {
        let t = if value { self.ty(e) } else { Ty::Unit };
        match &e.kind {
            // BackTape has no bare blocks, and names here are all different, so a block is its
            // statements followed by its value.
            ExprKind::Block(b, None) => {
                for s in &b.stmts {
                    self.statement(s);
                }
                match &b.tail {
                    Some(tail) if t != Ty::Unit && t != Ty::Never => {
                        let v = self.expr(tail);
                        self.owned(tail, v)
                    }
                    Some(tail) => {
                        self.stmt_expr(tail);
                        String::new()
                    }
                    None => String::new(),
                }
            }
            ExprKind::Block(b, Some(label)) => {
                let result = (t != Ty::Unit && t != Ty::Never).then(|| self.fresh("value"));
                if let Some(r) = &result {
                    let ty = self.g.bt_type(&t, e.line);
                    let z = self.g.zero(&t, e.line);
                    self.line(format!("{r}: {ty} := {z}"));
                }
                // A labelled block is a loop that runs once.
                self.loops.push(LoopCtx { label: Some(label.clone()), result: result.clone(), brk: None, cnt: None, stop: None });
                let body = self.nested(|f| {
                    let v = match &b.tail {
                        Some(tail) if result.is_some() => {
                            for s in &b.stmts {
                                f.statement(s);
                            }
                            let v = f.expr(tail);
                            Some(format!("{} = {v}", result.as_ref().unwrap()))
                        }
                        _ => {
                            f.block_stmts(b, None);
                            None
                        }
                    };
                    if let Some(v) = v {
                        f.line(v);
                    }
                    Some("break".into())
                });
                let ctx = self.loops.pop().unwrap();
                self.finish_loop("while true", body, &ctx);
                result.unwrap_or_default()
            }
            ExprKind::If(cond, then, other) => {
                if matches!(strip(cond).kind, ExprKind::Let(..)) || contains_let(cond) {
                    return self.if_let(cond, then, other.as_deref(), &t);
                }
                let c = self.expr(cond);
                let a = self.block_value(then, &t);
                match other {
                    Some(o) => {
                        let b = self.else_branch(o, &t, value);
                        format!("if {c} {a} else {b}")
                    }
                    None => format!("if {c} {a}"),
                }
            }
            ExprKind::Match(s, arms) => self.match_expr(e, s, arms, &t),
            _ => unreachable!("not a control expression"),
        }
    }

    fn else_branch(&mut self, o: &Expr, t: &Ty, value: bool) -> String {
        match &o.kind {
            ExprKind::If(cond, then, other) => {
                let needs_lines = contains_let(cond);
                if needs_lines {
                    return self.nested(|f| {
                        let v = f.if_let(cond, then, other.as_deref(), t);
                        if value {
                            Some(v)
                        } else {
                            f.line(v);
                            None
                        }
                    });
                }
                let saved = std::mem::take(&mut self.lines);
                let c = self.expr(cond);
                let pre = std::mem::replace(&mut self.lines, saved);
                let a = self.block_value(then, t);
                let rest = match other {
                    Some(o) => format!(" else {}", self.else_branch(o, t, value)),
                    None => String::new(),
                };
                if pre.is_empty() {
                    format!("if {c} {a}{rest}")
                } else {
                    // The condition needs statements first: nest one level.
                    format!("{{\n{}\nif {c} {a}{rest}\n}}", pre.join("\n"))
                }
            }
            _ => match &o.kind {
                ExprKind::Block(b, None) => self.block_value(b, t),
                _ => self.nested(|f| {
                    if value {
                        Some(f.expr(o))
                    } else {
                        f.stmt_expr(o);
                        None
                    }
                }),
            },
        }
    }

    pub fn expr(&mut self, e: &Expr) -> String {
        let line = e.line;
        match &e.kind {
            ExprKind::Lit(l) => self.literal(e, l),
            ExprKind::Path(p) => self.path(e, p),
            ExprKind::Unary(op, a) => self.unary(e, op, a),
            ExprKind::Binary(op, a, b) => self.binary(e, op, a, b),
            ExprKind::Assign(a, b) => {
                self.assign(e.id, a, None, b);
                String::new()
            }
            ExprKind::AssignOp(op, a, b) => {
                self.assign(e.id, a, Some(op), b);
                String::new()
            }
            ExprKind::Call(f, args) => self.call(e, f, args),
            ExprKind::Method { recv, name, args, .. } => self.method(e, recv, name, args),
            ExprKind::Field(a, name) => {
                let at = self.ty(a);
                let v = self.expr(a);
                self.g.field(&at, &v, name, line)
            }
            ExprKind::Index(a, i) => self.index(e, a, i),
            ExprKind::Tuple(es) => {
                if es.is_empty() {
                    return String::new();
                }
                let t = self.ty(e);
                let name = self.g.bt_type(&t, line);
                let vs = self.operands(&es.iter().collect::<Vec<_>>());
                let fields: Vec<String> = vs.iter().enumerate().map(|(i, v)| format!("f{i}: {v}")).collect();
                format!("{name} {{ {} }}", fields.join(", "))
            }
            ExprKind::Array(es) => {
                let vs = self.operands(&es.iter().collect::<Vec<_>>());
                format!("[{}]", vs.join(", "))
            }
            ExprKind::Repeat(x, n) => {
                let t = self.ty(x);
                let v = self.expr(x);
                let nv = self.expr(n);
                let v = self.bind_temp(v, &t, line);
                let list = self.fresh("list");
                let ty = self.g.bt_type(&Ty::Vec(Box::new(t.clone())), line);
                self.line(format!("{list}: {ty} := []"));
                let i = self.fresh("i");
                let item = if self.g.is_aggregate(&t) { self.g.clone_value(&t, &v) } else { v };
                self.line(format!("for {i} in 0..{nv} {{\n{list}.push({item})\n}}"));
                list
            }
            ExprKind::Struct { fields, base, .. } => self.struct_literal(e, fields, base.as_deref()),
            ExprKind::Range(..) => {
                self.error(line, "a range kept as a value");
                "0".into()
            }
            ExprKind::Block(..) | ExprKind::If(..) | ExprKind::Match(..) => {
                let v = self.control(e, true);
                let t = self.ty(e);
                if t == Ty::Unit {
                    if !v.is_empty() && v != "{ }" {
                        self.line(v);
                    }
                    return String::new();
                }
                v
            }
            ExprKind::Let(..) => {
                self.error(line, "`let` outside the condition of an `if` or `while`");
                "false".into()
            }
            ExprKind::While(cond, body, label) => {
                self.while_loop(e, cond, body, label.clone());
                String::new()
            }
            ExprKind::Loop(body, label) => self.forever(e, body, label.clone()),
            ExprKind::For(p, it, body, label) => {
                self.for_loop(p, it, body, label.clone());
                String::new()
            }
            ExprKind::Closure { params, body, .. } => self.closure(e, params, body),
            ExprKind::Ref(a, _) | ExprKind::Deref(a) => self.expr(a),
            ExprKind::Cast(a, _) => self.cast(e, a),
            ExprKind::Try(a) => self.try_op(e, a),
            ExprKind::Return(v) => {
                if self.in_closure {
                    self.error(line, "`return` inside a closure");
                }
                if self.formatter.is_some() {
                    let out = self.formatter.as_ref().unwrap().1.clone();
                    if let Some(v) = v {
                        self.stmt_expr(v);
                    }
                    self.line(format!("return {out}"));
                    return String::new();
                }
                match v {
                    Some(v) if self.ty(v) != Ty::Unit => {
                        let value = self.expr(v);
                        let value = self.owned(v, value);
                        self.line(format!("return {value}"));
                    }
                    Some(v) => {
                        self.stmt_expr(v);
                        self.line("return");
                    }
                    None => self.line("return"),
                }
                String::new()
            }
            ExprKind::Break(label, v) => {
                self.jump(line, label.as_deref(), v.as_deref(), true);
                String::new()
            }
            ExprKind::Continue(label) => {
                self.jump(line, label.as_deref(), None, false);
                String::new()
            }
            ExprKind::Macro(name, args) => self.macro_call(e, name, args),
        }
    }

    /// A value wanted where a branch cannot give one: after it never returns.
    pub fn never(&mut self, t: &Ty, why: &str, line: u32) -> String {
        if *t == Ty::Unit || *t == Ty::Never {
            return format!("assert(false, {})", quote(why));
        }
        let ty = self.g.bt_type(t, line);
        let name = format!("never_{}__", self.g.mangle(t));
        if !self.g.helpers.contains_key(&name) {
            self.g.helpers.insert(name.clone(), format!("fn {name}(why: str) -> {ty} {{\nassert(false, why)\n{name}(why)\n}}"));
        }
        format!("{name}({})", quote(why))
    }

    // ---- loops ----

    fn jump(&mut self, line: u32, label: Option<&str>, value: Option<&Expr>, is_break: bool) {
        let at = match label {
            Some(l) => self.loops.iter().rposition(|x| x.label.as_deref() == Some(l)),
            None => self.loops.len().checked_sub(1),
        };
        let Some(at) = at else {
            self.error(line, "a `break` or `continue` this translator cannot place");
            return;
        };
        if let Some(v) = value {
            let value = self.expr(v);
            match self.loops[at].result.clone() {
                Some(r) => {
                    let value = self.owned(v, value);
                    self.line(format!("{r} = {value}"));
                }
                None => {
                    if !value.is_empty() {
                        self.line(value);
                    }
                }
            }
        }
        if let Some(stop) = self.loops[at].stop.clone()
            && is_break
        {
            self.line(format!("{stop} = true"));
        }
        if at + 1 == self.loops.len() {
            self.line(if is_break { "break" } else { "continue" });
            return;
        }
        // Leaving inner loops: set the flag of the target and break out one at a time.
        let existing = if is_break { self.loops[at].brk.clone() } else { self.loops[at].cnt.clone() };
        let flag = match existing {
            Some(f) => f,
            None => {
                let f = self.fresh(if is_break { "leave" } else { "again" });
                if is_break {
                    self.loops[at].brk = Some(f.clone());
                } else {
                    self.loops[at].cnt = Some(f.clone());
                }
                f
            }
        };
        self.line(format!("{flag} = true"));
        self.line("break");
    }

    /// Writes a loop, with the flags its labelled jumps need around it.
    pub fn finish_loop(&mut self, head: &str, body: String, ctx: &LoopCtx) {
        for f in [&ctx.brk, &ctx.cnt].into_iter().flatten() {
            self.line(format!("{f} := false"));
        }
        self.line(format!("{head} {body}"));
        self.propagate();
    }

    /// After an inner loop: carry a pending labelled jump outwards.
    pub fn propagate(&mut self) {
        let depth = self.loops.len();
        if depth == 0 {
            return;
        }
        let mut checks = Vec::new();
        for (i, l) in self.loops.iter().enumerate() {
            if i + 1 == depth {
                if let Some(f) = &l.cnt {
                    checks.push(format!("if {f} {{\n{f} = false\ncontinue\n}}"));
                }
                if let Some(f) = &l.brk {
                    checks.push(format!("if {f} {{\nbreak\n}}"));
                }
            } else {
                for f in [&l.brk, &l.cnt].into_iter().flatten() {
                    checks.push(format!("if {f} {{\nbreak\n}}"));
                }
            }
        }
        self.lines.extend(checks);
    }

    fn while_loop(&mut self, e: &Expr, cond: &Expr, body: &Block, label: Option<String>) {
        self.loops.push(LoopCtx { label, result: None, brk: None, cnt: None, stop: None });
        if contains_let(cond) {
            let text = self.nested(|f| {
                let (c, binds) = f.let_chain(cond);
                f.line(format!("if not ({c}) {{\nbreak\n}}"));
                f.apply_binds(binds);
                f.block_stmts(body, None);
                None
            });
            let ctx = self.loops.pop().unwrap();
            self.finish_loop("while true", text, &ctx);
            return;
        }
        let saved = std::mem::take(&mut self.lines);
        let c = self.expr(cond);
        let pre = std::mem::replace(&mut self.lines, saved);
        let (head, text) = if pre.is_empty() {
            let text = self.nested(|f| {
                f.block_stmts(body, None);
                None
            });
            (format!("while {c}"), text)
        } else {
            let text = self.nested(|f| {
                f.lines.extend(pre);
                f.line(format!("if not ({c}) {{\nbreak\n}}"));
                f.block_stmts(body, None);
                None
            });
            ("while true".to_string(), text)
        };
        let ctx = self.loops.pop().unwrap();
        let _ = e;
        self.finish_loop(&head, text, &ctx);
    }

    fn forever(&mut self, e: &Expr, body: &Block, label: Option<String>) -> String {
        let t = self.ty(e);
        let result = (t != Ty::Unit && t != Ty::Never).then(|| self.fresh("value"));
        if let Some(r) = &result {
            let ty = self.g.bt_type(&t, e.line);
            let z = self.g.zero(&t, e.line);
            self.line(format!("{r}: {ty} := {z}"));
        }
        self.loops.push(LoopCtx { label, result: result.clone(), brk: None, cnt: None, stop: None });
        let text = self.nested(|f| {
            f.block_stmts(body, None);
            None
        });
        let ctx = self.loops.pop().unwrap();
        self.finish_loop("while true", text, &ctx);
        result.unwrap_or_default()
    }

    // ---- conditions with `let` ----

    fn if_let(&mut self, cond: &Expr, then: &Block, other: Option<&Expr>, t: &Ty) -> String {
        let value = *t != Ty::Unit;
        let (c, binds) = self.let_chain(cond);
        let a = self.nested(|f| {
            f.apply_binds(binds);
            if value {
                f.block_stmts(then, Some(t));
            } else {
                f.block_stmts(then, None);
            }
            None
        });
        match other {
            Some(o) => {
                let b = self.else_branch(o, t, value);
                format!("if {c} {a} else {b}")
            }
            None => format!("if {c} {a}"),
        }
    }

    /// The test and bindings of `let P = E`, possibly joined by `&&` with more tests.
    pub fn let_chain(&mut self, cond: &Expr) -> (String, Vec<pat::Bind>) {
        match &cond.kind {
            ExprKind::Let(p, v) => {
                let t = self.ty(v);
                let val = self.expr(v);
                let val = self.bind_temp(val, &t, v.line);
                self.pattern(p, &val, &t)
            }
            ExprKind::Binary("&&", a, b) if contains_let(cond) => {
                let (ca, ba) = self.let_chain(a);
                if contains_let(b) || !ba.is_empty() {
                    self.error(cond.line, "`&&` after an `if let` that binds names");
                    return (ca, ba);
                }
                let cb = self.expr(b);
                (format!("({ca}) and ({cb})"), ba)
            }
            _ => (self.expr(cond), vec![]),
        }
    }
}

/// Whether a type's BackTape value cannot be told from the value written: an empty list, `none`.
fn needs_annotation(t: &Ty, v: &str) -> bool {
    matches!(t, Ty::Option(_)) || v == "[]" || v == "none" || v == "{}" || v.ends_with("?? none")
}

pub fn strip(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Ref(a, _) => strip(a),
        ExprKind::Block(b, None) if b.stmts.is_empty() => match &b.tail {
            Some(t) => strip(t),
            None => e,
        },
        _ => e,
    }
}

pub fn contains_let(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Let(..) => true,
        ExprKind::Binary("&&", a, b) => contains_let(a) || contains_let(b),
        _ => false,
    }
}

/// A name or a literal: reading it twice is free and does nothing.
pub fn is_atom(v: &str) -> bool {
    !v.is_empty() && v.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') || is_literal(v)
}

pub fn is_literal(v: &str) -> bool {
    v == "true" || v == "false" || v == "none" || v.parse::<i64>().is_ok() || (v.len() >= 2 && v.starts_with('"') && v.ends_with('"') && !v[1..v.len() - 1].contains('"'))
}

/// Visits every expression in a block.
pub fn walk_block(b: &Block, f: &mut dyn FnMut(&Expr)) {
    for s in &b.stmts {
        match s {
            Stmt::Let { init, other, .. } => {
                if let Some(e) = init {
                    walk_expr(e, f);
                }
                if let Some(b) = other {
                    walk_block(b, f);
                }
            }
            Stmt::Expr(e) => walk_expr(e, f),
            Stmt::Item(_) => {}
        }
    }
    if let Some(t) = &b.tail {
        walk_expr(t, f);
    }
}

pub fn walk_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Lit(_) | ExprKind::Path(_) | ExprKind::Continue(_) => {}
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Ref(a, _) | ExprKind::Deref(a) | ExprKind::Cast(a, _) | ExprKind::Try(a) | ExprKind::Let(_, a) => walk_expr(a, f),
        ExprKind::Binary(_, a, b) | ExprKind::Assign(a, b) | ExprKind::AssignOp(_, a, b) | ExprKind::Index(a, b) | ExprKind::Repeat(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::Call(a, args) => {
            walk_expr(a, f);
            args.iter().for_each(|x| walk_expr(x, f));
        }
        ExprKind::Method { recv, args, .. } => {
            walk_expr(recv, f);
            args.iter().for_each(|x| walk_expr(x, f));
        }
        ExprKind::Tuple(es) | ExprKind::Array(es) | ExprKind::Macro(_, es) => es.iter().for_each(|x| walk_expr(x, f)),
        ExprKind::Struct { fields, base, .. } => {
            fields.iter().for_each(|(_, x)| walk_expr(x, f));
            if let Some(b) = base {
                walk_expr(b, f);
            }
        }
        ExprKind::Range(a, b, _) => {
            for x in [a, b].into_iter().flatten() {
                walk_expr(x, f);
            }
        }
        ExprKind::Block(b, _) | ExprKind::Loop(b, _) => walk_block(b, f),
        ExprKind::If(c, t, o) => {
            walk_expr(c, f);
            walk_block(t, f);
            if let Some(o) = o {
                walk_expr(o, f);
            }
        }
        ExprKind::While(c, b, _) => {
            walk_expr(c, f);
            walk_block(b, f);
        }
        ExprKind::For(_, it, b, _) => {
            walk_expr(it, f);
            walk_block(b, f);
        }
        ExprKind::Match(s, arms) => {
            walk_expr(s, f);
            for a in arms {
                if let Some(g) = &a.guard {
                    walk_expr(g, f);
                }
                walk_expr(&a.body, f);
            }
        }
        ExprKind::Closure { body, .. } => walk_expr(body, f),
        ExprKind::Return(v) | ExprKind::Break(_, v) => {
            if let Some(v) = v {
                walk_expr(v, f);
            }
        }
    }
}
