//! Type inference for one instance of a function: every expression and pattern gets a type, and
//! every name, call and method gets the thing it refers to. Generics are not carried into the
//! output: each use with different types is checked again with those types, so everything here is
//! concrete (apart from variables still being solved).

// The tree and the types keep more than the translator reads so far.
#![allow(dead_code)]

#[path = "stdcheck.rs"]
mod stdcheck;

use crate::ast::*;
use crate::program::*;
use crate::types::*;
use std::collections::HashMap;

pub struct Local {
    pub name: String,
    pub ty: Ty,
}

/// What a name, call or method in the source turned out to be.
#[derive(Clone, Debug)]
pub enum Resolved {
    Local(usize),
    /// A user function: the generic arguments are impl generics, then the function's own.
    Fn { def: usize, targs: Vec<Ty>, self_ty: Option<Ty> },
    Const(usize),
    Variant { adt: usize, idx: usize, targs: Vec<Ty> },
    Ctor { adt: usize, targs: Vec<Ty> },
    /// A standard-library function by path, such as `Vec::new` or `Some`.
    Std(String),
    /// A method of a standard type; the receiver's type is that of the receiver expression.
    StdMethod(String),
    /// An operator on user types, resolved to the impl's method.
    Op { def: usize, targs: Vec<Ty>, self_ty: Option<Ty> },
}

/// What a pattern's path was.
#[derive(Clone, Debug)]
pub enum PatRes {
    Local(usize),
    Variant { adt: usize, idx: usize },
    Struct { adt: usize },
    Const(usize),
    Some,
    None,
    Ok,
    Err,
}

pub struct Checked {
    pub infer: Infer,
    pub expr_ty: HashMap<Id, Ty>,
    pub pat_ty: HashMap<Id, Ty>,
    pub res: HashMap<Id, Resolved>,
    pub pat_res: HashMap<Id, PatRes>,
    pub locals: Vec<Local>,
    pub params: Vec<usize>,
    pub ret: Ty,
    pub errors: Vec<(u32, String)>,
}

pub struct Instance {
    pub def: usize,
    pub targs: Vec<Ty>,
    pub self_ty: Option<Ty>,
}

/// The names of the generic parameters of a function: those of its impl (or trait), then its own.
pub fn generic_names(prog: &Program, def: usize) -> Vec<String> {
    let f = &prog.fns[def];
    let mut names: Vec<String> = Vec::new();
    if let Some(i) = f.impl_id {
        names.extend(prog.impls[i].generics.params.iter().map(|(n, _)| n.clone()));
    }
    names.extend(f.decl.generics.params.iter().map(|(n, _)| n.clone()));
    names
}

struct Loop {
    label: Option<String>,
    /// The type `break` carries out of a `loop`.
    ty: Ty,
}

pub struct Cx<'p> {
    pub prog: &'p Program,
    pub inf: Infer,
    module: usize,
    env: HashMap<String, Ty>,
    self_ty: Option<Ty>,
    impl_id: Option<usize>,
    scopes: Vec<HashMap<String, usize>>,
    out: Checked,
    ret: Ty,
    loops: Vec<Loop>,
    closure_rets: Vec<Ty>,
    /// `collect()` calls whose target type was not known yet: the target, the item type.
    pending: Vec<(Ty, Ty, u32)>,
    /// `parse()` calls whose error type waits for the number type: (number, error, line).
    parses: Vec<(Ty, Ty, u32)>,
}

type Err = (u32, String);

pub fn check(prog: &Program, inst: &Instance) -> Checked {
    let f = &prog.fns[inst.def];
    let names = generic_names(prog, inst.def);
    let env: HashMap<String, Ty> = names.into_iter().zip(inst.targs.iter().cloned()).collect();
    let mut cx = Cx {
        prog,
        inf: Infer::default(),
        module: f.module,
        env,
        self_ty: inst.self_ty.clone(),
        impl_id: f.impl_id,
        scopes: vec![HashMap::new()],
        out: Checked {
            infer: Infer::default(),
            expr_ty: HashMap::new(),
            pat_ty: HashMap::new(),
            res: HashMap::new(),
            pat_res: HashMap::new(),
            locals: vec![],
            params: vec![],
            ret: Ty::Unit,
            errors: vec![],
        },
        ret: Ty::Unit,
        loops: vec![],
        closure_rets: vec![],
        pending: vec![],
        parses: vec![],
    };
    if cx.self_ty.is_none()
        && let Some(i) = f.impl_id
    {
        let t = cx.lower(&prog.impls[i].target);
        cx.self_ty = t.ok();
    }
    cx.function(f);
    cx.finish()
}

impl<'p> Cx<'p> {
    fn error(&mut self, line: u32, what: impl Into<String>) {
        self.out.errors.push((line, what.into()));
    }

    fn finish(mut self) -> Checked {
        self.flush(true);
        self.out.infer = self.inf;
        self.out
    }

    fn function(&mut self, f: &FnDef) {
        let decl = &f.decl;
        if let Some(r) = decl.receiver {
            let t = self.self_ty.clone().unwrap_or(Ty::Unit);
            let _ = r;
            let id = self.declare("self", t);
            self.out.params.push(id);
        }
        for (pat, ty) in &decl.params {
            let t = match self.lower(ty) {
                Ok(t) => t,
                Err((l, w)) => {
                    self.error(l, w);
                    Ty::Unit
                }
            };
            self.pattern(pat, &t);
            match &pat.kind {
                PatKind::Bind { .. } => {
                    let id = *self.scopes.last().unwrap().values().max().unwrap();
                    let _ = id;
                }
                _ => {}
            }
            // Parameters are the locals declared first, in order, for simple patterns.
            let id = match &pat.kind {
                PatKind::Bind { name, .. } => self.scopes.last().unwrap()[name],
                _ => usize::MAX,
            };
            self.out.params.push(id);
        }
        let ret = match &decl.ret {
            Some(t) => match self.lower(t) {
                Ok(t) => t,
                Err((l, w)) => {
                    self.error(l, w);
                    Ty::Unit
                }
            },
            None => Ty::Unit,
        };
        self.ret = ret.clone();
        self.out.ret = ret.clone();
        if let Some(body) = &decl.body {
            let t = self.block(body, Some(&ret));
            self.unify_at(body.line, &t, &ret, "the function body");
        }
    }

    // ---- scopes ----

    fn declare(&mut self, name: &str, ty: Ty) -> usize {
        self.out.locals.push(Local { name: name.to_string(), ty });
        let id = self.out.locals.len() - 1;
        self.scopes.last_mut().unwrap().insert(name.to_string(), id);
        id
    }

