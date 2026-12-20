//! Names the translator will not translate, found by reading every path, type, literal and
//! attribute of a file. The rule is to say so, with the line, and never to guess.

use crate::ast::*;
use crate::lexer::Tok;

pub struct Refuser {
    pub found: Vec<(u32, String)>,
}

const DERIVES: [&str; 9] = ["Clone", "Copy", "Debug", "PartialEq", "Eq", "PartialOrd", "Ord", "Default", "Hash"];

fn refused_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Rc" => "Rc",
        "Arc" => "Arc",
        "RefCell" => "RefCell",
        "Cell" => "Cell",
        "Mutex" => "Mutex",
        "RwLock" => "RwLock",
        "Weak" => "Weak",
        "Pin" => "Pin",
        "f32" => "f32",
        "u128" => "u128",
        "i128" => "i128",
        "thread" => "threads",
        "mpsc" => "channels",
        "AtomicUsize" | "AtomicBool" | "AtomicI32" | "AtomicU32" | "AtomicI64" | "AtomicU64" | "AtomicIsize" => "atomics",
        "Any" | "TypeId" => "std::any",
        "PhantomData" => "PhantomData",
        _ => return None,
    })
}

impl Refuser {
    pub fn new() -> Refuser {
        Refuser { found: vec![] }
    }

    fn say(&mut self, line: u32, what: &str) {
        if !self.found.iter().any(|(l, w)| *l == line && w == what) {
            self.found.push((line, what.to_string()));
        }
    }

    pub fn file(&mut self, f: &File) {
        for i in &f.items {
            self.item(i);
        }
    }

    fn attrs(&mut self, line: u32, attrs: &[Attr]) {
        for a in attrs {
            let line = a.tokens.first().map_or(line, |t| t.line);
            match a.name.as_str() {
                "derive" => {
                    // Split the tokens between the parentheses at commas.
                    let mut cur = String::new();
                    let mut names = Vec::new();
                    for t in a.tokens.iter().skip(2) {
                        match &t.tok {
                            Tok::P(",") | Tok::Close(')') => {
                                if !cur.is_empty() {
                                    names.push(std::mem::take(&mut cur));
                                }
                            }
                            Tok::Ident(w) => cur.push_str(w),
                            Tok::P("::") => cur.push_str("::"),
                            _ => {}
                        }
                    }
                    for n in names {
                        if !DERIVES.contains(&n.as_str()) {
                            self.say(line, &format!("derive({n})"));
                        }
                    }
                }
                "proc_macro" | "proc_macro_derive" | "proc_macro_attribute" => self.say(line, "procedural macros"),
                "no_mangle" | "link" | "link_name" => self.say(line, &format!("#[{}]", a.name)),
                _ => {}
            }
        }
    }

    fn item(&mut self, i: &Item) {
        self.attrs(i.line, &i.attrs);
        match &i.kind {
            ItemKind::Fn(f) => self.function(i.line, f),
            ItemKind::Struct(s) => {
                self.generics(i.line, &s.generics);
                self.fields(i.line, &s.fields);
            }
            ItemKind::Enum(e) => {
                self.generics(i.line, &e.generics);
                for (_, f, d) in &e.variants {
                    self.fields(i.line, f);
                    if let Some(d) = d {
                        self.expr(d);
                    }
                }
            }
            ItemKind::Impl(im) => {
                self.generics(i.line, &im.generics);
                if let Some(t) = &im.trait_path {
                    self.path(t);
                }
                self.ty(i.line, &im.target);
                for it in &im.items {
                    self.item(it);
                }
            }
            ItemKind::Trait(t) => {
                for it in &t.items {
                    self.item(it);
                }
            }
            ItemKind::Const { ty, value, .. } => {
                self.ty(i.line, ty);
                self.expr(value);
            }
            ItemKind::Mod { items, .. } => {
                for it in items {
                    self.item(it);
                }
            }
            ItemKind::Use(entries) => {
                for e in entries {
                    for seg in &e.path {
                        if let Some(n) = refused_name(seg) {
                            self.say(i.line, n);
                        }
                    }
                    if e.path.first().is_some_and(|s| s == "std")
                        && let Some(m) = e.path.get(1)
                            && matches!(m.as_str(), "fs" | "net" | "process" | "env" | "io" | "os" | "ffi" | "alloc" | "ptr" | "mem")
                            && !(m == "io" && e.path.len() <= 2)
                            && !(m == "fs" && matches!(e.path.get(2).map(String::as_str), Some("File" | "read_to_string")))
                            && !matches!(e.path.get(2).map(String::as_str), Some("Write" | "Read" | "stdin" | "stdout" | "stderr" | "BufRead" | "BufReader"))
                        {
                            self.say(i.line, &format!("std::{m}"));
                        }
                }
            }
            ItemKind::TypeAlias { ty, .. } => self.ty(i.line, ty),
            ItemKind::MacroRules { .. } => {}
        }
    }

