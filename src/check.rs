//! Types, effects, and which code is safe to run in parallel.

use crate::Error;
use crate::ast::*;
use std::collections::{HashMap, HashSet};

pub struct RecInfo {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

pub struct Sig {
    pub params: Vec<Ty>,
    pub ret: Ty,
}

pub struct Checked {
    pub records: Vec<RecInfo>,
    pub sigs: HashMap<String, Sig>,
    /// Functions that allocate or write shared memory (directly or through calls),
    /// so `each` cannot run them on several threads.
    pub unshareable: HashSet<String>,
    /// Top-level `x := $ ...` names, in order.
    pub consts: Vec<String>,
}

#[derive(Clone)]
struct Var {
    name: String,
    ty: Ty,
    constant: bool,
}

struct Checker<'a> {
    records: &'a [RecInfo],
    sigs: &'a HashMap<String, Sig>,
    externs: &'a [Extern],
    scopes: Vec<Vec<Var>>,
    globals: Vec<Var>,
    ret: Ty,
    /// May call `!` functions.
    effects: bool,
    prelude: bool,
    loops: u32,
    /// Scope index where the innermost `each` body starts; assignments cannot reach outside it.
    each_floor: usize,
    comptime: bool,
}

type R<T> = Result<T, Error>;

fn err<T>(e: &Expr, msg: impl Into<String>) -> R<T> {
    Err(Error::new(e.line, e.col, msg.into()))
}

fn err_at<T>(line: u32, msg: impl Into<String>) -> R<T> {
    Err(Error::new(line, 1, msg.into()))
}

pub fn type_name(t: &Ty, records: &[RecInfo]) -> String {
    match t {
        Ty::Int => "int".into(),
        Ty::Float => "float".into(),
        Ty::Bool => "bool".into(),
        Ty::Str => "str".into(),
        Ty::List(t) => format!("[{}]", type_name(t, records)),
        Ty::Rec(i) => records[*i].name.clone(),
        Ty::Unit => "nothing".into(),
        Ty::Never => "never".into(),
        Ty::Unknown => "?".into(),
    }
}

fn resolve(t: &TyExpr, names: &HashMap<String, usize>) -> R<Ty> {
    Ok(match t {
        TyExpr::List(t) => Ty::List(Box::new(resolve(t, names)?)),
        TyExpr::Name(n, line) => match n.as_str() {
            "int" => Ty::Int,
            "float" => Ty::Float,
            "bool" => Ty::Bool,
            "str" => Ty::Str,
            _ => match names.get(n) {
                Some(i) => Ty::Rec(*i),
                None => return err_at(*line, format!("unknown type '{n}'")),
            },
        },
    })
}

fn is_const_expr(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Comptime(_))
}