    fn find_local(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn unify_at(&mut self, line: u32, a: &Ty, b: &Ty, what: &str) -> bool {
        if self.inf.unify(a, b) {
            return true;
        }
        let (x, y) = (self.inf.resolve(a), self.inf.resolve(b));
        self.error(line, format!("types do not agree in {what}: {} and {}", show(&self.prog_names(), &x), show(&self.prog_names(), &y)));
        false
    }

    fn prog_names(&self) -> Vec<String> {
        self.prog.adts.iter().map(|a| a.name.clone()).collect()
    }

    // ---- type lowering ----

    pub fn lower(&mut self, t: &Type) -> Result<Ty, Err> {
        let module = self.module;
        let env = self.env.clone();
        let self_ty = self.self_ty.clone();
        lower_type(self.prog, &mut self.inf, module, &env, self_ty.as_ref(), self.impl_id, t)
    }

    // ---- blocks and statements ----

    fn block(&mut self, b: &Block, expected: Option<&Ty>) -> Ty {
        self.scopes.push(HashMap::new());
        let mut diverges = false;
        for s in &b.stmts {
            match s {
                Stmt::Let { pat, ty, init, other, line } => {
                    let declared = match ty {
                        Some(t) => match self.lower(t) {
                            Ok(t) => Some(t),
                            Err((l, w)) => {
                                self.error(l, w);
                                None
                            }
                        },
                        None => None,
                    };
                    let t = match init {
                        Some(e) => {
                            let it = self.expr(e, declared.as_ref());
                            if let Some(d) = &declared {
                                self.unify_at(*line, &it, d, "a let");
                                d.clone()
                            } else {
                                it
                            }
                        }
                        None => declared.unwrap_or_else(|| self.inf.fresh()),
                    };
                    if let Some(o) = other {
                        let ot = self.block(o, None);
                        let _ = ot;
                    }
                    self.pattern(pat, &t);
                }
                Stmt::Expr(e) => {
                    let t = self.expr(e, None);
                    if matches!(self.inf.shallow(&t), Ty::Never) {
                        diverges = true;
                    }
                }
                Stmt::Item(_) => {}
            }
        }
        let t = match &b.tail {
            Some(e) => self.expr(e, expected),
            None if diverges => Ty::Never,
            None => Ty::Unit,
        };
        self.scopes.pop();
        t
    }

    // ---- patterns ----

    fn pattern(&mut self, p: &Pat, ty: &Ty) {
        self.out.pat_ty.insert(p.id, ty.clone());
        match &p.kind {
            PatKind::Wild | PatKind::Rest => {}
            PatKind::Bind { name, sub, .. } => {
                // A lone name may be a unit variant or constant that is in scope.
                if sub.is_none()
                    && let Found::Item(r @ (Res::Variant(..) | Res::Const(_) | Res::Ctor(_))) = self.prog.resolve(self.module, &Path::one(name, p.line), true)
                    && name.chars().next().is_some_and(|c| c.is_uppercase())
                {
                    self.pattern_item(p, r, ty);
                    return;
                }
                let id = self.declare(name, ty.clone());
                self.out.pat_res.insert(p.id, PatRes::Local(id));
                if let Some(s) = sub {
                    self.pattern(s, ty);
                }
            }
            PatKind::Lit(e) => {
                let t = self.expr(e, Some(ty));
                self.unify_at(p.line, &t, ty, "a pattern");
            }
            PatKind::Range(a, b, _) => {
                for e in [a, b].into_iter().flatten() {
                    let t = self.expr(e, Some(ty));
                    self.unify_at(p.line, &t, ty, "a range pattern");
                }
            }
            PatKind::Tuple(ps) => {
                let has_rest = ps.iter().any(|p| matches!(p.kind, PatKind::Rest));
                let shallow = self.inf.shallow(ty);
                match shallow {
                    Ty::Tuple(ts) => {
                        if has_rest {
                            let before = ps.iter().position(|p| matches!(p.kind, PatKind::Rest)).unwrap();
                            let after = ps.len() - before - 1;
                            for (p, t) in ps[..before].iter().zip(&ts) {
                                self.pattern(p, t);
                            }
                            for (p, t) in ps[before + 1..].iter().zip(&ts[ts.len() - after..]) {
                                self.pattern(p, t);
                            }
                        } else if ps.len() == ts.len() {
                            for (p, t) in ps.iter().zip(&ts) {
                                self.pattern(p, t);
                            }
                        } else {
                            self.error(p.line, "a tuple pattern of the wrong length");
                        }
                    }
                    Ty::Var(_) if !has_rest => {
                        let ts: Vec<Ty> = ps.iter().map(|_| self.inf.fresh()).collect();
                        self.inf.unify(ty, &Ty::Tuple(ts.clone()));
                        for (p, t) in ps.iter().zip(&ts) {
                            self.pattern(p, t);
                        }
                    }
                    Ty::Unit if ps.is_empty() => {}
                    _ => self.error(p.line, "a tuple pattern on something that is not a tuple"),
                }
            }
            PatKind::Ref(inner) => self.pattern(inner, ty),
            PatKind::Or(alts) => {
                // Every alternative binds the same names; the first declares them.
                let before = self.scopes.last().unwrap().clone();
                self.pattern(&alts[0], ty);
                let after_first = self.scopes.last().unwrap().clone();
                for a in &alts[1..] {
                    self.scopes.last_mut().unwrap().clone_from(&before);
                    self.pattern(a, ty);
                    // Names bound again must be the same local: unify types and point them at the first.
                    let names: Vec<String> = after_first.keys().filter(|k| !before.contains_key(*k)).cloned().collect();
                    for n in names {
                        if let (Some(&a_id), Some(&b_id)) = (after_first.get(&n), self.scopes.last().unwrap().get(&n)) {
                            let (ta, tb) = (self.out.locals[a_id].ty.clone(), self.out.locals[b_id].ty.clone());
                            self.unify_at(p.line, &ta, &tb, "an or-pattern");
                            self.alias_local(b_id, a_id);
                        }
                    }
                }
                *self.scopes.last_mut().unwrap() = after_first;
            }
            PatKind::Slice(ps) => {
                let item = self.inf.fresh();
                let v = Ty::Vec(Box::new(item.clone()));
                self.unify_at(p.line, ty, &v, "a slice pattern");
                for sub in ps {
                    if let PatKind::Bind { name, sub: Some(s), .. } = &sub.kind
                        && matches!(s.kind, PatKind::Rest)
                    {
                        let id = self.declare(name, v.clone());
                        self.out.pat_res.insert(sub.id, PatRes::Local(id));
                        self.out.pat_ty.insert(sub.id, v.clone());
                        continue;
                    }
                    if !matches!(sub.kind, PatKind::Rest) {
                        self.pattern(sub, &item);
                    }
                }
            }
            PatKind::Path(path) => match self.prog.resolve(self.module, path, true) {
                Found::Item(r) => self.pattern_item(p, r, ty),
                Found::Std(segs) if segs.last().map(String::as_str) == Some("None") => {
                    let t = Ty::Option(Box::new(self.inf.fresh()));
                    self.unify_at(p.line, ty, &t, "None");
                    self.out.pat_res.insert(p.id, PatRes::None);
                }
                Found::Assoc(Res::Adt(id), rest) if rest.len() == 1 => {
                    self.error(p.line, format!("{}::{} is not a known pattern", self.prog.adts[id].name, rest[0]));
                }
                _ => self.error(p.line, format!("the pattern {} is not understood", path.text())),
            },
            PatKind::TupleStruct(path, ps) => {
                let name = path.last().to_string();
                match (self.prog.resolve(self.module, path, true), name.as_str()) {
                    (Found::Item(r), _) => self.tuple_struct_pat(p, r, ps, ty),
                    (_, "Some") => {
                        let inner = self.inf.fresh();
                        self.unify_at(p.line, ty, &Ty::Option(Box::new(inner.clone())), "Some");
                        self.out.pat_res.insert(p.id, PatRes::Some);
                        if let Some(sub) = ps.first() {
                            self.pattern(sub, &inner);
                        }
                    }
                    (_, "Ok") | (_, "Err") => {
                        let (a, b) = (self.inf.fresh(), self.inf.fresh());
                        self.unify_at(p.line, ty, &Ty::Result(Box::new(a.clone()), Box::new(b.clone())), "Ok or Err");
                        let (which, inner) = if name == "Ok" { (PatRes::Ok, a) } else { (PatRes::Err, b) };
                        self.out.pat_res.insert(p.id, which);
                        if let Some(sub) = ps.first() {
                            self.pattern(sub, &inner);
                        }
                    }
                    _ => self.error(p.line, format!("the pattern {}(..) is not understood", path.text())),
                }
            }
            PatKind::Struct(path, fields, _) => match self.prog.resolve(self.module, path, true) {
                Found::Item(Res::Adt(id)) => self.struct_pat(p, id, None, fields, ty),
                Found::Item(Res::Variant(id, idx)) => self.struct_pat(p, id, Some(idx), fields, ty),
                Found::Assoc(Res::Alias(_), _) | Found::Item(Res::Alias(_)) => self.error(p.line, "a struct pattern through a type alias"),
                _ => match self.prog.resolve(self.module, path, false) {
                    Found::Item(Res::Adt(id)) => self.struct_pat(p, id, None, fields, ty),
                    _ => self.error(p.line, format!("the pattern {} {{..}} is not understood", path.text())),
                },
            },
        }
    }

    fn alias_local(&mut self, from: usize, to: usize) {
        // Later uses of `from` mean `to`: patch the scope entries.
        for s in self.scopes.iter_mut() {
            for v in s.values_mut() {
                if *v == from {
                    *v = to;
                }
            }
        }
        let name = self.out.locals[from].name.clone();
        let _ = name;
        // The pattern node that declared it still names `from`; the emitter treats it as `to`.
        for r in self.out.pat_res.values_mut() {
            if let PatRes::Local(id) = r
                && *id == from
            {
                *id = to;
            }
        }
    }

    /// The type of an ADT with fresh variables for its parameters, as `ty` sees it.
    fn adt_with_fresh(&mut self, id: usize, ty: &Ty, line: u32) -> Vec<Ty> {
        let targs: Vec<Ty> = self.prog.adts[id].generics.iter().map(|_| self.inf.fresh()).collect();
        let t = Ty::Adt(id, targs.clone());
        self.unify_at(line, ty, &t, "a pattern");
        targs
    }

    fn field_types(&mut self, id: usize, variant: Option<usize>, targs: &[Ty]) -> Fields2 {
        let adt = &self.prog.adts[id];
        let fields = match (&adt.body, variant) {
            (AdtBody::Struct(f), None) => f.clone(),
            (AdtBody::Enum(vs), Some(i)) => vs[i].fields.clone(),
            _ => Fields::Unit,
        };
        let env: HashMap<String, Ty> = adt.generics.iter().cloned().zip(targs.iter().cloned()).collect();
        let module = adt.module;
        let lower = |t: &Type, inf: &mut Infer, prog: &Program| lower_type(prog, inf, module, &env, None, None, t);
        match fields {
            Fields::Unit => Fields2::Unit,
            Fields::Tuple(ts) => Fields2::Tuple(
                ts.iter().map(|t| lower(t, &mut self.inf, self.prog).unwrap_or(Ty::Unit)).collect(),
            ),
            Fields::Named(fs) => Fields2::Named(
                fs.iter().map(|(n, t)| (n.clone(), lower(t, &mut self.inf, self.prog).unwrap_or(Ty::Unit))).collect(),
            ),
        }
    }

    fn pattern_item(&mut self, p: &Pat, r: Res, ty: &Ty) {
        match r {
            Res::Variant(id, idx) => {
                self.adt_with_fresh(id, ty, p.line);
                self.out.pat_res.insert(p.id, PatRes::Variant { adt: id, idx });
            }
            Res::Ctor(id) => {
                self.adt_with_fresh(id, ty, p.line);
                self.out.pat_res.insert(p.id, PatRes::Struct { adt: id });
            }
            Res::Const(c) => {
                let t = self.const_ty(c);
                self.unify_at(p.line, ty, &t, "a constant pattern");
                self.out.pat_res.insert(p.id, PatRes::Const(c));
            }
            _ => self.error(p.line, "this pattern names something that is not a value"),
        }
    }

    fn tuple_struct_pat(&mut self, p: &Pat, r: Res, ps: &[Pat], ty: &Ty) {
        let (id, variant) = match r {
            Res::Variant(id, idx) => (id, Some(idx)),
            Res::Ctor(id) => (id, None),
            _ => {
                self.error(p.line, "a tuple-struct pattern on something else");
                return;
            }
        };
        let targs = self.adt_with_fresh(id, ty, p.line);
        self.out.pat_res.insert(p.id, match variant {
            Some(idx) => PatRes::Variant { adt: id, idx },
            None => PatRes::Struct { adt: id },
        });
        if let Fields2::Tuple(ts) = self.field_types(id, variant, &targs) {
            let has_rest = ps.iter().any(|p| matches!(p.kind, PatKind::Rest));
            if has_rest {
                let before = ps.iter().position(|p| matches!(p.kind, PatKind::Rest)).unwrap();
                let after = ps.len() - before - 1;
                for (sp, t) in ps[..before].iter().zip(&ts) {
                    self.pattern(sp, t);
                }
                for (sp, t) in ps[before + 1..].iter().zip(&ts[ts.len() - after..]) {
                    self.pattern(sp, t);
                }
            } else {
                if ps.len() != ts.len() {
                    self.error(p.line, "a pattern with the wrong number of fields");
                    return;
                }
                for (sp, t) in ps.iter().zip(&ts) {
                    self.pattern(sp, t);
                }
            }
        }
    }

    fn struct_pat(&mut self, p: &Pat, id: usize, variant: Option<usize>, fields: &[(String, Pat)], ty: &Ty) {
        let targs = self.adt_with_fresh(id, ty, p.line);
        self.out.pat_res.insert(p.id, match variant {
            Some(idx) => PatRes::Variant { adt: id, idx },
            None => PatRes::Struct { adt: id },
        });
        if let Fields2::Named(fs) = self.field_types(id, variant, &targs) {
            for (name, sp) in fields {
                match fs.iter().find(|(n, _)| n == name) {
                    Some((_, t)) => self.pattern(sp, t),
                    None => self.error(p.line, format!("no field {name}")),
                }
            }
        }
    }

    fn const_ty(&mut self, c: usize) -> Ty {
        let def = &self.prog.consts[c];
        let (module, ty) = (def.module, def.ty.clone());
        lower_type(self.prog, &mut self.inf, module, &HashMap::new(), None, None, &ty).unwrap_or(Ty::Unit)
    }

    // ---- expressions ----

    pub fn expr(&mut self, e: &Expr, expected: Option<&Ty>) -> Ty {
        let t = self.expr_inner(e, expected);
        self.out.expr_ty.insert(e.id, t.clone());
        t
    }

    fn expr_inner(&mut self, e: &Expr, expected: Option<&Ty>) -> Ty {
        let line = e.line;
        match &e.kind {
            ExprKind::Lit(l) => match l {
                Lit::Int(_, suffix) => match IntTy::from_name(suffix) {
                    Some(k) => Ty::Int(k),
                    None if suffix == "f64" => Ty::Float,
                    None => {
                        // A literal wanted as a float is still an integer in Rust: `1` is not `1.0`.
                        self.inf.fresh_int()
                    }
                },
                Lit::Float(_, _) => Ty::Float,
                Lit::Str(_) => Ty::Str,
                Lit::Char(_) => Ty::Char,
                Lit::Byte(_) => Ty::Int(IntTy::U8),
                Lit::Bool(_) => Ty::Bool,
            },
            ExprKind::Path(p) => self.path_expr(e, p, expected),
            ExprKind::Unary(op, a) => {
                let t = self.expr(a, expected);
                match *op {
                    "!" => t,
                    _ => {
                        if let Ty::Adt(..) = self.inf.shallow(&t) {
                            return self.operator(e, "neg", &t, &[], line);
                        }
                        t
                    }
                }
            }
            ExprKind::Binary(op, a, b) => self.binary(e, op, a, b, expected),
            ExprKind::Assign(a, b) => {
                let at = self.expr(a, None);
                let bt = self.expr(b, Some(&at));
                self.unify_at(line, &at, &bt, "an assignment");
                Ty::Unit
            }
            ExprKind::AssignOp(op, a, b) => {
                let at = self.expr(a, None);
                if let Ty::Adt(..) = self.inf.shallow(&at) {
                    let name = op_trait_method(op);
                    let bt = self.expr(b, None);
                    return self.operator_assign(e, name, &at, &bt, line);
                }
                let bt = self.expr(b, Some(&at));
                if matches!(*op, "<<" | ">>") {
                    return Ty::Unit;
                }
                self.unify_at(line, &at, &bt, "a compound assignment");
                Ty::Unit
            }
            ExprKind::Call(f, args) => self.call(e, f, args, expected),
            ExprKind::Method { recv, name, turbofish, args } => self.method(e, recv, name, turbofish, args, expected),
            ExprKind::Field(a, name) => {
                let t = self.expr(a, None);
                self.field(line, &t, name)
            }
            ExprKind::Index(a, i) => {
                let at = self.expr(a, None);
                let it = self.expr(i, None);
                self.index(line, &at, &it)
            }
            ExprKind::Tuple(es) => {
                if es.is_empty() {
                    return Ty::Unit;
                }
                let hints: Vec<Option<Ty>> = match expected.map(|t| self.inf.shallow(t)) {
                    Some(Ty::Tuple(ts)) if ts.len() == es.len() => ts.into_iter().map(Some).collect(),
                    _ => vec![None; es.len()],
                };
                let ts = es.iter().zip(&hints).map(|(e, h)| self.expr(e, h.as_ref())).collect();
                Ty::Tuple(ts)
            }
            ExprKind::Array(es) => {
                let item = match expected.map(|t| self.inf.shallow(t)) {
                    Some(Ty::Vec(t)) => *t,
                    _ => self.inf.fresh(),
                };
                for x in es {
                    let t = self.expr(x, Some(&item));
                    self.unify_at(x.line, &t, &item, "an array");
                }
                Ty::Vec(Box::new(item))
            }
            ExprKind::Repeat(x, n) => {
                let item = match expected.map(|t| self.inf.shallow(t)) {
                    Some(Ty::Vec(t)) => *t,
                    _ => self.inf.fresh(),
                };
                let t = self.expr(x, Some(&item));
                self.unify_at(line, &t, &item, "an array");
                let nt = self.expr(n, Some(&Ty::Int(IntTy::Usize)));
                self.unify_at(line, &nt, &Ty::Int(IntTy::Usize), "a length");
                Ty::Vec(Box::new(item))
            }
            ExprKind::Struct { path, fields, base } => self.struct_literal(e, path, fields, base.as_deref(), expected),
            ExprKind::Range(a, b, _) => {
                let t = self.inf.fresh();
                for x in [a, b].into_iter().flatten() {
                    let xt = self.expr(x, Some(&t));
                    self.unify_at(line, &xt, &t, "a range");
                }
                Ty::Range(Box::new(t))
            }
            ExprKind::Block(b, label) => {
                if let Some(l) = label {
                    // A labelled block can `break 'l value`.
                    let t = self.inf.fresh();
                    self.loops.push(Loop { label: Some(l.clone()), ty: t.clone() });
                    let bt = self.block(b, expected);
                    self.loops.pop();
                    self.unify_at(line, &bt, &t, "a labelled block");
                    return t;
                }
                self.block(b, expected)
            }
            ExprKind::If(c, then, other) => {
                self.scopes.push(HashMap::new());
                let ct = self.expr(c, Some(&Ty::Bool));
                self.unify_at(line, &ct, &Ty::Bool, "an if condition");
                let tt = self.block(then, expected);
                self.scopes.pop();
                match other {
                    Some(o) => {
                        let ot = self.expr(o, expected);
                        // Never unifies with anything without binding, so take the other branch.
                        if matches!(self.inf.shallow(&tt), Ty::Never) {
                            return ot;
                        }
                        self.unify_at(line, &tt, &ot, "the branches of an if");
                        tt
                    }
                    None => {
                        self.unify_at(line, &tt, &Ty::Unit, "an if with no else");
                        Ty::Unit
                    }
                }
            }
            ExprKind::Let(p, v) => {
                let vt = self.expr(v, None);
                self.pattern(p, &vt);
                Ty::Bool
            }
            ExprKind::While(c, b, label) => {
                self.scopes.push(HashMap::new());
                let ct = self.expr(c, Some(&Ty::Bool));
                self.unify_at(line, &ct, &Ty::Bool, "a while condition");
                self.loops.push(Loop { label: label.clone(), ty: Ty::Unit });
                self.block(b, None);
                self.loops.pop();
                self.scopes.pop();
                Ty::Unit
            }
            ExprKind::Loop(b, label) => {
                let t = self.inf.fresh();
                self.loops.push(Loop { label: label.clone(), ty: t.clone() });
                self.block(b, None);
                self.loops.pop();
                // A loop with no `break` never ends.
                if self.inf.kind(match &t {
                    Ty::Var(v) => *v,
                    _ => 0,
                }) == Some(Kind::Any)
                    && matches!(self.inf.shallow(&t), Ty::Var(_))
                    && !loop_breaks(b)
                {
                    return Ty::Never;
                }
                t
            }
            ExprKind::For(p, it, b, label) => {
                let itt = self.expr(it, None);
                let item = self.item_of(it.line, &itt);
                self.scopes.push(HashMap::new());
                self.pattern(p, &item);
                self.loops.push(Loop { label: label.clone(), ty: Ty::Unit });
                self.block(b, None);
                self.loops.pop();
                self.scopes.pop();
                Ty::Unit
            }
            ExprKind::Match(s, arms) => {
                let st = self.expr(s, None);
                let result = expected.cloned().unwrap_or_else(|| self.inf.fresh());
                let mut all_never = true;
                for a in arms {
                    self.scopes.push(HashMap::new());
                    self.pattern(&a.pat, &st);
                    if let Some(g) = &a.guard {
                        let gt = self.expr(g, Some(&Ty::Bool));
                        self.unify_at(g.line, &gt, &Ty::Bool, "a match guard");
                    }
                    let bt = self.expr(&a.body, Some(&result));
                    self.scopes.pop();
                    if !matches!(self.inf.shallow(&bt), Ty::Never) {
                        all_never = false;
                        self.unify_at(a.body.line, &bt, &result, "the arms of a match");
                    }
                }
                if all_never && !arms.is_empty() { Ty::Never } else { result }
            }
            ExprKind::Closure { params, ret, body } => self.closure(e, params, ret.as_ref(), body, expected),
            ExprKind::Ref(a, mutable) => {
                let t = self.expr(a, expected);
                if *mutable {
                    let t = self.inf.shallow(&t);
                    if matches!(t, Ty::Int(_) | Ty::Float | Ty::Bool | Ty::Char | Ty::Str | Ty::Option(_) | Ty::Tuple(_) | Ty::Var(_)) && !self.is_place_of_shared(a) {
                        // Allowed when the borrow is only used for a method call on it; the emitter
                        // refuses the cases that would need a real reference to a number.
                    }
                }
                t
            }
            ExprKind::Deref(a) => self.expr(a, expected),
            ExprKind::Cast(a, t) => {
                let target = match self.lower(t) {
                    Ok(t) => t,
                    Err((l, w)) => {
                        self.error(l, w);
                        Ty::Unit
                    }
                };
                // Literals take the target's kind when it is numeric: `3 as f64` is an integer cast.
                let at = self.expr(a, None);
                let _ = at;
                target
            }
            ExprKind::Try(a) => {
                let t = self.expr(a, None);
                match self.inf.shallow(&t) {
                    Ty::Option(inner) => {
                        let r = self.inf.shallow(&self.ret.clone());
                        match r {
                            Ty::Option(_) | Ty::Var(_) => {
                                let want = Ty::Option(Box::new(self.inf.fresh()));
                                let ret = self.closure_rets.last().cloned().unwrap_or_else(|| self.ret.clone());
                                self.unify_at(line, &ret, &want, "? on an Option");
                            }
                            _ => self.error(line, "? on an Option in a function that does not return an Option"),
                        }
                        *inner
                    }
                    Ty::Result(ok, err) => {
                        let ret = self.closure_rets.last().cloned().unwrap_or_else(|| self.ret.clone());
                        match self.inf.shallow(&ret) {
                            Ty::Result(_, e2) => {
                                // `From` conversions of the error are only understood when it is the same type.
                                self.unify_at(line, &err, &e2, "the error type of ?");
                            }
                            Ty::Var(_) => {
                                let want = Ty::Result(Box::new(self.inf.fresh()), err.clone());
                                self.unify_at(line, &ret, &want, "? on a Result");
                            }
                            _ => self.error(line, "? on a Result in a function that does not return a Result"),
                        }
                        *ok
                    }
                    Ty::Var(_) => {
                        self.error(line, "the type of the value before ? is not known here");
                        Ty::Unit
                    }
                    _ => {
                        self.error(line, "? on something that is not an Option or a Result");
                        Ty::Unit
                    }
                }
            }
            ExprKind::Return(v) => {
                let ret = self.closure_rets.last().cloned().unwrap_or_else(|| self.ret.clone());
                match v {
                    Some(v) => {
                        let t = self.expr(v, Some(&ret));
                        self.unify_at(line, &t, &ret, "a return");
                    }
                    None => {
                        self.unify_at(line, &Ty::Unit, &ret, "a return");
                    }
                }
                Ty::Never
            }
            ExprKind::Break(label, v) => {
                let target = self.loops.iter().rev().find(|l| label.is_none() && l.label.is_none() || label.is_some() && l.label == *label).map(|l| l.ty.clone());
                let Some(target) = target else {
                    self.error(line, "break outside a loop");
                    return Ty::Never;
                };
                if let Some(v) = v {
                    let t = self.expr(v, Some(&target));
                    self.unify_at(line, &t, &target, "a break value");
                } else if matches!(self.inf.shallow(&target), Ty::Var(_)) {
                    self.unify_at(line, &Ty::Unit, &target, "a break");
                }
                Ty::Never
            }
            ExprKind::Continue(_) => Ty::Never,
            ExprKind::Macro(name, args) => self.macro_call(e, name, args, expected),
        }
    }

    fn is_place_of_shared(&self, _e: &Expr) -> bool {
        true
    }

    // ---- paths ----

    fn path_expr(&mut self, e: &Expr, p: &Path, expected: Option<&Ty>) -> Ty {
        let line = e.line;
        if p.segs.len() == 1
            && p.segs[0].args.is_empty()
            && let Some(id) = self.find_local(&p.segs[0].name)
        {
            self.out.res.insert(e.id, Resolved::Local(id));
            return self.out.locals[id].ty.clone();
        }
        // `Self` constructors and associated items.
        let segs: Vec<String> = p.segs.iter().map(|s| s.name.clone()).collect();
        let found = if segs.first().map(String::as_str) == Some("Self") {
            match &self.self_ty {
                Some(Ty::Adt(id, _)) => {
                    let id = *id;
                    if segs.len() == 1 {
                        Found::Item(Res::Ctor(id))
                    } else if let AdtBody::Enum(vs) = &self.prog.adts[id].body
                        && let Some(i) = vs.iter().position(|v| v.name == segs[1])
                    {
                        Found::Item(Res::Variant(id, i))
                    } else {
                        Found::Assoc(Res::Adt(id), segs[1..].to_vec())
                    }
                }
                Some(_) => Found::Std(segs.clone()),
                None => Found::Nothing,
            }
        } else {
            self.prog.resolve(self.module, p, true)
        };
        match found {
            Found::Item(Res::Fn(def)) => self.fn_value(e, def, p, None, None),
            Found::Item(Res::Const(c)) => {
                self.out.res.insert(e.id, Resolved::Const(c));
                self.const_ty(c)
            }
            Found::Item(Res::Variant(id, idx)) => {
                let targs: Vec<Ty> = self.prog.adts[id].generics.iter().map(|_| self.inf.fresh()).collect();
                // Explicit arguments: `Option::<T>::None` is rare; ignore.
                let t = Ty::Adt(id, targs.clone());
                self.out.res.insert(e.id, Resolved::Variant { adt: id, idx, targs: targs.clone() });
                match self.field_types(id, Some(idx), &targs) {
                    Fields2::Tuple(ts) => Ty::Fn(ts, Box::new(t)),
                    _ => t,
                }
            }
            Found::Item(Res::Ctor(id)) => {
                let targs: Vec<Ty> = self.prog.adts[id].generics.iter().map(|_| self.inf.fresh()).collect();
                let t = Ty::Adt(id, targs.clone());
                self.out.res.insert(e.id, Resolved::Ctor { adt: id, targs: targs.clone() });
                match self.field_types(id, None, &targs) {
                    Fields2::Tuple(ts) => Ty::Fn(ts, Box::new(t)),
                    _ => t,
                }
            }
            Found::Assoc(Res::Adt(id), rest) if rest.len() == 1 => {
                let targs = self.prog.adts[id].generics.iter().map(|_| self.inf.fresh()).collect();
                self.assoc_fn(e, Ty::Adt(id, targs), &rest[0], p, expected)
            }
            Found::Assoc(Res::Alias(a), rest) if rest.len() == 1 => {
                let alias = &self.prog.aliases[a];
                let (m, t) = (alias.module, alias.ty.clone());
                match lower_type(self.prog, &mut self.inf, m, &HashMap::new(), None, None, &t) {
                    Ok(t) => self.assoc_fn(e, t, &rest[0], p, expected),
                    Err((l, w)) => {
                        self.error(l, w);
                        Ty::Unit
                    }
                }
            }
            Found::Std(path) | Found::Assoc(_, path) => self.std_path(e, p, &path, expected),
            _ => {
                if segs.len() == 1 && segs[0] == "None" {
                    let t = Ty::Option(Box::new(self.inf.fresh()));
                    self.out.res.insert(e.id, Resolved::Std("None".into()));
                    return t;
                }
                // A primitive's associated item: `i32::MAX`, `f64::EPSILON`, `u8::from`.
                self.std_path(e, p, &segs, expected)
            }
        }
        .tap(|_| {
            let _ = line;
        })
    }

    /// A function used as a value or about to be called.
    fn fn_value(&mut self, e: &Expr, def: usize, p: &Path, self_ty: Option<Ty>, impl_env: Option<HashMap<String, Ty>>) -> Ty {
        let names = generic_names(self.prog, def);
        let own = &self.prog.fns[def].decl.generics.params;
        let nimpl = names.len() - own.len();
        let mut env: HashMap<String, Ty> = impl_env.unwrap_or_default();
        let explicit: Vec<Type> = p.segs.last().map(|s| s.args.clone()).unwrap_or_default();
        let mut targs = Vec::new();
        for (i, n) in names.iter().enumerate() {
            let t = if i >= nimpl && i - nimpl < explicit.len() {
                match self.lower(&explicit[i - nimpl]) {
                    Ok(t) => t,
                    Err((l, w)) => {
                        self.error(l, w);
                        self.inf.fresh()
                    }
                }
            } else {
                env.get(n).cloned().unwrap_or_else(|| self.inf.fresh())
            };
            env.insert(n.clone(), t.clone());
            targs.push(t);
        }
        let (params, ret) = self.signature(def, &env, self_ty.as_ref());
        self.out.res.insert(e.id, Resolved::Fn { def, targs, self_ty });
        Ty::Fn(params, Box::new(ret))
    }

    /// The parameter and return types of a user function with the generic parameters replaced.
    fn signature(&mut self, def: usize, env: &HashMap<String, Ty>, self_ty: Option<&Ty>) -> (Vec<Ty>, Ty) {
        let f = &self.prog.fns[def];
        let module = f.module;
        let impl_id = f.impl_id;
        let decl = f.decl.clone();
        let mut params = Vec::new();
        if decl.receiver.is_some() {
            params.push(self_ty.cloned().unwrap_or(Ty::Unit));
        }
        for (_, t) in &decl.params {
            params.push(lower_type(self.prog, &mut self.inf, module, env, self_ty, impl_id, t).unwrap_or_else(|(l, w)| {
                self.out.errors.push((l, w));
                Ty::Unit
            }));
        }
        let ret = match &decl.ret {
            Some(t) => lower_type(self.prog, &mut self.inf, module, env, self_ty, impl_id, t).unwrap_or_else(|(l, w)| {
                self.out.errors.push((l, w));
                Ty::Unit
            }),
            None => Ty::Unit,
        };
        (params, ret)
    }

    /// `Type::name`: an associated function, constant or variant-like item of a type.
    fn assoc_fn(&mut self, e: &Expr, ty: Ty, name: &str, p: &Path, _expected: Option<&Ty>) -> Ty {
        match self.find_method(&ty, name, e.line) {
            Some(m) => match m {
                MethodHit::Fn { def, env, self_ty } => self.fn_value(e, def, p, Some(self_ty), Some(env)),
                MethodHit::Const(c) => {
                    self.out.res.insert(e.id, Resolved::Const(c));
                    self.const_ty(c)
                }
            },
            None => {
                let shown = show(&self.prog_names(), &self.inf.resolve(&ty));
                self.error(e.line, format!("no associated item {name} on {shown}"));
                Ty::Unit
            }
        }
    }

    // ---- method lookup in user impls ----

    pub fn find_method(&mut self, recv: &Ty, name: &str, line: u32) -> Option<MethodHit> {
        let recv = self.inf.shallow(recv);
        if matches!(recv, Ty::Var(_)) {
            return None;
        }
        let prog = self.prog;
        // Inherent impls first, then trait impls; then the default methods of traits.
        for pass in 0..2 {
            for (id, im) in prog.impls.iter().enumerate() {
                if (pass == 0) != im.trait_path.is_none() {
                    continue;
                }
                let has_fn = im.fns.get(name).copied();
                let has_const = im.consts.get(name).copied();
                let trait_default = if has_fn.is_none() && has_const.is_none() && pass == 1 { self.trait_default(im, name) } else { None };
                if has_fn.is_none() && has_const.is_none() && trait_default.is_none() {
                    continue;
                }
                // Does the impl's target type fit the receiver?
                let env: HashMap<String, Ty> = im.generics.params.iter().map(|(n, _)| (n.clone(), self.inf.fresh())).collect();
                let target = match lower_type(prog, &mut self.inf, im.module, &env, None, Some(id), &im.target) {
                    Ok(t) => t,
                    Err(_) => continue,
                };
                if !same_head(&self.inf.shallow(&target), &recv) {
                    continue;
                }
                let before = self.inf.snapshot();
                if !self.inf.unify(&target, &recv) {
                    self.inf.restore(before);
                    continue;
                }
                let _ = line;
                if let Some(c) = has_const {
                    return Some(MethodHit::Const(c));
                }
                let def = has_fn.or(trait_default).unwrap();
                return Some(MethodHit::Fn { def, env, self_ty: recv });
            }
        }
        None
    }

    fn trait_default(&self, im: &ImplDef, name: &str) -> Option<usize> {
        let tp = im.trait_path.as_ref()?;
        match self.prog.resolve(im.module, tp, false) {
            Found::Item(Res::Trait(t)) => self.prog.traits[t].fns.get(name).copied().filter(|f| self.prog.fns[*f].decl.body.is_some()),
            _ => None,
        }
    }

    // ---- calls ----

    fn call(&mut self, e: &Expr, f: &Expr, args: &[Expr], expected: Option<&Ty>) -> Ty {
        let ft = self.expr(f, None);
        let line = e.line;
        match self.inf.shallow(&ft) {
            Ty::Fn(params, ret) => {
                if params.len() != args.len() {
                    self.error(line, format!("a call with {} arguments where {} are wanted", args.len(), params.len()));
                    return *ret;
                }
                // The result type is known before the arguments are looked at.
                if let Some(x) = expected {
                    let before = self.inf.snapshot();
                    if !self.inf.unify(&ret, x) {
                        self.inf.restore(before);
                    }
                }
                for (a, p) in args.iter().zip(&params) {
                    let at = self.expr(a, Some(p));
                    self.unify_at(a.line, &at, p, "an argument");
                }
                // A call of a path that named a variant or struct constructor.
                *ret
            }
            Ty::Var(_) => {
                // A closure parameter of unknown type being called.
                let params: Vec<Ty> = args.iter().map(|a| self.expr(a, None)).collect();
                let ret = self.inf.fresh();
                self.unify_at(line, &ft, &Ty::Fn(params, Box::new(ret.clone())), "a call");
                ret
            }
            _ => {
                self.error(line, "a call of something that is not a function");
                Ty::Unit
            }
        }
    }

    fn field(&mut self, line: u32, t: &Ty, name: &str) -> Ty {
        match self.inf.shallow(t) {
            Ty::Tuple(ts) => match name.parse::<usize>() {
                Ok(i) if i < ts.len() => ts[i].clone(),
                _ => {
                    self.error(line, format!("a tuple has no field {name}"));
                    Ty::Unit
                }
            },
            Ty::Adt(id, targs) => match self.field_types(id, None, &targs) {
                Fields2::Named(fs) => match fs.iter().find(|(n, _)| n == name) {
                    Some((_, t)) => t.clone(),
                    None => {
                        self.error(line, format!("no field {name}"));
                        Ty::Unit
                    }
                },
                Fields2::Tuple(ts) => match name.parse::<usize>() {
                    Ok(i) if i < ts.len() => ts[i].clone(),
                    _ => {
                        self.error(line, format!("no field {name}"));
                        Ty::Unit
                    }
                },
                Fields2::Unit => {
                    self.error(line, format!("no field {name}"));
                    Ty::Unit
                }
            },
            Ty::Var(_) => {
                self.error(line, format!("the type before .{name} is not known here"));
                Ty::Unit
            }
            _ => {
                self.error(line, format!("no field {name}"));
                Ty::Unit
            }
        }
    }

    fn index(&mut self, line: u32, at: &Ty, it: &Ty) -> Ty {
        match self.inf.shallow(at) {
            Ty::Vec(item) => match self.inf.shallow(it) {
                Ty::Range(_) => Ty::Vec(item),
                _ => {
                    self.unify_at(line, it, &Ty::Int(IntTy::Usize), "an index");
                    *item
                }
            },
            Ty::Str => match self.inf.shallow(it) {
                Ty::Range(_) => Ty::Str,
                _ => {
                    self.error(line, "a string cannot be indexed by a number in Rust");
                    Ty::Unit
                }
            },
            Ty::Map(k, v, _) => {
                self.unify_at(line, it, &k, "a map key");
                *v
            }
            Ty::Var(_) => {
                self.error(line, "the type being indexed is not known here");
                Ty::Unit
            }
            _ => {
                self.error(line, "this type cannot be indexed");
                Ty::Unit
            }
        }
    }

    fn struct_literal(&mut self, e: &Expr, path: &Path, fields: &[(String, Expr)], base: Option<&Expr>, expected: Option<&Ty>) -> Ty {
        let line = e.line;
        let segs: Vec<String> = path.segs.iter().map(|s| s.name.clone()).collect();
        let found = if segs[0] == "Self" {
            match &self.self_ty {
                Some(Ty::Adt(id, _)) => {
                    if segs.len() == 1 {
                        Found::Item(Res::Adt(*id))
                    } else if let AdtBody::Enum(vs) = &self.prog.adts[*id].body
                        && let Some(i) = vs.iter().position(|v| v.name == segs[1])
                    {
                        Found::Item(Res::Variant(*id, i))
                    } else {
                        Found::Nothing
                    }
                }
                _ => Found::Nothing,
            }
        } else {
            match self.prog.resolve(self.module, path, false) {
                Found::Item(r @ Res::Adt(_)) => Found::Item(r),
                Found::Item(Res::Alias(a)) => {
                    let al = &self.prog.aliases[a];
                    let (m, t) = (al.module, al.ty.clone());
                    match lower_type(self.prog, &mut self.inf, m, &HashMap::new(), None, None, &t) {
                        Ok(Ty::Adt(id, _)) => Found::Item(Res::Adt(id)),
                        _ => Found::Nothing,
                    }
                }
                other => match self.prog.resolve(self.module, path, true) {
                    Found::Item(r @ Res::Variant(..)) => Found::Item(r),
                    _ => other,
                },
            }
        };
        let (id, variant) = match found {
            Found::Item(Res::Adt(id)) => (id, None),
            Found::Item(Res::Variant(id, idx)) => (id, Some(idx)),
            _ => {
                self.error(line, format!("{} is not a struct this translator knows", path.text()));
                return Ty::Unit;
            }
        };
        let targs: Vec<Ty> = self.prog.adts[id].generics.iter().map(|_| self.inf.fresh()).collect();
        let t = Ty::Adt(id, targs.clone());
        if let Some(x) = expected {
            let before = self.inf.snapshot();
            if !self.inf.unify(&t, x) {
                self.inf.restore(before);
            }
        }
        self.out.res.insert(e.id, match variant {
            Some(idx) => Resolved::Variant { adt: id, idx, targs: targs.clone() },
            None => Resolved::Ctor { adt: id, targs: targs.clone() },
        });
        if let Fields2::Named(fs) = self.field_types(id, variant, &targs) {
            for (name, v) in fields {
                match fs.iter().find(|(n, _)| n == name) {
                    Some((_, ft)) => {
                        let vt = self.expr(v, Some(ft));
                        self.unify_at(v.line, &vt, ft, "a field");
                    }
                    None => self.error(line, format!("no field {name}")),
                }
            }
        } else if let Fields2::Tuple(ts) = self.field_types(id, variant, &targs) {
            for (name, v) in fields {
                match name.parse::<usize>() {
                    Ok(i) if i < ts.len() => {
                        let vt = self.expr(v, Some(&ts[i]));
                        self.unify_at(v.line, &vt, &ts[i], "a field");
                    }
                    _ => self.error(line, format!("no field {name}")),
                }
            }
        }
        if let Some(b) = base {
            let bt = self.expr(b, Some(&t));
            self.unify_at(line, &bt, &t, "a struct update");
        }
        t
    }

    // ---- operators ----

    fn binary(&mut self, e: &Expr, op: &str, a: &Expr, b: &Expr, expected: Option<&Ty>) -> Ty {
        let line = e.line;
        match op {
            "&&" | "||" => {
                // `a && let Some(x) = ..` keeps `x` for the rest of the condition.
                let at = self.expr(a, Some(&Ty::Bool));
                self.unify_at(line, &at, &Ty::Bool, "&& or ||");
                let bt = self.expr(b, Some(&Ty::Bool));
                self.unify_at(line, &bt, &Ty::Bool, "&& or ||");
                Ty::Bool
            }
            "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                let at = self.expr(a, None);
                let bt = self.expr(b, Some(&at));
                self.unify_at(line, &at, &bt, "a comparison");
                Ty::Bool
            }
            "<<" | ">>" => {
                let at = self.expr(a, expected);
                let _ = self.expr(b, None);
                at
            }
            _ => {
                let at = self.expr(a, expected);
                if let Ty::Adt(..) = self.inf.shallow(&at) {
                    let bt = self.expr(b, None);
                    return self.operator(e, op_trait_method(op), &at, &[bt], line);
                }
                let bt = self.expr(b, Some(&at));
                // `String + &str` and numbers: the same type on both sides.
                if !self.inf.unify(&at, &bt) {
                    let (x, y) = (self.inf.resolve(&at), self.inf.resolve(&bt));
                    // A user type on the right is an impl for the left.
                    if let Ty::Adt(..) = x {
                        return self.operator(e, op_trait_method(op), &x, &[y], line);
                    }
                    self.unify_at(line, &at, &bt, "an operator");
                }
                at
            }
        }
    }