    fn generics(&mut self, line: u32, g: &Generics) {
        for (_, bounds) in &g.params {
            for b in bounds {
                self.path(b);
            }
        }
        let _ = line;
    }

    fn fields(&mut self, line: u32, f: &Fields) {
        match f {
            Fields::Unit => {}
            Fields::Tuple(ts) => ts.iter().for_each(|t| self.ty(line, t)),
            Fields::Named(fs) => fs.iter().for_each(|(_, t)| self.ty(line, t)),
        }
    }

    fn function(&mut self, line: u32, f: &FnDecl) {
        self.generics(line, &f.generics);
        for (p, t) in &f.params {
            self.pat(p);
            self.ty(line, t);
            // `&mut` to a plain number cannot be shared with BackTape's by-value numbers.
            if let Type::Ref(inner, true) = t
                && let Type::Path(p) = &**inner
                && p.segs.len() == 1
                && is_scalar(p.last())
            {
                self.say(line, "&mut to a number");
            }
        }
        if let Some(r) = &f.ret {
            self.ty(line, r);
        }
        if let Some(b) = &f.body {
            self.block(b);
        }
    }

    fn path(&mut self, p: &Path) {
        for s in &p.segs {
            if let Some(n) = refused_name(&s.name) {
                self.say(p.line, n);
            }
            for a in &s.args {
                self.ty(p.line, a);
            }
        }
        if p.segs.first().is_some_and(|s| s.name == "std")
            && let Some(m) = p.segs.get(1)
            && matches!(m.name.as_str(), "fs" | "net" | "process" | "env" | "os" | "ffi" | "alloc" | "ptr" | "mem")
            && !(m.name == "fs" && p.segs.get(2).is_some_and(|s| matches!(s.name.as_str(), "File" | "read_to_string")))
        {
            self.say(p.line, &format!("std::{}", m.name));
        }
    }

    #[allow(clippy::only_used_in_recursion)] // `line` is kept so the callers need not change
    fn ty(&mut self, line: u32, t: &Type) {
        match t {
            Type::Path(p) => self.path(p),
            Type::Ref(inner, _) | Type::Slice(inner) => self.ty(line, inner),
            Type::Tuple(ts) => ts.iter().for_each(|t| self.ty(line, t)),
            Type::Array(inner, n) => {
                self.ty(line, inner);
                self.expr(n);
            }
            Type::Fn(args, ret) | Type::ImplFn(args, ret) => {
                args.iter().for_each(|t| self.ty(line, t));
                self.ty(line, ret);
            }
            Type::Never | Type::Infer => {}
        }
    }

    fn pat(&mut self, p: &Pat) {
        match &p.kind {
            PatKind::Wild | PatKind::Rest => {}
            PatKind::Bind { sub, .. } => {
                if let Some(s) = sub {
                    self.pat(s);
                }
            }
            PatKind::Lit(e) => self.expr(e),
            PatKind::Range(a, b, _) => {
                if let Some(a) = a {
                    self.expr(a);
                }
                if let Some(b) = b {
                    self.expr(b);
                }
            }
            PatKind::Tuple(ps) | PatKind::Or(ps) | PatKind::Slice(ps) => ps.iter().for_each(|p| self.pat(p)),
            PatKind::TupleStruct(path, ps) => {
                self.path(path);
                ps.iter().for_each(|p| self.pat(p));
            }
            PatKind::Struct(path, fs, _) => {
                self.path(path);
                fs.iter().for_each(|(_, p)| self.pat(p));
            }
            PatKind::Path(path) => self.path(path),
            PatKind::Ref(p) => self.pat(p),
        }
    }