pub fn check(prog: &mut Program) -> R<Checked> {
    let mut names = HashMap::new();
    for (i, r) in prog.records.iter().enumerate() {
        if names.insert(r.name.clone(), i).is_some() {
            return err_at(r.line, format!("type '{}' is defined twice", r.name));
        }
    }
    let mut records = Vec::new();
    for r in &prog.records {
        let mut fields = Vec::new();
        for (f, t) in &r.fields {
            if fields.iter().any(|(n, _)| n == f) {
                return err_at(r.line, format!("field '{f}' appears twice in '{}'", r.name));
            }
            fields.push((f.clone(), resolve(t, &names)?));
        }
        records.push(RecInfo { name: r.name.clone(), fields });
    }

    let mut sigs = HashMap::new();
    for f in &prog.funcs {
        let params = f.params.iter().map(|(_, t)| resolve(t, &names)).collect::<R<Vec<_>>>()?;
        let ret = match &f.ret {
            Some(t) => resolve(t, &names)?,
            None => Ty::Unit,
        };
        if !f.prelude && f.name.starts_with("__") {
            return err_at(f.line, "names starting with '__' belong to the runtime");
        }
        if sigs.insert(f.name.clone(), Sig { params, ret }).is_some() {
            return err_at(f.line, format!("function '{}' is defined twice", f.name));
        }
    }

    let mut ck = Checker {
        records: &records,
        sigs: &sigs,
        externs: &prog.externs,
        scopes: Vec::new(),
        globals: Vec::new(),
        ret: Ty::Unit,
        effects: true,
        prelude: false,
        loops: 0,
        each_floor: 0,
        comptime: false,
    };

    // Top-level `$` constants are visible inside every function.
    let mut consts = Vec::new();
    ck.scopes.push(Vec::new());
    for s in &mut prog.main {
        if let Stmt::Let { name, value, .. } = s
            && is_const_expr(value)
        {
            let (name, mut value) = (name.clone(), value.clone());
            let ty = ck.expr(&mut value, None)?;
            ck.scopes[0].push(Var { name: name.clone(), ty: ty.clone(), constant: true });
            ck.globals.push(Var { name: name.clone(), ty, constant: true });
            consts.push(name);
        }
    }
    ck.scopes.clear();

    for f in &mut prog.funcs {
        let sig = &sigs[&f.name];
        ck.ret = sig.ret.clone();
        ck.prelude = f.prelude;
        ck.effects = f.prelude || f.name.ends_with('!');
        ck.scopes = vec![Vec::new()];
        for ((name, _), ty) in f.params.iter().zip(&sig.params) {
            ck.scopes[0].push(Var { name: name.clone(), ty: ty.clone(), constant: false });
        }
        let want = (sig.ret != Ty::Unit).then(|| sig.ret.clone());
        let got = ck.block(&mut f.body, want.as_ref());
        let got = match got {
            Err(e) if f.prelude => return Err(e.within("runtime")),
            got => got?,
        };
        if let Some(want) = want
            && got != want
            && !diverges(&f.body)
        {
            return err_at(
                f.line,
                format!(
                    "function '{}' should give {} but its last line gives {}",
                    f.name,
                    type_name(&want, &records),
                    type_name(&got, &records)
                ),
            );
        }
    }

    ck.ret = Ty::Unit;
    ck.prelude = false;
    ck.effects = true;
    ck.globals.clear();
    ck.scopes = vec![Vec::new()];
    for s in &mut prog.main {
        if let Stmt::Return(_, line) = s {
            return err_at(*line, "'return' only works inside a function; use exit! to stop");
        }
        ck.stmt(s)?;
    }

    let unshareable = unshareable(prog);
    Ok(Checked { records, sigs, unshareable, consts })
}

/// Every path through `body` leaves the function.
pub fn diverges(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return(..)) => true,
        Some(Stmt::Expr(e)) => expr_diverges(e),
        Some(Stmt::While { cond, body }) => matches!(cond.kind, ExprKind::Bool(true)) && !has_break(body),
        _ => false,
    }
}

fn expr_diverges(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call(n, _) => n == "exit!",
        ExprKind::If(_, a, Some(b)) => diverges(a) && diverges(b),
        ExprKind::Match(_, arms, other) => diverges(other) && arms.iter().all(|a| diverges(&a.1)),
        ExprKind::Rewind(b) => diverges(b),
        _ => false,
    }
}

fn has_break(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Break(_) => true,
        Stmt::Expr(e) => match &e.kind {
            ExprKind::If(_, a, b) => has_break(a) || b.as_deref().is_some_and(has_break),
            ExprKind::Match(_, arms, other) => has_break(other) || arms.iter().any(|a| has_break(&a.1)),
            ExprKind::Rewind(b) => has_break(b),
            _ => false,
        },
        _ => false,
    })
}