    fn operator(&mut self, e: &Expr, method: &str, recv: &Ty, args: &[Ty], line: u32) -> Ty {
        match self.find_method(recv, method, line) {
            Some(MethodHit::Fn { def, env, self_ty }) => {
                let names = generic_names(self.prog, def);
                let mut env = env;
                let mut targs = Vec::new();
                for n in names {
                    let t = env.entry(n).or_insert_with(|| self.inf.fresh()).clone();
                    targs.push(t);
                }
                let (params, ret) = self.signature(def, &env, Some(&self_ty));
                for (p, a) in params.iter().skip(1).zip(args) {
                    self.unify_at(line, a, p, "an operator argument");
                }
                self.out.res.insert(e.id, Resolved::Op { def, targs, self_ty: Some(self_ty) });
                ret
            }
            _ => {
                let shown = show(&self.prog_names(), &self.inf.resolve(recv));
                self.error(line, format!("{shown} has no implementation of the operator ({method})"));
                Ty::Unit
            }
        }
    }

    fn operator_assign(&mut self, e: &Expr, method: &str, recv: &Ty, arg: &Ty, line: u32) -> Ty {
        // `a += b` on a user type: `AddAssign`, or else `a = a + b`.
        let assign = format!("{method}_assign");
        if self.find_method(recv, &assign, line).is_some() {
            return self.operator(e, &assign, recv, &[arg.clone()], line);
        }
        self.operator(e, method, recv, &[arg.clone()], line)
    }