    fn block(&mut self, b: &Block) {
        for s in &b.stmts {
            match s {
                Stmt::Let { pat, ty, init, other, line } => {
                    self.pat(pat);
                    if let Some(t) = ty {
                        self.ty(*line, t);
                    }
                    if let Some(e) = init {
                        self.expr(e);
                    }
                    if let Some(o) = other {
                        self.block(o);
                    }
                }
                Stmt::Expr(e) => self.expr(e),
                Stmt::Item(i) => self.item(i),
            }
        }
        if let Some(t) = &b.tail {
            self.expr(t);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Lit(Lit::Int(_, s)) | ExprKind::Lit(Lit::Float(_, s)) => {
                if let Some(n) = refused_name(s) {
                    self.say(e.line, n);
                }
            }
            ExprKind::Lit(_) => {}
            ExprKind::Path(p) => self.path(p),
            ExprKind::Unary(_, a) | ExprKind::Deref(a) | ExprKind::Try(a) | ExprKind::Ref(a, _) | ExprKind::Field(a, _) => self.expr(a),
            ExprKind::Binary(_, a, b) | ExprKind::Assign(a, b) | ExprKind::AssignOp(_, a, b) | ExprKind::Index(a, b) | ExprKind::Repeat(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Call(f, args) => {
                self.expr(f);
                args.iter().for_each(|a| self.expr(a));
            }
            ExprKind::Method { recv, turbofish, args, .. } => {
                self.expr(recv);
                turbofish.iter().for_each(|t| self.ty(e.line, t));
                args.iter().for_each(|a| self.expr(a));
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) | ExprKind::Macro(_, es) => es.iter().for_each(|a| self.expr(a)),
            ExprKind::Struct { path, fields, base } => {
                self.path(path);
                fields.iter().for_each(|(_, v)| self.expr(v));
                if let Some(b) = base {
                    self.expr(b);
                }
            }
            ExprKind::Range(a, b, _) => {
                if let Some(a) = a {
                    self.expr(a);
                }
                if let Some(b) = b {
                    self.expr(b);
                }
            }
            ExprKind::Block(b, _) | ExprKind::Loop(b, _) => self.block(b),
            ExprKind::If(c, t, o) => {
                self.expr(c);
                self.block(t);
                if let Some(o) = o {
                    self.expr(o);
                }
            }
            ExprKind::Let(p, v) => {
                self.pat(p);
                self.expr(v);
            }
            ExprKind::While(c, b, _) => {
                self.expr(c);
                self.block(b);
            }
            ExprKind::For(p, it, b, _) => {
                self.pat(p);
                self.expr(it);
                self.block(b);
            }
            ExprKind::Match(s, arms) => {
                self.expr(s);
                for a in arms {
                    self.pat(&a.pat);
                    if let Some(g) = &a.guard {
                        self.expr(g);
                    }
                    self.expr(&a.body);
                }
            }
            ExprKind::Closure { params, ret, body } => {
                for (p, t) in params {
                    self.pat(p);
                    if let Some(t) = t {
                        self.ty(e.line, t);
                    }
                }
                if let Some(r) = ret {
                    self.ty(e.line, r);
                }
                self.expr(body);
            }
            ExprKind::Cast(a, t) => {
                self.expr(a);
                self.ty(e.line, t);
            }
            ExprKind::Return(v) | ExprKind::Break(_, v) => {
                if let Some(v) = v {
                    self.expr(v);
                }
            }
            ExprKind::Continue(_) => {}
        }
    }
}

fn is_scalar(name: &str) -> bool {
    matches!(
        name,
        "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize" | "f64" | "bool" | "char"
    )
}