impl Checker<'_> {
    fn name_of(&self, t: &Ty) -> String {
        type_name(t, self.records)
    }

    fn lookup(&self, name: &str) -> Option<(usize, &Var)> {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if let Some(v) = scope.iter().rev().find(|v| v.name == name) {
                return Some((i, v));
            }
        }
        self.globals.iter().rev().find(|v| v.name == name).map(|v| (0, v))
    }

    /// Checks a block and returns the type of its value.
    fn block(&mut self, body: &mut [Stmt], want: Option<&Ty>) -> R<Ty> {
        self.scopes.push(Vec::new());
        let n = body.len();
        let mut result = Ty::Unit;
        for (i, s) in body.iter_mut().enumerate() {
            if i + 1 == n
                && let Stmt::Expr(e) = s
            {
                result = self.expr(e, want)?;
            } else {
                self.stmt(s)?;
            }
        }
        self.scopes.pop();
        if diverges(body) {
            result = Ty::Never;
        }
        Ok(result)
    }

    fn expect(&mut self, e: &mut Expr, want: &Ty) -> R<()> {
        let got = self.expr(e, Some(want))?;
        // The runtime sees every value as the word it is.
        let raw = self.prelude && *want == Ty::Int && got.is_heap();
        if got != *want && got != Ty::Never && !raw {
            return err(e, format!("expected {}, found {}", self.name_of(want), self.name_of(&got)));
        }
        Ok(())
    }

    fn value(&mut self, e: &mut Expr, want: Option<&Ty>) -> R<Ty> {
        let t = self.expr(e, want)?;
        if t == Ty::Unit {
            return err(e, "this gives no value");
        }
        Ok(t)
    }

    fn stmt(&mut self, s: &mut Stmt) -> R<()> {
        match s {
            Stmt::Let { name, ann, value, line } => {
                let want = match ann {
                    Some(t) => Some(resolve(t, &self.record_names())?),
                    None => None,
                };
                let ty = self.value(value, want.as_ref())?;
                if let Some(w) = &want
                    && ty != *w
                    && ty != Ty::Never
                {
                    return err(value, format!("'{name}' is {}, found {}", self.name_of(w), self.name_of(&ty)));
                }
                if self.scopes.last().unwrap().iter().any(|v| v.name == *name) {
                    return err_at(*line, format!("'{name}' already exists here; use '=' to change it"));
                }
                let constant = is_const_expr(value);
                let ty = want.unwrap_or(ty);
                self.scopes.last_mut().unwrap().push(Var { name: name.clone(), ty, constant });
            }
            Stmt::Assign { target, op, value, line } => {
                let ty = if let ExprKind::Var(name) = &target.kind {
                    let Some((depth, var)) = self.lookup(name) else {
                        return err(target, format!("'{name}' does not exist; use ':=' to create it"));
                    };
                    if var.constant {
                        return err(target, format!("'{name}' is a $ constant and cannot change"));
                    }
                    if depth < self.each_floor {
                        return err(target, "an 'each' body cannot change variables from outside it");
                    }
                    let ty = var.ty.clone();
                    target.ty = ty.clone();
                    ty
                } else {
                    if self.each_floor > 0 {
                        return err_at(*line, "an 'each' body cannot change lists or records");
                    }
                    let ty = self.expr(target, None)?;
                    if let ExprKind::Index(base, _) = &target.kind
                        && base.ty == Ty::Str
                    {
                        return err(target, "text cannot be changed in place");
                    }
                    ty
                };
                self.expect(value, &ty)?;
                if let Some(op) = op {
                    let ok = match op {
                        BinOp::Add => matches!(ty, Ty::Int | Ty::Float | Ty::Str),
                        BinOp::Sub | BinOp::Mul | BinOp::Div => matches!(ty, Ty::Int | Ty::Float),
                        _ => ty == Ty::Int,
                    };
                    if !ok {
                        return err(target, format!("this operator does not work on {}", self.name_of(&ty)));
                    }
                }
            }
            Stmt::Expr(e) => {
                self.expr(e, None)?;
            }
            Stmt::While { cond, body } => {
                self.expect(cond, &Ty::Bool)?;
                self.loops += 1;
                self.block(body, None)?;
                self.loops -= 1;
            }
            Stmt::For { var, iter, body, .. } => {
                let ty = self.iter(iter)?;
                self.scopes.push(vec![Var { name: var.clone(), ty, constant: false }]);
                self.loops += 1;
                self.block(body, None)?;
                self.loops -= 1;
                self.scopes.pop();
            }
            Stmt::Break(line) | Stmt::Continue(line) => {
                if self.loops == 0 {
                    return err_at(*line, "'break' and 'continue' only work inside a loop");
                }
            }
            Stmt::Return(value, line) => {
                if self.each_floor > 0 {
                    return err_at(*line, "an 'each' body cannot return");
                }
                match value {
                    Some(v) if self.ret == Ty::Unit => {
                        return err(v, "this function gives nothing back; add '-> type' to it");
                    }
                    Some(v) => {
                        let want = self.ret.clone();
                        self.expect(v, &want)?;
                    }
                    None if self.ret != Ty::Unit => return err_at(*line, "'return' needs a value here"),
                    None => {}
                }
            }
        }
        Ok(())
    }

    fn record_names(&self) -> HashMap<String, usize> {
        self.records.iter().enumerate().map(|(i, r)| (r.name.clone(), i)).collect()
    }

    /// Returns the element type.
    fn iter(&mut self, iter: &mut Iter) -> R<Ty> {
        match iter {
            Iter::Range(a, b) => {
                self.expect(a, &Ty::Int)?;
                self.expect(b, &Ty::Int)?;
                Ok(Ty::Int)
            }
            Iter::List(e) => match self.expr(e, None)? {
                Ty::List(t) => Ok(*t),
                t => err(e, format!("can only loop over a list or a range, not {}", self.name_of(&t))),
            },
        }
    }

    fn expr(&mut self, e: &mut Expr, want: Option<&Ty>) -> R<Ty> {
        let ty = self.expr_kind(e, want)?;
        e.ty = ty.clone();
        Ok(ty)
    }

    fn expr_kind(&mut self, e: &mut Expr, want: Option<&Ty>) -> R<Ty> {
        let (line, col) = (e.line, e.col);
        let fail = |msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        Ok(match &mut e.kind {
            ExprKind::Int(_) => Ty::Int,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Str(parts) => {
                for p in parts {
                    if let StrPart::Expr(x) = p {
                        self.value(x, None)?;
                    }
                }
                Ty::Str
            }
            ExprKind::Var(name) => match self.lookup(name) {
                Some((_, v)) => {
                    if self.comptime && !v.constant {
                        return fail(format!("'$' runs while compiling, so it cannot see '{name}'"));
                    }
                    v.ty.clone()
                }
                None => return fail(format!("'{name}' does not exist")),
            },
            ExprKind::Unary(op, x) => match op {
                UnOp::Not => {
                    self.expect(x, &Ty::Bool)?;
                    Ty::Bool
                }
                UnOp::BitNot => {
                    self.expect(x, &Ty::Int)?;
                    Ty::Int
                }
                UnOp::Neg => match self.expr(x, want)? {
                    t @ (Ty::Int | Ty::Float) => t,
                    t => return fail(format!("cannot negate {}", self.name_of(&t))),
                },
            },
            ExprKind::Binary(op, a, b) => {
                let op = *op;
                if matches!(op, BinOp::And | BinOp::Or) {
                    self.expect(a, &Ty::Bool)?;
                    self.expect(b, &Ty::Bool)?;
                    return Ok(Ty::Bool);
                }
                let ta = self.value(a, None)?;
                let tb = self.value(b, Some(&ta))?;
                if ta != tb && ta != Ty::Never && tb != Ty::Never {
                    return fail(format!(
                        "both sides must have the same type, found {} and {} (use float(), int() or str())",
                        self.name_of(&ta),
                        self.name_of(&tb)
                    ));
                }
                let ok = match op {
                    BinOp::Eq | BinOp::Ne => matches!(ta, Ty::Int | Ty::Float | Ty::Bool | Ty::Str),
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => matches!(ta, Ty::Int | Ty::Float | Ty::Str),
                    BinOp::Add => matches!(ta, Ty::Int | Ty::Float | Ty::Str | Ty::List(_)),
                    BinOp::Sub | BinOp::Mul | BinOp::Div => matches!(ta, Ty::Int | Ty::Float),
                    _ => ta == Ty::Int,
                };
                if !ok {
                    return fail(format!("this operator does not work on {}", self.name_of(&ta)));
                }
                match op {
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => Ty::Bool,
                    _ => ta,
                }
            }
            ExprKind::Index(base, i) => {
                let bt = self.expr(base, None)?;
                self.expect(i, &Ty::Int)?;
                match bt {
                    Ty::List(t) => *t,
                    Ty::Str => Ty::Int,
                    t => return fail(format!("cannot index {}", self.name_of(&t))),
                }
            }
            ExprKind::Field(base, field) => match self.expr(base, None)? {
                Ty::Rec(i) => match self.records[i].fields.iter().find(|f| f.0 == *field) {
                    Some(f) => f.1.clone(),
                    None => return fail(format!("'{}' has no field '{field}'", self.records[i].name)),
                },
                t => return fail(format!("{} has no field '{field}'", self.name_of(&t))),
            },
            ExprKind::List(items) => {
                let mut elem = match want {
                    Some(Ty::List(t)) => Some((**t).clone()),
                    _ => None,
                };
                for item in items {
                    match &elem {
                        Some(t) => self.expect(item, t)?,
                        None => elem = Some(self.value(item, None)?),
                    }
                }
                match elem {
                    Some(t) => Ty::List(Box::new(t)),
                    None => return fail("what goes in this empty list? write it as 'xs: [int] := []'".into()),
                }
            }
            ExprKind::Record(name, fields) => {
                let Some(i) = self.records.iter().position(|r| r.name == *name) else {
                    return fail(format!("unknown type '{name}'"));
                };
                let decl = &self.records[i].fields;
                for (f, v) in fields.iter_mut() {
                    let Some((_, t)) = decl.iter().find(|d| d.0 == *f) else {
                        return fail(format!("'{name}' has no field '{f}'"));
                    };
                    let t = t.clone();
                    self.expect(v, &t)?;
                }
                for (f, _) in decl {
                    if fields.iter().filter(|x| x.0 == *f).count() != 1 {
                        return fail(format!("field '{f}' of '{name}' must be given exactly once"));
                    }
                }
                Ty::Rec(i)
            }
            ExprKind::Rewind(body) => self.block(body, want)?,
            ExprKind::If(cond, then, other) => {
                self.expect(cond, &Ty::Bool)?;
                let a = self.block(then, want)?;
                match other {
                    Some(other) => {
                        let hint = (a != Ty::Never).then(|| a.clone());
                        let b = self.block(other, hint.as_ref().or(want))?;
                        match (a, b) {
                            (Ty::Never, b) => b,
                            (a, Ty::Never) => a,
                            (a, b) if a == b => a,
                            _ => Ty::Unit,
                        }
                    }
                    None => Ty::Unit,
                }
            }
            ExprKind::Match(value, arms, other) => {
                self.expect(value, &Ty::Int)?;
                // Like 'if': it has a value when 'else' is there and every arm agrees.
                let exhaustive = !other.is_empty();
                let mut result = Ty::Never;
                let mut same = true;
                for body in arms.iter_mut().map(|a| &mut a.1).chain([other]) {
                    let hint = (result != Ty::Never).then(|| result.clone());
                    let t = self.block(body, hint.as_ref().or(want))?;
                    if result == Ty::Never {
                        result = t;
                    } else if t != Ty::Never && t != result {
                        same = false;
                    }
                }
                if exhaustive && same { result } else { Ty::Unit }
            }
            ExprKind::Each { var, source, filter, body, .. } => {
                let elem = self.iter(source)?;
                self.scopes.push(vec![Var { name: var.clone(), ty: elem, constant: self.comptime }]);
                let saved = (self.effects, self.each_floor, self.loops);
                self.effects = false;
                self.each_floor = self.scopes.len() - 1;
                self.loops = 0;
                if let Some(f) = filter {
                    self.expect(f, &Ty::Bool)?;
                }
                let hint = match want {
                    Some(Ty::List(t)) => Some((**t).clone()),
                    _ => None,
                };
                let out = self.value(body, hint.as_ref())?;
                (self.effects, self.each_floor, self.loops) = saved;
                self.scopes.pop();
                Ty::List(Box::new(out))
            }
            ExprKind::Comptime(inner) => {
                let saved = (self.comptime, self.effects);
                self.comptime = true;
                self.effects = false;
                let t = self.value(inner, want)?;
                (self.comptime, self.effects) = saved;
                t
            }
            ExprKind::Call(name, args) => {
                let name = name.clone();
                return self.call(&name, args, want, line, col);
            }
        })
    }

    fn call(&mut self, name: &str, args: &mut [Expr], want: Option<&Ty>, line: u32, col: u32) -> R<Ty> {
        let fail = |msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        let user = self.sigs.get(name);
        let external = self.externs.iter().find(|x| x.name == name);
        if name.ends_with('!') && !self.effects && !(self.comptime && name == "read!") {
            return fail(if self.comptime {
                format!("'$' runs while compiling and cannot call '{name}'")
            } else if self.each_floor > 0 {
                format!("an 'each' body runs in parallel and cannot call '{name}'")
            } else {
                format!("'{name}' touches the outside world, so the function calling it needs '!' in its name")
            });
        }
        if let Some(sig) = user {
            if sig.params.len() != args.len() {
                return fail(format!("'{name}' takes {} values, given {}", sig.params.len(), args.len()));
            }
            for (a, t) in args.iter_mut().zip(&sig.params) {
                self.expect(a, t)?;
            }
            return Ok(sig.ret.clone());
        }
        if let Some(x) = external {
            if x.params != args.len() {
                return fail(format!("'{name}' takes {} values", x.params));
            }
            for (i, a) in args.iter_mut().enumerate() {
                let float = i < 32 && x.float_params >> i & 1 != 0;
                self.expect(a, if float { &Ty::Float } else { &Ty::Int })?;
            }
            return Ok(match x.returns {
                false => Ty::Unit,
                true if x.float_ret => Ty::Float,
                true => Ty::Int,
            });
        }

        let want_list = match want {
            Some(t @ Ty::List(_)) => Some(t.clone()),
            _ => None,
        };
        let mut types = Vec::with_capacity(args.len());
        for (i, a) in args.iter_mut().enumerate() {
            // `push(xs, [])` needs the list type as a hint for its second value.
            let hint = match (name, i, types.first()) {
                ("push" | "contains", 1, Some(Ty::List(t))) => Some((**t).clone()),
                ("join" | "sort" | "copy" | "sum" | "len", 0, _) => want_list.clone(),
                _ => None,
            };
            types.push(self.value(a, hint.as_ref())?);
        }
        use Ty::*;
        let list = |t: Ty| List(Box::new(t));
        let ty = match (name, &types[..]) {
            ("print!" | "show!", _) => Unit,
            ("read!", [Str]) => Str,
            ("read!", [Str, Int]) => list(Int),
            ("write!", [Str, Str]) => Unit,
            ("input!", []) => Str,
            ("eof!", []) => Bool,
            ("args!", []) => list(Str),
            ("exit!", [Int]) => Never,
            ("clock!", []) => Int,
            ("sleep!", [Int]) => Unit,
            ("random!", [Int]) => Int,
            ("syscall!", [Int, rest @ ..]) if rest.len() <= 6 && rest.iter().all(|t| *t == Int) => Int,
            ("len", [Str | List(_)]) => Int,
            ("push", [List(a), b]) if **a == *b => Unit,
            ("pop", [List(a)]) => (**a).clone(),
            ("sum", [List(a)]) if matches!(**a, Int | Float) => (**a).clone(),
            ("min" | "max", [List(a)]) if matches!(**a, Int | Float) => (**a).clone(),
            ("min" | "max", [a @ (Int | Float), b]) if a == b => a.clone(),
            ("abs", [a @ (Int | Float)]) => a.clone(),
            ("sqrt" | "floor", [Float]) => Float,
            ("str", [_]) => Str,
            ("int", [Int | Float | Str | Bool]) => Int,
            ("float", [Int | Float | Str]) => Float,
            ("sort", [List(a)]) if matches!(**a, Int | Float | Str) => Unit,
            ("split", [Str, Str]) => list(Str),
            ("lines" | "words", [Str]) => list(Str),
            ("join", [List(a), Str]) if **a == Str => Str,
            ("trim" | "upper" | "lower", [Str]) => Str,
            ("find", [Str, Str]) => Int,
            ("contains", [Str, Str]) => Bool,
            ("contains", [List(a), b]) if **a == *b && matches!(**a, Int | Bool | Str | Float) => Bool,
            ("slice", [t @ (Str | List(_)), Int, Int]) => t.clone(),
            ("repeat", [Str, Int]) => Str,
            ("chr", [Int]) => Str,
            ("ord", [Str]) => Int,
            ("range", [Int, Int]) => list(Int),
            ("copy", [t @ List(_)]) => t.clone(),
            ("assert", [Bool]) | ("assert", [Bool, Str]) => Unit,
            // The back side: raw memory and unsigned arithmetic.
            ("peek8" | "peek16" | "peek32" | "peek64" | "bytes", [Int]) => Int,
            ("poke8" | "poke16" | "poke32" | "poke64", [Int, Int]) => Unit,
            ("addr", [Str | List(_) | Rec(_)]) => Int,
            // Runtime internals, only reachable from the prelude.
            ("__global" | "__alloc_raw" | "__argc" | "__argv", _) if self.prelude => Int,
            ("__funcptr", [Str]) if self.prelude => Int,
            ("__top_level", []) if self.prelude => Int,
            ("__cast_str", [Int]) if self.prelude => Str,
            ("__cast_ints", [Int]) if self.prelude => List(Box::new(Int)),
            ("__cast_floats", [Int]) if self.prelude => List(Box::new(Float)),
            ("__cast_bools", [Int]) if self.prelude => List(Box::new(Bool)),
            ("__cast_strs", [Int]) if self.prelude => List(Box::new(Str)),
            ("__callptr3" | "__clone" | "__protect", _) if self.prelude => Int,
            ("__escape", [Int]) if self.prelude => Unit,
            ("ushr" | "udiv" | "urem" | "umulh" | "mulh", [Int, Int]) => Int,
            ("ult" | "ule", [Int, Int]) => Bool,
            ("bits", [Float]) => Int,
            ("frombits", [Int]) => Float,
            _ => {
                let given: Vec<String> = types.iter().map(|t| self.name_of(t)).collect();
                if self.lookup(name).is_some() {
                    return fail(format!("'{name}' is a variable, not a function"));
                }
                let known = ["print!", "show!", "read!", "write!", "input!", "eof!", "args!", "exit!", "clock!", "sleep!", "random!", "len", "push", "pop", "sum", "min", "max", "abs", "sqrt", "floor", "str", "int", "float", "sort", "split", "lines", "words", "join", "trim", "upper", "lower", "find", "contains", "slice", "repeat", "chr", "ord", "range", "copy", "assert"];
                if known.contains(&name) {
                    return fail(format!("'{name}' does not work with ({})", given.join(", ")));
                }
                let bang = format!("{name}!");
                if known.contains(&bang.as_str()) || self.sigs.contains_key(&bang) {
                    return fail(format!("'{name}' touches the outside world; write it as '{bang}'"));
                }
                return fail(format!("unknown function '{name}'"));
            }
        };
        if matches!(name, "push" | "pop" | "sort") && self.each_floor > 0 && !self.prelude {
            return fail("an 'each' body cannot change lists".into());
        }
        Ok(ty)
    }
}