    // ---- closures ----

    fn closure(&mut self, e: &Expr, params: &[(Pat, Option<Type>)], ret: Option<&Type>, body: &Expr, expected: Option<&Ty>) -> Ty {
        let hint = match expected.map(|t| self.inf.shallow(t)) {
            Some(Ty::Fn(ps, r)) if ps.len() == params.len() => Some((ps, *r)),
            _ => None,
        };
        self.scopes.push(HashMap::new());
        let mut ptys = Vec::new();
        for (i, (p, t)) in params.iter().enumerate() {
            let ty = match t {
                Some(t) => match self.lower(t) {
                    Ok(t) => t,
                    Err((l, w)) => {
                        self.error(l, w);
                        Ty::Unit
                    }
                },
                None => hint.as_ref().map(|(ps, _)| ps[i].clone()).unwrap_or_else(|| self.inf.fresh()),
            };
            self.pattern(p, &ty);
            ptys.push(ty);
        }
        let r = match ret {
            Some(t) => match self.lower(t) {
                Ok(t) => t,
                Err((l, w)) => {
                    self.error(l, w);
                    Ty::Unit
                }
            },
            None => hint.as_ref().map(|(_, r)| r.clone()).unwrap_or_else(|| self.inf.fresh()),
        };
        self.closure_rets.push(r.clone());
        let saved_loops = std::mem::take(&mut self.loops);
        let bt = self.expr(body, Some(&r));
        self.loops = saved_loops;
        self.closure_rets.pop();
        if !matches!(self.inf.shallow(&bt), Ty::Never) {
            self.unify_at(e.line, &bt, &r, "a closure");
        }
        self.scopes.pop();
        Ty::Fn(ptys, Box::new(r))
    }

    // ---- the standard library ----

    pub fn flush(&mut self, last: bool) {
        for (number, error, line) in std::mem::take(&mut self.parses) {
            let name = match self.inf.shallow(&number) {
                Ty::Int(_) => "ParseIntError",
                Ty::Float => "ParseFloatError",
                _ => {
                    self.parses.push((number, error, line));
                    continue;
                }
            };
            if let Some(a) = self.prog.std_adt(name) {
                self.unify_at(line, &error, &Ty::Adt(a, vec![]), "parse()");
            }
        }
        let pending = std::mem::take(&mut self.pending);
        for (target, item, line) in pending {
            if !self.collect_into(&target, &item, line, last) {
                self.pending.push((target, item, line));
            }
        }
    }

    /// Ties a `collect()` target to the item type, when the target is known.
    fn collect_into(&mut self, target: &Ty, item: &Ty, line: u32, last: bool) -> bool {
        match self.inf.shallow(target) {
            Ty::Var(_) => {
                if last {
                    self.error(line, "the type collect() should make is not known; write it with collect::<Vec<_>>() or a let type");
                }
                false
            }
            Ty::Vec(t) => {
                self.unify_at(line, &t, item, "collect into a Vec");
                true
            }
            Ty::Str => true,
            Ty::Set(t, _) => {
                self.unify_at(line, &t, item, "collect into a set");
                true
            }
            Ty::Map(k, v, _) => {
                self.unify_at(line, &Ty::Tuple(vec![*k, *v]), item, "collect into a map");
                true
            }
            Ty::Result(inner, err) => {
                // Iterator<Item = Result<T, E>> into Result<Vec<T>, E>
                if let Ty::Result(ok_item, e_item) = self.inf.shallow(item) {
                    self.unify_at(line, &err, &e_item, "collect into a Result");
                    return self.collect_into(&inner, &ok_item, line, last);
                }
                self.error(line, "collect into a Result needs items that are Results");
                true
            }
            Ty::Option(inner) => {
                if let Ty::Option(o_item) = self.inf.shallow(item) {
                    return self.collect_into(&inner, &o_item, line, last);
                }
                self.error(line, "collect into an Option needs items that are Options");
                true
            }
            _ => {
                self.error(line, "collect() into this type is not supported");
                true
            }
        }
    }