pub fn walk_expr(e: &Expr, f: &mut impl FnMut(&Expr), g: &mut impl FnMut(&Stmt)) {
    f(e);
    let body = |b: &[Stmt], f: &mut _, g: &mut _| walk(b, f, g);
    match &e.kind {
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Expr(x) = p {
                    walk_expr(x, f, g);
                }
            }
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Comptime(a) => walk_expr(a, f, g),
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            walk_expr(a, f, g);
            walk_expr(b, f, g);
        }
        ExprKind::Call(_, args) | ExprKind::List(args) => {
            for a in args {
                walk_expr(a, f, g);
            }
        }
        ExprKind::Record(_, fields) => {
            for (_, a) in fields {
                walk_expr(a, f, g);
            }
        }
        ExprKind::Rewind(b) => body(b, f, g),
        ExprKind::If(c, a, b) => {
            walk_expr(c, f, g);
            body(a, f, g);
            if let Some(b) = b {
                body(b, f, g);
            }
        }
        ExprKind::Match(v, arms, other) => {
            walk_expr(v, f, g);
            for (_, b) in arms {
                body(b, f, g);
            }
            body(other, f, g);
        }
        ExprKind::Each { source, filter, body: out, .. } => {
            match source {
                Iter::Range(a, b) => {
                    walk_expr(a, f, g);
                    walk_expr(b, f, g);
                }
                Iter::List(a) => walk_expr(a, f, g),
            }
            if let Some(x) = filter {
                walk_expr(x, f, g);
            }
            walk_expr(out, f, g);
        }
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Var(_) => {}
    }
}