    /// The item type of something a `for` loop or an adapter can run over.
    pub fn item_of(&mut self, line: u32, t: &Ty) -> Ty {
        match self.inf.shallow(t) {
            Ty::Range(i) | Ty::Iter(i) | Ty::Vec(i) | Ty::Set(i, _) => *i,
            Ty::Map(k, v, _) => Ty::Tuple(vec![*k, *v]),
            Ty::Option(i) => *i,
            Ty::Var(_) => {
                self.flush(false);
                self.error(line, "the type being looped over is not known here");
                Ty::Unit
            }
            _ => {
                self.error(line, "this cannot be looped over");
                Ty::Unit
            }
        }
    }
}

pub enum Fields2 {
    Unit,
    Tuple(Vec<Ty>),
    Named(Vec<(String, Ty)>),
}

pub enum MethodHit {
    Fn { def: usize, env: HashMap<String, Ty>, self_ty: Ty },
    Const(usize),
}

trait Tap: Sized {
    fn tap(self, f: impl FnOnce(&Self)) -> Self {
        f(&self);
        self
    }
}
impl<T> Tap for T {}

pub fn op_trait_method(op: &str) -> &'static str {
    match op {
        "+" => "add",
        "-" => "sub",
        "*" => "mul",
        "/" => "div",
        "%" => "rem",
        "&" => "bitand",
        "|" => "bitor",
        "^" => "bitxor",
        "<<" => "shl",
        ">>" => "shr",
        "neg" => "neg",
        _ => "op",
    }
}

fn loop_breaks(b: &Block) -> bool {
    fn in_expr(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Break(..) => true,
            ExprKind::Block(b, _) => loop_breaks(b),
            ExprKind::If(c, t, o) => in_expr(c) || loop_breaks(t) || o.as_ref().is_some_and(|o| in_expr(o)),
            ExprKind::Match(s, arms) => in_expr(s) || arms.iter().any(|a| in_expr(&a.body)),
            ExprKind::While(_, b, _) | ExprKind::For(_, _, b, _) | ExprKind::Loop(b, _) => loop_breaks(b),
            ExprKind::Return(Some(v)) => in_expr(v),
            _ => false,
        }
    }
    b.stmts.iter().any(|s| match s {
        Stmt::Expr(e) => in_expr(e),
        Stmt::Let { init: Some(e), .. } => in_expr(e),
        _ => false,
    }) || b.tail.as_ref().is_some_and(|t| in_expr(t))
}

/// Whether two types have the same outermost shape.
pub fn same_head(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Adt(i, _), Ty::Adt(j, _)) => i == j,
        (Ty::Int(x), Ty::Int(y)) => x == y,
        (Ty::Vec(_), Ty::Vec(_))
        | (Ty::Option(_), Ty::Option(_))
        | (Ty::Result(..), Ty::Result(..))
        | (Ty::Map(..), Ty::Map(..))
        | (Ty::Set(..), Ty::Set(..))
        | (Ty::Tuple(_), Ty::Tuple(_))
        | (Ty::Float, Ty::Float)
        | (Ty::Bool, Ty::Bool)
        | (Ty::Char, Ty::Char)
        | (Ty::Str, Ty::Str)
        | (Ty::Ordering, Ty::Ordering)
        | (Ty::Unit, Ty::Unit) => true,
        (Ty::Var(_), _) | (_, Ty::Var(_)) => true,
        _ => false,
    }
}