fn walk(body: &[Stmt], f: &mut impl FnMut(&Expr), g: &mut impl FnMut(&Stmt)) {
    for s in body {
        g(s);
        match s {
            Stmt::Let { value, .. } => walk_expr(value, f, g),
            Stmt::Assign { target, value, .. } => {
                walk_expr(target, f, g);
                walk_expr(value, f, g);
            }
            Stmt::Expr(e) => walk_expr(e, f, g),
            Stmt::While { cond, body } => {
                walk_expr(cond, f, g);
                walk(body, f, g);
            }
            Stmt::For { iter, body, .. } => {
                match iter {
                    Iter::Range(a, b) => {
                        walk_expr(a, f, g);
                        walk_expr(b, f, g);
                    }
                    Iter::List(a) => walk_expr(a, f, g),
                }
                walk(body, f, g);
            }
            Stmt::Return(Some(e), _) => walk_expr(e, f, g),
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }
}

/// Builtins that only read: everything else that makes or changes data is listed by exclusion.
const SHAREABLE: &[&str] = &[
    "len", "sum", "min", "max", "abs", "sqrt", "floor", "int", "float", "find", "contains", "ord",
    "assert", "ushr", "udiv", "urem", "umulh", "mulh", "ult", "ule", "bits", "frombits", "addr",
    "peek8", "peek16", "peek32", "peek64",
];

/// Does this one expression (not counting calls to user functions) allocate or write?
pub fn expr_unshareable(e: &Expr, user: &HashSet<String>, bad: &HashSet<String>) -> bool {
    let mut found = false;
    let mut writes = false;
    walk_expr(
        e,
        &mut |x| match &x.kind {
            ExprKind::Str(parts) if parts.iter().any(|p| matches!(p, StrPart::Expr(_))) => found = true,
            ExprKind::List(_) | ExprKind::Record(..) | ExprKind::Rewind(_) | ExprKind::Each { .. } => found = true,
            ExprKind::Binary(BinOp::Add, ..) if x.ty.is_heap() => found = true,
            ExprKind::Call(n, _) if user.contains(n) => found |= bad.contains(n),
            ExprKind::Call(n, _) if !SHAREABLE.contains(&n.as_str()) => found = true,
            _ => {}
        },
        &mut |s| writes |= writes_memory(s),
    );
    found || writes
}

fn writes_memory(s: &Stmt) -> bool {
    matches!(s, Stmt::Assign { target, .. } if !matches!(target.kind, ExprKind::Var(_)))
}

fn unshareable(prog: &Program) -> HashSet<String> {
    let user: HashSet<String> = prog.funcs.iter().map(|f| f.name.clone()).collect();
    let mut bad = HashSet::new();
    loop {
        let before = bad.len();
        for f in &prog.funcs {
            if bad.contains(&f.name) {
                continue;
            }
            let mut found = false;
            let mut exprs = Vec::new();
            walk(&f.body, &mut |e| exprs.push(e.clone()), &mut |s| found |= writes_memory(s));
            if found || f.name.ends_with('!') || exprs.iter().any(|e| expr_unshareable(e, &user, &bad)) {
                bad.insert(f.name.clone());
            }
        }
        if bad.len() == before {
            return bad;
        }
    }
}