pub fn show(adts: &[String], t: &Ty) -> String {
    match t {
        Ty::Var(_) => "_".into(),
        Ty::Int(k) => k.name().into(),
        Ty::Float => "f64".into(),
        Ty::Bool => "bool".into(),
        Ty::Char => "char".into(),
        Ty::Str => "String".into(),
        Ty::File => "File".into(),
        Ty::Unit => "()".into(),
        Ty::Never => "!".into(),
        Ty::Ordering => "Ordering".into(),
        Ty::Tuple(ts) => format!("({})", ts.iter().map(|t| show(adts, t)).collect::<Vec<_>>().join(", ")),
        Ty::Vec(t) => format!("Vec<{}>", show(adts, t)),
        Ty::Option(t) => format!("Option<{}>", show(adts, t)),
        Ty::Result(a, b) => format!("Result<{}, {}>", show(adts, a), show(adts, b)),
        Ty::Map(k, v, s) => format!("{}<{}, {}>", if *s { "BTreeMap" } else { "HashMap" }, show(adts, k), show(adts, v)),
        Ty::Set(t, s) => format!("{}<{}>", if *s { "BTreeSet" } else { "HashSet" }, show(adts, t)),
        Ty::Adt(id, args) => {
            let n = adts.get(*id).cloned().unwrap_or_else(|| "?".into());
            if args.is_empty() { n } else { format!("{n}<{}>", args.iter().map(|t| show(adts, t)).collect::<Vec<_>>().join(", ")) }
        }
        Ty::Fn(a, r) => format!("fn({}) -> {}", a.iter().map(|t| show(adts, t)).collect::<Vec<_>>().join(", "), show(adts, r)),
        Ty::Range(t) => format!("Range<{}>", show(adts, t)),
        Ty::Iter(t) => format!("Iterator<{}>", show(adts, t)),
        Ty::Entry(_, _) => "Entry".into(),
        Ty::Param(n) => n.clone(),
    }
}

/// Turns written types into `Ty`: `Vec<T>` and `String` are the standard ones, other names are
/// looked up from `module`, and generic parameters come from `env`.
pub fn lower_type(
    prog: &Program,
    inf: &mut Infer,
    module: usize,
    env: &HashMap<String, Ty>,
    self_ty: Option<&Ty>,
    impl_id: Option<usize>,
    t: &Type,
) -> Result<Ty, Err> {
    let go = |t: &Type, inf: &mut Infer| lower_type(prog, inf, module, env, self_ty, impl_id, t);
    Ok(match t {
        Type::Ref(inner, _) => go(inner, inf)?,
        Type::Tuple(ts) if ts.is_empty() => Ty::Unit,
        Type::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| go(t, inf)).collect::<Result<_, _>>()?),
        Type::Array(inner, _) | Type::Slice(inner) => Ty::Vec(Box::new(go(inner, inf)?)),
        Type::Fn(args, r) | Type::ImplFn(args, r) => {
            Ty::Fn(args.iter().map(|t| go(t, inf)).collect::<Result<_, _>>()?, Box::new(go(r, inf)?))
        }
        Type::Never => Ty::Never,
        Type::Infer => inf.fresh(),
        Type::Path(p) => {
            let line = p.line;
            let last = p.segs.last().unwrap();
            let name = last.name.as_str();
            let args: Vec<&Type> = last.args.iter().collect();
            if p.segs.len() == 1 {
                if let Some(t) = env.get(name) {
                    return Ok(t.clone());
                }
                if name == "Self" {
                    return self_ty.cloned().ok_or((line, "Self outside an impl".to_string()));
                }
            }
            // `Self::Item`, `T::Output`: an associated type of the impl.
            if p.segs.len() == 2 && p.segs[0].name == "Self" {
                if let Some(i) = impl_id
                    && let Some(t) = prog.impls[i].assoc_types.get(name)
                {
                    return lower_type(prog, inf, prog.impls[i].module, env, self_ty, impl_id, t);
                }
                return Err((line, format!("the associated type Self::{name}")));
            }
            if let Some(k) = IntTy::from_name(name) {
                return Ok(Ty::Int(k));
            }
            match prog.resolve(module, p, false) {
                Found::Item(Res::Adt(id)) => {
                    let n = prog.adts[id].generics.len();
                    let mut targs = Vec::new();
                    for i in 0..n {
                        targs.push(match args.get(i) {
                            Some(a) => go(a, inf)?,
                            None => inf.fresh(),
                        });
                    }
                    return Ok(Ty::Adt(id, targs));
                }
                Found::Item(Res::Alias(a)) => {
                    let al = &prog.aliases[a];
                    let mut env2 = HashMap::new();
                    for (i, (n, _)) in al.generics.params.iter().enumerate() {
                        let t = match args.get(i) {
                            Some(a) => go(a, inf)?,
                            None => inf.fresh(),
                        };
                        env2.insert(n.clone(), t);
                    }
                    return lower_type(prog, inf, al.module, &env2, None, None, &al.ty);
                }
                Found::Item(Res::Trait(_)) => return Err((line, format!("the trait {name} used as a type"))),
                _ => {}
            }
            match name {
                "f64" => Ty::Float,
                "bool" => Ty::Bool,
                "char" => Ty::Char,
                // `Display::fmt` writes into the text it is handed.
                "str" | "String" | "Formatter" => Ty::Str,
                "File" | "BufReader" => Ty::File,
                "Box" => match args.first() {
                    Some(a) => go(a, inf)?,
                    None => return Err((line, "Box without a type".into())),
                },
                "Vec" | "VecDeque" => match args.first() {
                    Some(a) => Ty::Vec(Box::new(go(a, inf)?)),
                    None => Ty::Vec(Box::new(inf.fresh())),
                },
                "Option" => match args.first() {
                    Some(a) => {
                        let inner = go(a, inf)?;
                        if matches!(inf.shallow(&inner), Ty::Option(_)) {
                            return Err((line, "Option<Option<T>>".into()));
                        }
                        Ty::Option(Box::new(inner))
                    }
                    None => Ty::Option(Box::new(inf.fresh())),
                },
                "Result" => {
                    let a = match args.first() {
                        Some(a) => go(a, inf)?,
                        None => inf.fresh(),
                    };
                    let b = match args.get(1) {
                        Some(b) => go(b, inf)?,
                        None => Ty::Str,
                    };
                    Ty::Result(Box::new(a), Box::new(b))
                }
                "HashMap" | "BTreeMap" | "Map" => {
                    let k = match args.first() {
                        Some(a) => go(a, inf)?,
                        None => inf.fresh(),
                    };
                    let v = match args.get(1) {
                        Some(a) => go(a, inf)?,
                        None => inf.fresh(),
                    };
                    Ty::Map(Box::new(k), Box::new(v), name == "BTreeMap")
                }
                "HashSet" | "BTreeSet" | "Set" => {
                    let k = match args.first() {
                        Some(a) => go(a, inf)?,
                        None => inf.fresh(),
                    };
                    Ty::Set(Box::new(k), name == "BTreeSet")
                }
                "Range" | "RangeInclusive" => match args.first() {
                    Some(a) => Ty::Range(Box::new(go(a, inf)?)),
                    None => Ty::Range(Box::new(inf.fresh())),
                },
                "Ordering" => Ty::Ordering,
                "ParseIntError" | "ParseFloatError" => match prog.std_adt(name) {
                    Some(a) => Ty::Adt(a, vec![]),
                    None => return Err((line, format!("the type {name}"))),
                },
                "Iter" => Ty::Iter(Box::new(match args.first() {
                    Some(a) => go(a, inf)?,
                    None => inf.fresh(),
                })),
                "Entry" => {
                    let k = match args.first() {
                        Some(a) => go(a, inf)?,
                        None => inf.fresh(),
                    };
                    let v = match args.get(1) {
                        Some(a) => go(a, inf)?,
                        None => inf.fresh(),
                    };
                    Ty::Entry(Box::new(k), Box::new(v))
                }
                "Pat" => inf.fresh(),
                other => return Err((line, format!("the type {other}"))),
            }
        }
    })
}
