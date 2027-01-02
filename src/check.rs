//! Types, effects, and which code is safe to run in parallel.

use crate::Error;
use crate::ast::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub struct RecInfo {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
    /// An enum's variants and what each holds, in the order of their numbers. Empty for a record.
    /// `T?` is the enum `none`, `some(T)`; a tuple is a record named like `(int, str)`.
    pub variants: Vec<(String, Vec<Ty>)>,
    /// For a copy of a generic type: its name and what its parameters stand for.
    base: String,
    args: Vec<Ty>,
}

impl RecInfo {
    pub fn is_optional(&self) -> bool {
        !self.variants.is_empty() && self.name.ends_with('?')
    }

    pub fn is_tuple(&self) -> bool {
        self.variants.is_empty() && self.name.starts_with('(')
    }
}

#[derive(Clone)]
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
    /// Top-level `x := $ ...` names and their types, in order. Each is built once.
    pub consts: Vec<(String, Ty)>,
}

#[derive(Clone)]
struct Var {
    name: String,
    ty: Ty,
    constant: bool,
    /// A top-level `$` constant: every function reads the same value, so nothing may change it.
    shared: bool,
    /// Where it was made (line, column); `(0, 0)` when nobody wrote it.
    at: (u32, u32),
}

/// The variables of one block. `last` finds the newest one of a name without walking the block, which matters when a
/// generated program has tens of thousands of variables at its top level.
#[derive(Default)]
struct Scope {
    vars: Vec<Var>,
    last: HashMap<String, usize>,
}

impl Scope {
    fn one(var: Var) -> Scope {
        [var].into_iter().collect()
    }

    fn push(&mut self, var: Var) {
        self.last.insert(var.name.clone(), self.vars.len());
        self.vars.push(var);
    }

    fn get(&self, name: &str) -> Option<&Var> {
        self.last.get(name).map(|&i| &self.vars[i])
    }

    fn iter(&self) -> std::slice::Iter<'_, Var> {
        self.vars.iter()
    }
}

impl FromIterator<Var> for Scope {
    fn from_iter<I: IntoIterator<Item = Var>>(vars: I) -> Scope {
        let mut scope = Scope::default();
        for var in vars {
            scope.push(var);
        }
        scope
    }
}

/// The first name given twice. `_` is a name nobody reads, so it may repeat.
fn twice<'a>(names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut seen = HashSet::new();
    names.filter(|n| *n != "_").find(|n| !seen.insert(*n))
}

struct Checker<'a> {
    types: Types,
    sigs: HashMap<String, Sig>,
    /// Generic functions, never checked themselves: only the copies made for real types are.
    templates: &'a HashMap<String, Func>,
    /// Copies still to be checked, with what their type parameters stand for.
    pending: Vec<(Func, HashMap<String, Ty>)>,
    /// The type parameters of the function being checked.
    bindings: HashMap<String, Ty>,
    externs: &'a [Extern],
    scopes: Vec<Scope>,
    globals: Vec<Var>,
    ret: Ty,
    /// May call `!` functions.
    effects: bool,
    prelude: bool,
    /// Inside runtime code, which never means a function of the program's.
    runtime: bool,
    loops: u32,
    /// The closures being checked, innermost last: the scope index their own variables start
    /// at, and the outer variables they use.
    lambdas: Vec<(usize, Vec<(String, Ty)>)>,
    /// The imported module being checked, which sees only its own names; empty for the main file.
    module: String,
    /// Scope index where the innermost `each` body starts; assignments cannot reach outside it.
    each_floor: usize,
    comptime: bool,
    /// The first scope declared inside the current `$`: what it can read besides constants.
    comptime_floor: usize,
    /// Mistakes passed over so that the rest of the program is still checked.
    errors: Vec<Error>,
    /// Names whose declaration was a mistake: using them is not another one.
    poisoned: HashSet<String>,
    /// While the functions are checked: the names the top level makes, which a function cannot see.
    top_names: HashSet<String>,
    /// Files whose `with` block has ended.
    dead_files: HashSet<String>,
    /// The next call is the opener of a `with`.
    in_opener: bool,
}

type R<T> = Result<T, Error>;

const NO_STORE: &str = "a file cannot be stored: pass it to a function or use it where it was opened";

/// How many single-letter changes turn `a` into `b`.
fn values(n: usize) -> String {
    format!("{n} value{}", if n == 1 { "" } else { "s" })
}

/// How many single-letter changes turn `a` into `b`. Two neighbours that swapped places are one.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let mut d = (last[j - 1] + usize::from(a[i - 1] != b[j - 1])).min(row[j - 1] + 1).min(last[j] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(before[j - 2] + 1);
            }
            row.push(d);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

/// How BackTape writes a value that other languages name differently.
fn elsewhere(name: &str) -> Option<&'static str> {
    Some(match name {
        "null" | "NULL" | "nil" | "None" | "undefined" => "a missing value is written 'none'",
        "True" | "TRUE" => "write 'true'",
        "False" | "FALSE" => "write 'false'",
        _ => return None,
    })
}

/// `xs.length` and its relatives.
fn asks_length(name: &str) -> bool {
    matches!(name, "length" | "len" | "size" | "count")
}

/// The name nearest to `word`, when it is near enough to be a slip of the fingers.
pub fn closest<'a>(word: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (word.chars().count() / 3).clamp(1, 2);
    names.into_iter().filter(|n| *n != word && !n.starts_with("__")).map(|n| (distance(word, n), n)).filter(|(d, _)| *d <= limit).min_by_key(|(d, n)| (*d, n.len(), *n)).map(|(_, n)| n)
}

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
        Ty::Map(k, v) => format!("{{{}: {}}}", type_name(k, records), type_name(v, records)),
        Ty::Rec(i) => records[*i].name.clone(),
        Ty::Fn(params, ret) => {
            let params: Vec<String> = params.iter().map(|t| type_name(t, records)).collect();
            let ret = if **ret == Ty::Unit { String::new() } else { format!(" -> {}", type_name(ret, records)) };
            format!("fn({}){ret}", params.join(", "))
        }
        Ty::Unit => "nothing".into(),
        Ty::File => "file".into(),
        Ty::Never => "never".into(),
        Ty::Unknown => "?".into(),
    }
}

/// Every record type there is: the declared ones, and the copies of generic ones made so far.
#[derive(Default)]
struct Types {
    records: Vec<RecInfo>,
    names: HashMap<String, usize>,
    templates: HashMap<String, Record>,
}

/// A program that makes this many copies of its generic types is making them without end.
const MAX_COPIES: usize = 1000;

impl Types {
    fn resolve(&mut self, t: &TyExpr, bound: &HashMap<String, Ty>) -> R<Ty> {
        Ok(match t {
            TyExpr::List(t) => Ty::List(Box::new(self.resolve(t, bound)?)),
            TyExpr::Map(k, v) => {
                let key = self.resolve(k, bound)?;
                if !matches!(key, Ty::Int | Ty::Str) {
                    return err_at(line_of(k), "a map key is int or str");
                }
                Ty::Map(Box::new(key), Box::new(self.resolve(v, bound)?))
            }
            TyExpr::Name(n, _) if bound.contains_key(n) => bound[n].clone(),
            TyExpr::Name(n, line) => match n.as_str() {
                "int" => Ty::Int,
                "float" => Ty::Float,
                "bool" => Ty::Bool,
                "str" => Ty::Str,
                "File" => Ty::File,
                _ => match self.names.get(n) {
                    Some(i) => Ty::Rec(*i),
                    None if self.templates.contains_key(n) => {
                        return err_at(*line, format!("'{n}' needs its types: {n}<...>"));
                    }
                    None => {
                        let names = self.names.keys().map(String::as_str).chain(self.templates.keys().map(String::as_str)).chain(["int", "str", "float", "bool"]);
                        let e = Error::new(*line, 1, format!("unknown type '{n}'"));
                        return Err(match closest(n, names) {
                            Some(t) => e.help(format!("did you mean '{t}'?")),
                            None => e,
                        });
                    }
                },
            },
            TyExpr::Fn(params, ret, _) => {
                let params = params.iter().map(|p| self.resolve(p, bound)).collect::<R<Vec<_>>>()?;
                let ret = match ret {
                    Some(r) => self.resolve(r, bound)?,
                    None => Ty::Unit,
                };
                Ty::Fn(params, Box::new(ret))
            }
            TyExpr::Opt(t) => {
                let inner = self.resolve(t, bound)?;
                Ty::Rec(self.optional(inner, line_of(t))?)
            }
            TyExpr::Tuple(parts) => {
                let parts = parts.iter().map(|p| self.resolve(p, bound)).collect::<R<Vec<_>>>()?;
                Ty::Rec(self.tuple(parts, line_of(t))?)
            }
            TyExpr::Apply(n, args, line) => {
                if !self.templates.contains_key(n) {
                    let plain = self.names.contains_key(n) || matches!(n.as_str(), "int" | "float" | "bool" | "str");
                    return err_at(*line, if plain { format!("'{n}' takes no types") } else { format!("unknown type '{n}'") });
                }
                let args = args.iter().map(|a| self.resolve(a, bound)).collect::<R<Vec<_>>>()?;
                Ty::Rec(self.instance(n, args, *line)?)
            }
        })
    }

    /// The record for a generic type with these types, made the first time it is asked for.
    fn instance(&mut self, base: &str, args: Vec<Ty>, line: u32) -> R<usize> {
        let template = self.templates[base].clone();
        if template.generics.len() != args.len() {
            let s = if template.generics.len() == 1 { "" } else { "s" };
            return err_at(line, format!("'{base}' takes {} type{s}, given {}", template.generics.len(), args.len()));
        }
        let shown: Vec<String> = args.iter().map(|a| type_name(a, &self.records)).collect();
        let name = format!("{base}<{}>", shown.join(", "));
        if let Some(i) = self.names.get(&name) {
            return Ok(*i);
        }
        if args.iter().any(|a| nesting(a, &self.records) > 16) || self.records.len() > MAX_COPIES {
            return err_at(line, format!("'{base}' keeps making new types: each one asks for a deeper one"));
        }
        // It has its number before its fields do: a type may hold a list of itself.
        let i = self.records.len();
        let bound = template.generics.iter().cloned().zip(args.iter().cloned()).collect();
        self.names.insert(name.clone(), i);
        self.records.push(RecInfo { name, fields: Vec::new(), variants: Vec::new(), base: base.to_string(), args });
        self.records[i].fields = self.fields(&template, &bound)?;
        self.records[i].variants = self.variants(&template, &bound)?;
        Ok(i)
    }

    fn variants(&mut self, r: &Record, bound: &HashMap<String, Ty>) -> R<Vec<(String, Vec<Ty>)>> {
        let mut variants = Vec::new();
        for (v, holds) in &r.variants {
            variants.push((v.clone(), holds.iter().map(|t| self.resolve(t, bound)).collect::<R<Vec<_>>>()?));
        }
        Ok(variants)
    }

    /// A type the language makes itself, known by how it is written.
    fn made(&mut self, name: String, base: &str, args: Vec<Ty>, line: u32) -> R<usize> {
        if let Some(i) = self.names.get(&name) {
            return Ok(*i);
        }
        if args.iter().any(|a| nesting(a, &self.records) > 16) || self.records.len() > MAX_COPIES {
            return err_at(line, "this keeps making new types: each one asks for a deeper one");
        }
        let i = self.records.len();
        self.names.insert(name.clone(), i);
        self.records.push(RecInfo { name, fields: Vec::new(), variants: Vec::new(), base: base.to_string(), args });
        Ok(i)
    }

    /// `T?`
    fn optional(&mut self, inner: Ty, line: u32) -> R<usize> {
        let shown = type_name(&inner, &self.records);
        let name = if matches!(inner, Ty::Fn(..)) { format!("({shown})?") } else { format!("{shown}?") };
        let i = self.made(name, "?", vec![inner.clone()], line)?;
        self.records[i].variants = vec![("none".into(), Vec::new()), ("some".into(), vec![inner])];
        Ok(i)
    }

    /// `(A, B)`
    fn tuple(&mut self, parts: Vec<Ty>, line: u32) -> R<usize> {
        let shown: Vec<String> = parts.iter().map(|a| type_name(a, &self.records)).collect();
        let i = self.made(format!("({})", shown.join(", ")), "()", parts.clone(), line)?;
        self.records[i].fields = parts.into_iter().enumerate().map(|(i, t)| (i.to_string(), t)).collect();
        Ok(i)
    }

    /// The `T` of a type `T?`.
    fn inner(&self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Rec(i) if self.records[*i].is_optional() => Some(self.records[*i].args[0].clone()),
            _ => None,
        }
    }

    fn fields(&mut self, r: &Record, bound: &HashMap<String, Ty>) -> R<Vec<(String, Ty)>> {
        let mut fields = Vec::new();
        for (f, t) in &r.fields {
            fields.push((f.clone(), self.resolve(t, bound)?));
        }
        Ok(fields)
    }

    /// Matches a written type against a value's type, binding type parameters.
    fn unify(&mut self, want: &TyExpr, got: &Ty, generics: &[String], bound: &mut HashMap<String, Ty>) -> R<bool> {
        Ok(match (want, got) {
            (TyExpr::Name(n, _), _) if generics.contains(n) => *bound.entry(n.clone()).or_insert_with(|| got.clone()) == *got,
            (TyExpr::Name(..), _) => self.resolve(want, bound)? == *got,
            (TyExpr::List(w), Ty::List(g)) => self.unify(w, g, generics, bound)?,
            (TyExpr::Map(k, v), Ty::Map(gk, gv)) => {
                self.unify(k, gk, generics, bound)? && self.unify(v, gv, generics, bound)?
            }
            (TyExpr::Apply(n, args, _), Ty::Rec(i)) => {
                let rec = &self.records[*i];
                if rec.base != *n || rec.args.len() != args.len() {
                    return Ok(false);
                }
                for (w, g) in args.iter().zip(rec.args.clone()) {
                    if !self.unify(w, &g, generics, bound)? {
                        return Ok(false);
                    }
                }
                true
            }
            // A plain value fits where one that may be missing is wanted.
            (TyExpr::Opt(w), _) => {
                let got = self.inner(got).unwrap_or_else(|| got.clone());
                self.unify(w, &got, generics, bound)?
            }
            (TyExpr::Tuple(parts), Ty::Rec(i)) => {
                let rec = &self.records[*i];
                if !rec.is_tuple() || rec.args.len() != parts.len() {
                    return Ok(false);
                }
                for (w, g) in parts.iter().zip(rec.args.clone()) {
                    if !self.unify(w, &g, generics, bound)? {
                        return Ok(false);
                    }
                }
                true
            }
            (TyExpr::Fn(params, ret, _), Ty::Fn(got_params, got_ret)) => {
                if params.len() != got_params.len() {
                    return Ok(false);
                }
                for (w, g) in params.iter().zip(got_params) {
                    if !self.unify(w, g, generics, bound)? {
                        return Ok(false);
                    }
                }
                match ret {
                    Some(w) => **got_ret != Ty::Unit && self.unify(w, got_ret, generics, bound)?,
                    None => **got_ret == Ty::Unit,
                }
            }
            _ => false,
        })
    }
}

fn line_of(t: &TyExpr) -> u32 {
    match t {
        TyExpr::Name(_, line) | TyExpr::Apply(_, _, line) | TyExpr::Fn(_, _, line) => *line,
        TyExpr::List(t) | TyExpr::Map(t, _) | TyExpr::Opt(t) => line_of(t),
        TyExpr::Tuple(parts) => line_of(&parts[0]),
    }
}

/// The type as written, for messages.
fn written(t: &TyExpr) -> String {
    match t {
        TyExpr::List(t) => format!("[{}]", written(t)),
        TyExpr::Map(k, v) => format!("{{{}: {}}}", written(k), written(v)),
        TyExpr::Name(n, _) => n.clone(),
        TyExpr::Opt(t) => format!("{}?", written(t)),
        TyExpr::Tuple(parts) => format!("({})", parts.iter().map(written).collect::<Vec<_>>().join(", ")),
        TyExpr::Apply(n, args, _) => format!("{n}<{}>", args.iter().map(written).collect::<Vec<_>>().join(", ")),
        TyExpr::Fn(params, ret, _) => {
            let ret = ret.as_ref().map_or_else(String::new, |r| format!(" -> {}", written(r)));
            format!("fn({}){ret}", params.iter().map(written).collect::<Vec<_>>().join(", "))
        }
    }
}

fn mentions(t: &TyExpr, name: &str) -> bool {
    match t {
        TyExpr::List(t) | TyExpr::Opt(t) => mentions(t, name),
        TyExpr::Tuple(parts) => parts.iter().any(|p| mentions(p, name)),
        TyExpr::Map(k, v) => mentions(k, name) || mentions(v, name),
        TyExpr::Name(n, _) => n == name,
        TyExpr::Apply(_, args, _) => args.iter().any(|a| mentions(a, name)),
        TyExpr::Fn(params, ret, _) => params.iter().any(|p| mentions(p, name)) || ret.as_ref().is_some_and(|r| mentions(r, name)),
    }
}

/// How many lists, maps and generic types deep a type goes.
fn nesting(t: &Ty, records: &[RecInfo]) -> u32 {
    match t {
        Ty::List(t) => 1 + nesting(t, records),
        Ty::Map(_, v) => 1 + nesting(v, records),
        Ty::Fn(params, ret) => 1 + params.iter().chain([&**ret]).map(|t| nesting(t, records)).max().unwrap_or(0),
        Ty::Rec(i) if !records[*i].args.is_empty() => {
            1 + records[*i].args.iter().map(|a| nesting(a, records)).max().unwrap_or(0)
        }
        _ => 0,
    }
}

fn is_const_expr(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Comptime(_))
}

pub fn check(prog: &mut Program) -> R<Checked> {
    // Every name first, so that types can mention each other in any order.
    let mut types = Types::default();
    for r in &prog.records {
        if types.names.contains_key(&r.name) || types.templates.contains_key(&r.name) {
            return err_at(r.line, format!("type '{}' is defined twice", r.name));
        }
        for (i, (f, _)) in r.fields.iter().enumerate() {
            if r.fields[..i].iter().any(|(n, _)| n == f) {
                return err_at(r.line, format!("field '{f}' appears twice in '{}'", r.name));
            }
        }
        for (i, (v, _)) in r.variants.iter().enumerate() {
            if r.variants[..i].iter().any(|(n, _)| n == v) {
                return err_at(r.line, format!("variant '{v}' appears twice in '{}'", r.name));
            }
        }
        if r.generics.is_empty() {
            types.names.insert(r.name.clone(), types.records.len());
            types.records.push(RecInfo {
                name: r.name.clone(),
                fields: Vec::new(),
                variants: Vec::new(),
                base: String::new(),
                args: Vec::new(),
            });
        } else {
            types.templates.insert(r.name.clone(), r.clone());
        }
    }
    for r in prog.records.iter().filter(|r| !r.generics.is_empty()) {
        for (i, t) in r.generics.iter().enumerate() {
            if r.generics[..i].contains(t) || types.names.contains_key(t) || types.templates.contains_key(t) {
                return err_at(r.line, format!("'{t}' is already a type here"));
            }
            if !r.fields.iter().any(|f| mentions(&f.1, t)) && !r.variants.iter().any(|v| v.1.iter().any(|x| mentions(x, t))) {
                return err_at(r.line, format!("cannot tell what '{t}' is: no field uses it"));
            }
        }
    }
    for r in prog.records.iter().filter(|r| r.generics.is_empty()) {
        let fields = types.fields(r, &HashMap::new())?;
        let variants = types.variants(r, &HashMap::new())?;
        let i = types.names[&r.name];
        types.records[i].fields = fields;
        types.records[i].variants = variants;
    }

    let ordered = order_consts(std::mem::take(&mut prog.module_consts), &prog.funcs);
    prog.main.splice(0..0, ordered);

    let (generic, plain): (Vec<Func>, Vec<Func>) =
        std::mem::take(&mut prog.funcs).into_iter().partition(|f| !f.generics.is_empty());
    prog.funcs = plain;
    let mut templates = HashMap::new();
    for f in generic {
        if f.exported {
            return err_at(f.line, "a generic function cannot be exported: Python needs one set of types");
        }
        for (i, t) in f.generics.iter().enumerate() {
            if f.generics[..i].contains(t) || types.names.contains_key(t) || types.templates.contains_key(t) {
                return err_at(f.line, format!("'{t}' is already a type here"));
            }
            if !f.params.iter().any(|p| mentions(&p.1, t)) {
                return err_at(f.line, format!("cannot tell what '{t}' is: no parameter uses it"));
            }
        }
        let (line, name) = (f.line, f.name.clone());
        if templates.insert(name.clone(), f).is_some() {
            return err_at(line, format!("function '{name}' is defined twice"));
        }
    }

    let mut sigs = HashMap::new();
    for f in &prog.funcs {
        if let Some(name) = twice(f.params.iter().map(|p| p.0.as_str())) {
            return err_at(f.line, format!("'{name}' is a parameter of '{}' twice", f.name.trim_end_matches('!')));
        }
        let none = HashMap::new();
        let params = f.params.iter().map(|(_, t)| types.resolve(t, &none)).collect::<R<Vec<_>>>()?;
        let ret = match &f.ret {
            Some(t) => types.resolve(t, &none)?,
            None => Ty::Unit,
        };
        if ret == Ty::File && !f.prelude {
            return err_at(f.line, "a function cannot give back a file: a file lives only inside its 'with' block");
        }
        if !f.prelude && f.name.starts_with("__") {
            return err_at(f.line, "names starting with '__' belong to the runtime");
        }
        if templates.contains_key(&f.name) || sigs.insert(f.name.clone(), Sig { params, ret }).is_some() {
            return err_at(f.line, format!("function '{}' is defined twice", f.name));
        }
    }

    let mut ck = Checker::new(types, sigs, &templates, &prog.externs);

    // Top-level `$` constants are visible inside every function.
    let mut consts = Vec::new();
    ck.scopes.push(Scope::default());
    for s in &mut prog.main {
        if let Stmt::Let { name, ann, value, .. } = s
            && is_const_expr(value)
        {
            let (name, mut value) = (name.clone(), value.clone());
            ck.module = module_of(&name).to_string();
            let want = match ann {
                Some(t) => Some(ck.types.resolve(t, &ck.bindings)?),
                None => None,
            };
            let ty = ck.expr(&mut value, want.as_ref())?;
            let var = Var { name: name.clone(), ty: ty.clone(), constant: true, shared: true, at: (0, 0) };
            ck.scopes[0].push(var.clone());
            ck.globals.push(var);
            consts.push((name, ty));
        }
    }
    ck.scopes.clear();

    ck.top_names = prog.main.iter().filter_map(|s| if let Stmt::Let { name, .. } = s { Some(name.clone()) } else { None }).collect();
    for f in prog.funcs.iter_mut().filter(|f| f.unread.is_none()) {
        if let Err(e) = ck.func(f) {
            ck.note(e);
        }
    }

    ck.top_names.clear();
    ck.ret = Ty::Unit;
    ck.prelude = false;
    ck.runtime = false;
    ck.effects = true;
    ck.globals.clear();
    ck.scopes = vec![Scope::default()];
    for s in &mut prog.main {
        if let Stmt::Return(_, line) = s {
            return err_at(*line, "'return' only works inside a function; use exit! to stop");
        }
        ck.module = match s {
            Stmt::Let { name, .. } => module_of(name).to_string(),
            _ => String::new(),
        };
        ck.statement(s);
    }

    // The copies of generic functions, which may ask for more copies.
    ck.globals = consts
        .iter()
        .filter_map(|(n, _)| ck.scopes[0].get(n).cloned())
        .collect();
    let mut made = Vec::new();
    while let Some((mut f, bindings)) = ck.pending.pop() {
        let template = f.name.split('<').next().unwrap_or_default().to_string();
        let types: Vec<String> = templates[&template]
            .generics
            .iter()
            .map(|g| format!("{g} = {}", type_name(&bindings[g], &ck.types.records)))
            .collect();
        ck.bindings = bindings;
        let before = ck.errors.len();
        if let Err(e) = ck.func(&mut f) {
            ck.note(e);
        }
        for e in ck.errors.iter_mut().skip(before) {
            if !e.msg.contains(" (in '") {
                e.msg = format!("{} (in '{template}' with {})", e.msg, types.join(", "));
            }
        }
        made.push(f);
    }
    if !ck.errors.is_empty() {
        return Err(Error::many(std::mem::take(&mut ck.errors)));
    }
    let sigs = std::mem::take(&mut ck.sigs);
    prog.funcs.extend(made);

    let records = ck.types.records;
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
        // The checker makes sure the arms cover everything.
        ExprKind::Cases(_, cases, other) => other.as_deref().is_none_or(diverges) && cases.iter().all(|c| diverges(&c.body)),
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
            ExprKind::Cases(_, cases, other) => other.as_deref().is_some_and(has_break) || cases.iter().any(|c| has_break(&c.body)),
            ExprKind::Rewind(b) => has_break(b),
            _ => false,
        },
        _ => false,
    })
}

/// Reads and checks the functions of the prelude that were left unread, when they are asked for.
pub struct Reader<'a>(Checker<'a>);

impl<'a> Reader<'a> {
    pub fn new(externs: &'a [Extern], checked: &Checked) -> Reader<'a> {
        // The prelude has no types and no generic functions of its own.
        static NONE: std::sync::LazyLock<HashMap<String, Func>> = std::sync::LazyLock::new(HashMap::new);
        Reader(Checker::new(Types::default(), checked.sigs.clone(), &NONE, externs))
    }

    /// `f` with its body.
    pub fn read(&mut self, f: &Func, source: &str) -> R<Func> {
        let mut f = crate::parse::function(source, f.line, 1).map_err(|e| e.within("prelude"))?;
        self.0.func(&mut f)?;
        match self.0.errors.pop() {
            Some(e) => Err(e.within("runtime")),
            None => Ok(f),
        }
    }
}

impl<'a> Checker<'a> {
    fn new(types: Types, sigs: HashMap<String, Sig>, templates: &'a HashMap<String, Func>, externs: &'a [Extern]) -> Checker<'a> {
        Checker {
            types,
            sigs,
            templates,
            pending: Vec::new(),
            bindings: HashMap::new(),
            externs,
            scopes: Vec::new(),
            globals: Vec::new(),
            ret: Ty::Unit,
            effects: true,
            prelude: false,
            loops: 0,
            lambdas: Vec::new(),
            module: String::new(),
            runtime: false,
            each_floor: 0,
            comptime: false,
            comptime_floor: 0,
            errors: Vec::new(),
            poisoned: HashSet::new(),
            top_names: HashSet::new(),
            dead_files: HashSet::new(),
            in_opener: false,
        }
    }
}

impl Checker<'_> {
    /// Keep a mistake and go on. One with no words is the echo of an earlier one, and is dropped.
    fn note(&mut self, e: Error) {
        if !e.msg.is_empty() && self.errors.len() < crate::MOST_ERRORS {
            self.errors.push(e);
        }
    }

    /// Keep a mistake that does not stop the statement from being checked.
    fn soft(&mut self, r: R<()>) {
        if let Err(e) = r {
            self.note(e);
        }
    }

    /// Check one statement; a mistake in it is kept, and what it would have made is marked so that
    /// the lines that use it are not blamed too.
    fn statement(&mut self, s: &mut Stmt) {
        let (scopes, loops, lambdas) = (self.scopes.len(), self.loops, self.lambdas.len());
        let (each_floor, comptime, comptime_floor) = (self.each_floor, self.comptime, self.comptime_floor);
        let Err(e) = self.stmt(s) else { return };
        // Whatever the statement was in the middle of opening stays open no longer.
        self.scopes.truncate(scopes);
        self.lambdas.truncate(lambdas);
        (self.loops, self.each_floor, self.comptime, self.comptime_floor) = (loops, each_floor, comptime, comptime_floor);
        self.note(e);
        match s {
            Stmt::Let { name, ann, .. } => {
                if self.scopes.last().is_some_and(|sc| sc.get(name).is_some()) {
                    return;
                }
                // A written type is still good to know, whatever the value was.
                match ann.as_ref().and_then(|t| self.types.resolve(t, &self.bindings).ok()) {
                    Some(ty) => self.scopes.last_mut().unwrap().push(Var { name: name.clone(), ty, constant: false, shared: false, at: (0, 0) }),
                    None => {
                        self.poisoned.insert(name.clone());
                    }
                }
            }
            Stmt::Unpack { targets, declare: true, .. } => {
                for t in targets {
                    if let ExprKind::Var(n) = &t.kind {
                        self.poisoned.insert(n.clone());
                    }
                }
            }
            _ => {}
        }
    }

    fn func(&mut self, f: &mut Func) -> R<()> {
        self.poisoned.clear();
        let sig = &self.sigs[&f.name];
        let (params, ret) = (sig.params.clone(), sig.ret.clone());
        self.ret = ret.clone();
        self.prelude = f.prelude;
        self.runtime = f.runtime();
        self.module = f.module.clone();
        self.effects = f.prelude || f.name.split('<').next().unwrap_or_default().ends_with('!');
        self.scopes = vec![Scope::default()];
        for ((name, _), ty) in f.params.iter().zip(&params) {
            self.scopes[0].push(Var { name: name.clone(), ty: ty.clone(), constant: false, shared: false, at: (0, 0) });
        }
        let want = (ret != Ty::Unit).then_some(ret);
        let got = self.block(&mut f.body, want.as_ref());
        let got = match got {
            Err(e) if f.prelude => return Err(e.within("runtime")),
            got => got?,
        };
        if let Some(want) = want
            && got != want
            && got != Ty::Never
            && !diverges(&f.body)
        {
            return err_at(
                f.line,
                format!(
                    "function '{}' should give {} but its last line gives {}",
                    f.name.split('<').next().unwrap_or_default(),
                    self.name_of(&want),
                    self.name_of(&got)
                ),
            );
        }
        Ok(())
    }

    /// Picks the types of a generic call, makes that copy of the function if it is new, and
    /// gives its name and result type.
    fn instantiate(&mut self, t: &Func, args: &mut [Expr], line: u32, col: u32) -> R<(String, Ty)> {
        let fail = |msg: String| Err::<(String, Ty), _>(Error::new(line, col, msg));
        if t.params.len() != args.len() {
            return fail(format!("'{}' takes {}, given {}", t.name, values(t.params.len()), args.len()));
        }
        let mut bound = HashMap::new();
        // A closure without its types comes last: the other values say what they are.
        let (late, first): (Vec<_>, Vec<_>) =
            args.iter_mut().zip(&t.params).partition(|(a, _)| matches!(&a.kind, ExprKind::Lambda { params, .. } if params.iter().any(|p| p.1.is_none())));
        for (a, (_, want)) in first.into_iter().chain(late) {
            // While it has a type parameter nothing has decided, this value decides it.
            if t.generics.iter().any(|g| !bound.contains_key(g) && mentions(want, g)) {
                let hint = match (&a.kind, want) {
                    (ExprKind::Lambda { .. }, TyExpr::Fn(params, ret, _)) => {
                        let mut known = |w: &TyExpr| {
                            let open = t.generics.iter().any(|g| !bound.contains_key(g) && mentions(w, g));
                            if open { Ok(Ty::Unknown) } else { self.types.resolve(w, &bound) }
                        };
                        let params = params.iter().map(&mut known).collect::<R<Vec<_>>>()?;
                        let ret = ret.as_deref().map_or(Ok(Ty::Unit), &mut known)?;
                        Some(Ty::Fn(params, Box::new(ret)))
                    }
                    _ => None,
                };
                let before = self.errors.len();
                let got = self.value(a, hint.as_ref())?;
                // A mistake inside a closure leaves its result unknown: say only the mistake.
                if self.errors.len() > before && matches!(a.kind, ExprKind::Lambda { .. }) {
                    return Err(self.errors.pop().unwrap());
                }
                if got != Ty::Never && !self.types.unify(want, &got, &t.generics, &mut bound)? {
                    return err(a, format!("expected {}, found {}", written(want), self.name_of(&got)));
                }
            } else {
                let want = self.types.resolve(want, &bound)?;
                self.expect(a, &want)?;
            }
        }
        if let Some(g) = t.generics.iter().find(|g| !bound.contains_key(*g)) {
            return fail(format!("cannot tell what '{g}' is here"));
        }
        for (a, (_, want)) in args.iter_mut().zip(&t.params) {
            if matches!(want, TyExpr::Opt(_)) {
                let want = self.types.resolve(want, &bound)?;
                self.coerce(a, &want);
                if a.ty != want && a.ty != Ty::Never {
                    return err(a, format!("expected {}, found {}", self.name_of(&want), self.name_of(&a.ty)));
                }
            }
        }
        if bound.values().any(|b| nesting(b, &self.types.records) > 16) {
            return fail(format!("'{}' keeps making new types: each call asks for a deeper one", t.name));
        }
        let types: Vec<String> = t.generics.iter().map(|g| self.name_of(&bound[g])).collect();
        let instance = format!("{}<{}>", t.name, types.join(", "));
        if !self.sigs.contains_key(&instance) {
            let params = t.params.iter().map(|p| self.types.resolve(&p.1, &bound)).collect::<R<Vec<_>>>()?;
            let ret = match &t.ret {
                Some(r) => self.types.resolve(r, &bound)?,
                None => Ty::Unit,
            };
            self.sigs.insert(instance.clone(), Sig { params, ret });
            let mut copy = t.clone();
            copy.name = instance.clone();
            copy.generics.clear();
            self.pending.push((copy, bound));
        }
        let ret = self.sigs[&instance].ret.clone();
        Ok((instance, ret))
    }

    fn name_of(&self, t: &Ty) -> String {
        type_name(t, &self.types.records)
    }

    /// A use of the variable at `depth`: every closure it is outside of has to carry it.
    fn capture(&mut self, name: &str, depth: usize, ty: &Ty) {
        for (floor, captures) in &mut self.lambdas {
            if depth < *floor && !captures.iter().any(|c| c.0 == name) {
                captures.push((name.to_string(), ty.clone()));
            }
        }
    }

    fn is_closure(&self, name: &str) -> bool {
        self.lookup(name).is_some_and(|v| matches!(v.1.ty, Ty::Fn(..)))
    }

    fn lookup(&self, name: &str) -> Option<(usize, &Var)> {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if let Some(v) = scope.get(name) {
                return Some((i, v));
            }
        }
        // A module sees its own constants and imported ones, which all have dots in their names.
        let hidden = !self.module.is_empty() && !name.contains('.');
        self.globals.iter().rev().find(|v| !hidden && v.name == name).map(|v| (0, v))
    }

    /// In a module, a bare name that is not a local is one of its own constants.
    fn qualify(&self, name: &mut String) {
        if !self.module.is_empty() && self.lookup(name).is_none() {
            let full = format!("{}.{name}", self.module);
            if self.lookup(&full).is_some() {
                *name = full;
            }
        }
    }

    /// The shared constant that writing to `e` would change.
    fn shared_root<'e>(&self, e: &'e Expr) -> Option<&'e str> {
        match &e.kind {
            ExprKind::Var(n) => self.lookup(n).filter(|v| v.1.shared).map(|_| n.as_str()),
            ExprKind::Index(base, _) | ExprKind::Field(base, _) => self.shared_root(base),
            _ => None,
        }
    }

    /// Checks a block and returns the type of its value.
    fn block(&mut self, body: &mut [Stmt], want: Option<&Ty>) -> R<Ty> {
        self.scopes.push(Scope::default());
        let n = body.len();
        let mut result = Ty::Unit;
        for (i, s) in body.iter_mut().enumerate() {
            if i + 1 == n
                && let Stmt::Expr(e) = s
            {
                result = match self.expr(e, want) {
                    Ok(t) => t,
                    Err(e) => {
                        self.note(e);
                        Ty::Never
                    }
                };
            } else {
                self.statement(s);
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
        let raw = self.prelude && *want == Ty::Int && (got.is_heap() || got == Ty::File);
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
            Stmt::Let { name, ann, value, line, col } => {
                let want = match ann {
                    Some(t) => Some(self.types.resolve(t, &self.bindings)?),
                    None => None,
                };
                let ty = self.value(value, want.as_ref())?;
                if let Some(w) = &want
                    && ty != *w
                    && ty != Ty::Never
                {
                    return err(value, format!("'{name}' is {}, found {}", self.name_of(w), self.name_of(&ty)));
                }
                if let Some(old) = self.scopes.last().unwrap().get(name) {
                    let first = Some(old.at).filter(|at| *at != (0, 0));
                    let e = Error::new(*line, *col, format!("'{name}' already exists here")).len(name.chars().count()).help(format!("to change it write '{name} = ...'"));
                    return Err(match first {
                        Some((l, c)) => e.also(l, c, "first made here"),
                        None => e,
                    });
                }
                let constant = is_const_expr(value);
                // Only the main file's own top level has one scope.
                let shared = constant && self.scopes.len() == 1;
                let ty = want.unwrap_or(ty);
                self.scopes.last_mut().unwrap().push(Var { name: name.clone(), ty, constant, shared, at: (*line, *col) });
            }
            Stmt::Assign { target, op, value, line } => {
                let add = *op == Some(BinOp::Add);
                let ty = self.target(target, *line, add)?;
                if add && let Ty::List(t) = &ty {
                    let one = (**t).clone();
                    self.expect(value, &ty).map_err(|e| {
                        if value.ty == one { e.help("'+=' adds the values of another list; put one value in [ ], or use 'push'") } else { e }
                    })?;
                    *s = self.pushes(target.clone(), value.clone())?;
                    return Ok(());
                }
                self.expect(value, &ty)?;
                if let Some(op) = op {
                    let ok = match op {
                        BinOp::Add => matches!(ty, Ty::Int | Ty::Float | Ty::Str),
                        BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => matches!(ty, Ty::Int | Ty::Float),
                        _ => ty == Ty::Int,
                    };
                    if !ok {
                        return err(target, format!("this operator does not work on {}", self.name_of(&ty)));
                    }
                }
            }
            Stmt::Unpack { targets, declare, value, line } => self.unpack(targets, *declare, value, *line)?,
            Stmt::Expr(e) => {
                self.expr(e, None)?;
            }
            Stmt::While { cond, body } => {
                self.expect(cond, &Ty::Bool)?;
                self.loops += 1;
                self.block(body, None)?;
                self.loops -= 1;
            }
            Stmt::For { place, var, iter, body } => {
                let mut ty = self.iter(iter)?;
                let new = |name: &String, ty: Ty| Var { name: name.clone(), ty, constant: false, shared: false, at: (0, 0) };
                let mut names = Vec::new();
                if let Some(place) = place {
                    let mut place_ty = Ty::Int;
                    // `iter` has put the map inside a call for its keys.
                    if let Iter::List(e) = iter
                        && let ExprKind::Call(_, args) = &e.kind
                        && let Some(Ty::Map(_, value)) = args.first().map(|a| &a.ty)
                        && matches!(&e.kind, ExprKind::Call(n, _) if n == "__keys")
                    {
                        place_ty = std::mem::replace(&mut ty, (**value).clone());
                    }
                    names.push(new(place, place_ty));
                }
                names.push(new(var, ty));
                self.scopes.push(names.into_iter().collect());
                self.loops += 1;
                self.block(body, None)?;
                self.loops -= 1;
                self.scopes.pop();
            }
            Stmt::With { var, opener, fail, body, .. } => {
                self.in_opener = true;
                let got = self.expr(opener, None);
                self.in_opener = false;
                if got? != Ty::File {
                    return err(opener, "'with' needs open!, create! or append!");
                }
                if let Some(fail) = fail {
                    self.block(fail, None)?;
                }
                self.scopes.push(Scope::one(Var { name: var.clone(), ty: Ty::File, constant: false, shared: false, at: (0, 0) }));
                let result = self.block(body, None);
                self.scopes.pop();
                self.dead_files.insert(var.clone());
                result?;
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
                    // In a closure whose result nobody has named yet, this names it.
                    Some(v) if self.ret == Ty::Unknown => self.ret = self.value(v, None)?,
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

    /// `xs += ys` on lists, both checked already, as one `push` for each value of `ys`. Adding to the same
    /// list, and not making a longer one, keeps a loop of these from copying the whole list on each trip.
    fn pushes(&mut self, target: Expr, more: Expr) -> R<Stmt> {
        let (line, col) = (target.line, target.col);
        let new = |kind| Expr::new(kind, line, col);
        let var = |name: &str| new(ExprKind::Var(name.into()));
        let call = |name: &str, args| new(ExprKind::Call(format!("{BUILT_IN}{name}"), args));
        let keep = |name: &str, value| Stmt::Let { name: name.into(), ann: None, value, line, col };
        let known = |name: &str, ty: &Ty| Var { name: name.into(), ty: ty.clone(), constant: false, shared: false, at: (0, 0) };
        // A variable is named itself, so that the rules for `push` see which one it is.
        let to = if let ExprKind::Var(name) = &target.kind { var(name) } else { var("__to") };
        // The types are those of the target: a value that always leaves, as `return` does, has none of its own.
        let target_ty = target.ty.clone();
        let Ty::List(one) = &target_ty else { return err(&target, "internal: += on a list") };
        let mut names = vec![known("__to", &target_ty)];
        let mut body = Vec::new();
        // The order is that of `+=` on a number: the place, then the value, and then what is at the place by now.
        let mut target = target;
        let mut first = |name: &str, e: &mut Expr| {
            let mut named = Expr::new(ExprKind::Var(name.into()), e.line, e.col);
            named.ty = e.ty.clone();
            body.push(keep(name, std::mem::replace(e, named)));
        };
        match &mut target.kind {
            ExprKind::Index(base, at) => {
                first("__in", base);
                first("__at", at);
                // An index outside the list stops the program before the value is worked out; a missing key after it.
                if matches!(base.ty, Ty::List(_)) {
                    body.push(keep("__was", target.clone()));
                }
            }
            ExprKind::Field(base, _) => first("__in", base),
            _ => {}
        }
        // All values are worked out before the first is added, and the length is taken once: `xs += xs` ends.
        let mut adds = Vec::new();
        match more.kind {
            // A short list that is written out is never made.
            ExprKind::List(items) if items.len() <= 8 => {
                for (i, item) in items.into_iter().enumerate() {
                    let name = format!("__more{i}");
                    adds.push(Stmt::Expr(call("push", vec![to.clone(), var(&name)])));
                    names.push(known(&name, one));
                    body.push(keep(&name, item));
                }
            }
            _ => {
                names.push(known("__more", &target_ty));
                body.push(keep("__more", more));
                let item = new(ExprKind::Index(Box::new(var("__more")), Box::new(var("__i"))));
                let push = Stmt::Expr(call("push", vec![to, item]));
                let iter = Iter::Range(Box::new(new(ExprKind::Int(0))), Box::new(call("len", vec![var("__more")])));
                adds.push(Stmt::For { place: None, var: "__i".into(), iter, body: vec![push] });
            }
        }
        if !matches!(target.kind, ExprKind::Var(_)) {
            body.push(keep("__to", target));
        }
        self.scopes.push(names.into_iter().collect());
        let result = adds.iter_mut().try_for_each(|s| self.stmt(s));
        self.scopes.pop();
        result?;
        body.extend(adds);
        let mut zero = new(ExprKind::Int(0));
        zero.ty = Ty::Int;
        let mut block = new(ExprKind::Match(Box::new(zero), Vec::new(), body));
        block.ty = Ty::Unit;
        Ok(Stmt::Expr(block))
    }

    /// Checks what an assignment writes to and gives its type. With `add` it is the target of a `+=`.
    fn target(&mut self, target: &mut Expr, line: u32, add: bool) -> R<Ty> {
        if let ExprKind::Var(name) = &mut target.kind {
            self.qualify(name);
        }
        if let ExprKind::Var(name) = &target.kind {
            let Some((depth, var)) = self.lookup(name) else {
                if self.poisoned.contains(name) {
                    return Err(Error::new(0, 0, String::new()));
                }
                let e = Error::new(target.line, target.col, format!("'{name}' does not exist; use ':=' to create it")).len(name.chars().count());
                let near = closest(name, self.scopes.iter().flat_map(Scope::iter).map(|v| v.name.as_str()));
                return Err(match near {
                    Some(n) => e.help(format!("did you mean '{n}'?")),
                    None => e,
                });
            };
            if var.constant {
                return err(target, format!("'{name}' is a $ constant and cannot change"));
            }
            // `+=` on a list changes the list and not the variable, as `push` does.
            let list = add && matches!(var.ty, Ty::List(_));
            if !list && self.lambdas.last().is_some_and(|l| depth < l.0) {
                return err(target, format!("a closure has its own copy of '{name}' and cannot change it"));
            }
            if depth < self.each_floor {
                return err(target, "an 'each' body cannot change variables from outside it");
            }
            let ty = var.ty.clone();
            target.ty = ty.clone();
            return Ok(ty);
        }
        if self.each_floor > 0 {
            return Err(Error::new(line, 1, "an 'each' body cannot change lists or records".into()).help("change them in a function of their own, and call that here"));
        }
        // Not `expr`: writing to `xs[i]` still stops the program when `i` is out of range.
        let ty = self.expr(target, None)?;
        if let ExprKind::Index(base, _) = &target.kind
            && base.ty == Ty::Str
        {
            return err(target, "text cannot be changed in place");
        }
        // The list in a part can grow: the part stays the same list.
        if let ExprKind::Field(base, _) = &target.kind
            && let Ty::Rec(i) = base.ty
            && self.types.records[i].is_tuple()
            && !(add && matches!(ty, Ty::List(_)))
        {
            return Err(Error::new(target.line, target.col, format!("one part of {} cannot be changed", self.types.records[i].name)).help("make new ones, as in p = (1, p.1)"));
        }
        if let Some(n) = self.shared_root(target) {
            return err(target, constant_message(n));
        }
        Ok(ty)
    }

    /// `a, b := value` and `a, b = value`.
    fn unpack(&mut self, targets: &mut [Expr], declare: bool, value: &mut Expr, line: u32) -> R<()> {
        let want = if declare {
            None
        } else {
            let mut types = Vec::new();
            for t in targets.iter_mut() {
                types.push(self.target(t, line, false)?);
            }
            Some(Ty::Rec(self.types.tuple(types, line)?))
        };
        // A value of the wrong size is reported as such, not as a type mismatch.
        let size_fits = !matches!(&value.kind, ExprKind::Tuple(items) if items.len() != targets.len());
        let ty = self.value(value, want.as_ref().filter(|_| size_fits))?;
        let parts = match &ty {
            Ty::Rec(i) if self.types.records[*i].is_tuple() => self.types.records[*i].args.clone(),
            t => return err(value, format!("cannot unpack {}: it is not several values", self.name_of(t))),
        };
        if parts.len() != targets.len() {
            return err(value, format!("this has {} values, not {}", parts.len(), targets.len()));
        }
        if let Some(want) = &want
            && ty != *want
        {
            return err(value, format!("expected {}, found {}", self.name_of(want), self.name_of(&ty)));
        }
        if declare {
            for (t, ty) in targets.iter_mut().zip(parts) {
                let ExprKind::Var(name) = &t.kind else { return err(t, "cannot declare this") };
                // `_` throws a value away, so it may come back.
                if let Some(old) = self.scopes.last().unwrap().get(name).filter(|_| name != "_") {
                    let first = Some(old.at).filter(|at| *at != (0, 0));
                    let e = Error::new(t.line, t.col, format!("'{name}' already exists here")).len(name.chars().count()).help(format!("to change it write '{name} = ...'"));
                    return Err(match first {
                        Some((l, c)) => e.also(l, c, "first made here"),
                        None => e,
                    });
                }
                // Never a `$` constant: only `name := $ value` is one.
                let var = Var { name: name.clone(), ty: ty.clone(), constant: false, shared: false, at: (t.line, t.col) };
                self.scopes.last_mut().unwrap().push(var);
                t.ty = ty;
            }
        }
        Ok(())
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
                // Walking a map walks a copy of its keys, so the loop may change the map.
                Ty::Map(k, _) => {
                    let (line, col) = (e.line, e.col);
                    let map = std::mem::replace(&mut **e, Expr::new(ExprKind::Bool(false), line, col));
                    **e = Expr::new(ExprKind::Call("__keys".into(), vec![map]), line, col);
                    e.ty = Ty::List(k.clone());
                    Ok(*k)
                }
                // A text is walked one character at a time.
                Ty::Str => {
                    let (line, col) = (e.line, e.col);
                    let text = std::mem::replace(&mut **e, Expr::new(ExprKind::Bool(false), line, col));
                    **e = Expr::new(ExprKind::Call("__chars".into(), vec![text]), line, col);
                    e.ty = Ty::List(Box::new(Ty::Str));
                    Ok(Ty::Str)
                }
                t => err(e, format!("can only loop over a list or a range, not {}", self.name_of(&t))),
            },
        }
    }

    fn expr(&mut self, e: &mut Expr, want: Option<&Ty>) -> R<Ty> {
        if let Some(opt) = want
            && let Some(inner) = self.types.inner(opt)
        {
            // These pass what is wanted on to their own branches.
            let whole = matches!(
                e.kind,
                ExprKind::If(..) | ExprKind::Match(..) | ExprKind::Cases(..) | ExprKind::Rewind(_) | ExprKind::Else(..) | ExprKind::Comptime(_)
            ) || self.is_none(e);
            let ty = self.expr_kind(e, Some(if whole { opt } else { &inner }))?;
            e.ty = ty;
            self.coerce(e, opt);
            return Ok(e.ty.clone());
        }
        let ty = self.expr_kind(e, want)?;
        e.ty = ty.clone();
        Ok(ty)
    }

    fn is_none(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Var(n) if n == "none" && self.lookup(n).is_none())
    }

    /// Could this stop the program, where a missing value could be given instead?
    fn fallible(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Index(base, _) => matches!(base.ty, Ty::List(_) | Ty::Str | Ty::Map(..)),
            ExprKind::Call(n, args) if !(self.visible(n) && self.sigs.contains_key(n)) => match n.as_str() {
                "int" | "float" => args.first().is_some_and(|a| a.ty == Ty::Str),
                "read!" | "pop" => true,
                _ => false,
            },
            _ => false,
        }
    }

    /// Makes a value of `T`, or something that can fail to give one, into the `T?` wanted.
    fn coerce(&mut self, e: &mut Expr, opt: &Ty) {
        let inner = self.types.inner(opt);
        let plain = inner.as_ref() == Some(&e.ty);
        let missing_able = (plain || e.ty == *opt) && self.fallible(e);
        if !missing_able && !plain {
            return;
        }
        let (line, col) = (e.line, e.col);
        let value = std::mem::replace(e, Expr::new(ExprKind::Bool(false), line, col));
        e.kind = if missing_able { ExprKind::Try(Box::new(value)) } else { ExprKind::Variant(1, vec![value]) };
        e.ty = opt.clone();
    }

    /// Checks a value that has to be one that may be missing, and gives its `T?` type.
    fn maybe(&mut self, e: &mut Expr, what: &str) -> R<Ty> {
        let ty = self.value(e, None)?;
        if self.fallible(e) {
            let opt = if self.types.inner(&ty).is_some() { ty } else { Ty::Rec(self.types.optional(ty, e.line)?) };
            self.coerce(e, &opt);
            return Ok(opt);
        }
        if self.types.inner(&ty).is_none() {
            return err(e, format!("{what} needs a value that may be missing on its left, found {}", self.name_of(&ty)));
        }
        Ok(ty)
    }

    /// The enum `name` refers to here, by its full name.
    fn enum_named(&self, name: &str) -> Option<String> {
        if self.lookup(name).is_some() {
            return None;
        }
        let own = (!self.module.is_empty()).then(|| format!("{}.{name}", self.module));
        own.into_iter().chain([name.to_string()]).find(|n| {
            self.types.templates.get(n).is_some_and(|t| !t.variants.is_empty())
                || self.types.names.get(n).is_some_and(|i| !self.types.records[*i].variants.is_empty())
        })
    }

    /// `Shape.Circle(2.0)` and `Shape.Empty`: makes the node and gives its type.
    fn variant(&mut self, e: &mut Expr, name: &str, want: Option<&Ty>) -> R<Ty> {
        let (line, col) = (e.line, e.col);
        let fail = |msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        let (variant, mut args) = match std::mem::replace(&mut e.kind, ExprKind::Bool(false)) {
            ExprKind::Field(_, v) => (v, Vec::new()),
            ExprKind::Method { name, mut args, .. } => {
                args.remove(0);
                (name, args)
            }
            _ => return fail("internal: not a variant".into()),
        };
        let template = self.types.templates.get(name).cloned();
        let decided = match (&template, want) {
            (Some(_), Some(Ty::Rec(i))) if self.types.records[*i].base == name => Some(*i),
            (Some(_), _) => None,
            (None, _) => self.types.names.get(name).copied(),
        };
        let declared: Vec<(String, usize)> = match (&template, decided) {
            (Some(t), None) => t.variants.iter().map(|v| (v.0.clone(), v.1.len())).collect(),
            (_, i) => self.types.records[i.expect("an enum")].variants.iter().map(|v| (v.0.clone(), v.1.len())).collect(),
        };
        let Some(tag) = declared.iter().position(|v| v.0 == variant) else {
            let names: Vec<&str> = declared.iter().map(|v| v.0.as_str()).collect();
            let help = closest(&variant, names.iter().copied()).map_or_else(|| format!("'{name}' has the variants {}", names.join(", ")), |n| format!("did you mean '{n}'?"));
            return Err(Error::new(line, col, format!("'{name}' has no variant '{variant}'")).len(variant.chars().count()).help(help));
        };
        let n = declared[tag].1;
        if n != args.len() {
            let s = if n == 1 { "" } else { "s" };
            return fail(format!("'{variant}' holds {n} value{s}, given {}", args.len()));
        }
        let index = match decided {
            Some(i) => i,
            None => {
                let t = template.expect("generic");
                let holds = &t.variants[tag].1;
                let mut bound = HashMap::new();
                // Values that do not say their own type go last.
                let mut order: Vec<usize> = (0..args.len()).collect();
                order.sort_by_key(|&i| self.says_nothing(&args[i]));
                for i in order {
                    if t.generics.iter().any(|g| !bound.contains_key(g) && mentions(&holds[i], g)) {
                        let got = self.value(&mut args[i], None)?;
                        if got != Ty::Never && !self.types.unify(&holds[i], &got, &t.generics, &mut bound)? {
                            return err(&args[i], format!("expected {}, found {}", written(&holds[i]), self.name_of(&got)));
                        }
                    } else {
                        let want = self.types.resolve(&holds[i], &bound)?;
                        self.expect(&mut args[i], &want)?;
                    }
                }
                if let Some(g) = t.generics.iter().find(|g| !bound.contains_key(*g)) {
                    return fail(format!("cannot tell what '{g}' is here; write the type: 'x: {name}<...> := ...'"));
                }
                let types = t.generics.iter().map(|g| bound[g].clone()).collect();
                self.types.instance(name, types, line)?
            }
        };
        let holds = self.types.records[index].variants[tag].1.clone();
        for (a, t) in args.iter_mut().zip(&holds) {
            self.expect(a, t)?;
        }
        e.kind = ExprKind::Variant(tag, args);
        Ok(Ty::Rec(index))
    }

    /// An empty list, `none` and a variant holding nothing fit many types.
    fn says_nothing(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::List(x) => x.is_empty(),
            ExprKind::Map(x) => x.is_empty(),
            ExprKind::Field(base, _) => matches!(&base.kind, ExprKind::Var(n) if self.enum_named(n).is_some()),
            _ => self.is_none(e),
        }
    }

    fn cases(&mut self, value: &mut Expr, cases: &mut [Case], other: &mut Option<Vec<Stmt>>, want: Option<&Ty>, at: (u32, u32)) -> R<Ty> {
        let fail = |line: u32, col: u32, msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        let ty = if cases.iter().any(|c| c.name == "none" && c.binds.is_empty()) {
            self.maybe(value, "'none =>'")?
        } else {
            self.value(value, None)?
        };
        let index = match &ty {
            Ty::Rec(i) if !self.types.records[*i].variants.is_empty() => *i,
            t => return fail(at.0, at.1, format!("cannot match names against {}", self.name_of(t))),
        };
        let rec = &self.types.records[index];
        let (name, optional, variants) = (rec.name.clone(), rec.is_optional(), rec.variants.clone());
        let mut seen = vec![false; variants.len()];
        let mut result = Ty::Never;
        let mut same = true;
        for case in cases.iter_mut() {
            // On `T?` any name but `none` stands for the value that is there.
            let (tag, binds) = if optional && case.name != "none" {
                if !case.binds.is_empty() && case.binds != [case.name.clone()] {
                    return fail(case.line, 1, format!("write '{} =>': the name stands for the value", case.binds[0]));
                }
                (1, vec![case.name.clone()])
            } else {
                match variants.iter().position(|v| v.0 == case.name) {
                    Some(tag) => (tag, case.binds.clone()),
                    None if case.name == "_" => return Err(Error::new(case.line, 1, format!("'{name}' has no variant '_'")).help("the arm for everything else is written 'else => ...'")),
                    None => return fail(case.line, 1, format!("'{name}' has no variant '{}'", case.name)),
                }
            };
            if std::mem::replace(&mut seen[tag], true) {
                return fail(case.line, 1, format!("'{}' is matched twice", case.name));
            }
            let holds = &variants[tag].1;
            if !binds.is_empty() && binds.len() != holds.len() {
                let s = if holds.len() == 1 { "" } else { "s" };
                return fail(case.line, 1, format!("'{}' holds {} value{s}, not {}", case.name, holds.len(), binds.len()));
            }
            if let Some(name) = twice(binds.iter().map(String::as_str)) {
                return fail(case.line, 1, format!("'{name}' is bound twice in '{}'", case.name));
            }
            case.tag = tag;
            case.binds = binds.clone();
            let vars = binds.iter().zip(holds).map(|(n, t)| Var { name: n.clone(), ty: t.clone(), constant: false, shared: false, at: (0, 0) });
            self.scopes.push(vars.collect());
            let hint = (result != Ty::Never).then(|| result.clone());
            let t = self.block(&mut case.body, hint.as_ref().or(want))?;
            self.scopes.pop();
            if result == Ty::Never {
                result = t;
            } else if t != Ty::Never && t != result {
                same = false;
            }
        }
        match other {
            Some(other) => {
                let hint = (result != Ty::Never).then(|| result.clone());
                let t = self.block(other, hint.as_ref().or(want))?;
                if result == Ty::Never {
                    result = t;
                } else if t != Ty::Never && t != result {
                    same = false;
                }
            }
            None => {
                let missing: Vec<&str> = variants.iter().zip(&seen).filter(|v| !*v.1).map(|v| v.0.0.as_str()).collect();
                if !missing.is_empty() {
                    let missing = if optional && missing == ["some"] { "a value".to_string() } else { missing.join(", ") };
                    return fail(at.0, at.1, format!("'match' does not cover {missing}; add arms or 'else'"));
                }
            }
        }
        Ok(if same { result } else { Ty::Unit })
    }

    fn expr_kind(&mut self, e: &mut Expr, want: Option<&Ty>) -> R<Ty> {
        let (line, col) = (e.line, e.col);
        let fail = |msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        if self.is_none(e) {
            let Some(opt) = want.filter(|w| self.types.inner(w).is_some()) else {
                return fail("cannot tell what type this 'none' is; write it as 'x: int? := none'".into());
            };
            e.kind = ExprKind::Variant(0, Vec::new());
            return Ok(opt.clone());
        }
        // `Shape.Circle(..)` and `Shape.Empty`
        let named = match &e.kind {
            ExprKind::Field(base, _) => Some(&**base),
            ExprKind::Method { args, .. } => args.first(),
            _ => None,
        };
        if let Some(Expr { kind: ExprKind::Var(n), .. }) = named
            && let Some(name) = self.enum_named(n)
        {
            return self.variant(e, &name, want);
        }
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
            ExprKind::Var(name) => {
                self.qualify(name);
                match self.lookup(name) {
                    Some((depth, v)) => {
                        if self.comptime && !v.constant && depth < self.comptime_floor {
                            return fail(format!("'$' runs while compiling, so it cannot see '{name}'"));
                        }
                        let ty = v.ty.clone();
                        if ty == Ty::File && !self.prelude {
                            if self.lambdas.last().is_some_and(|l| depth < l.0) {
                                return fail("a closure cannot use a file".into());
                            }
                            if depth < self.each_floor {
                                return fail("an 'each' body cannot use a file".into());
                            }
                            return fail(NO_STORE.into());
                        }
                        self.capture(name, depth, &ty);
                        ty
                    }
                    None if self.dead_files.contains(name) => {
                        return fail(format!("'{name}' is a file and only lives inside its 'with' block"));
                    }
                    None if matches!(name.as_str(), "stdin" | "stdout" | "stderr") => return fail(NO_STORE.into()),
                    None if self.sigs.contains_key(name) || self.templates.contains_key(name) => {
                        return fail(format!("'{name}' is a function; to pass it as a value write 'fn(...) {{ {name}(...) }}'"));
                    }
                    None if self.poisoned.contains(name) => return Err(Error::new(0, 0, String::new())),
                    None => {
                        let names = self.scopes.iter().flat_map(Scope::iter).map(|v| v.name.as_str()).chain(self.sigs.keys().map(String::as_str));
                        // A bare `Green` where `Light.Green` is needed: say where it lives, not "make it first".
                        let variant_of = self.types.records.iter().find(|r| !r.name.ends_with('?') && r.variants.iter().any(|(v, _)| v == name)).map(|r| if r.base.is_empty() { r.name.clone() } else { r.base.clone() });
                        let help = if let Some(owner) = variant_of {
                            format!("'{name}' is a value of '{owner}': write {owner}.{name}")
                        } else if self.top_names.contains(name) {
                            "a function cannot see a variable made outside it: pass it in as a parameter, or make it a constant with '$'".to_string()
                        } else if let Some(help) = elsewhere(name) {
                            help.to_string()
                        } else {
                            closest(name, names).map_or_else(|| format!("make it first with '{name} := ...'"), |n| format!("did you mean '{n}'?"))
                        };
                        return Err(Error::new(line, col, format!("'{name}' does not exist")).len(name.chars().count()).help(help));
                    }
                }
            }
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
                if matches!(op, BinOp::Eq | BinOp::Ne) && self.is_none(b) {
                    let opt = self.maybe(a, "'== none'")?;
                    b.kind = ExprKind::Variant(0, Vec::new());
                    b.ty = opt;
                    return Ok(Ty::Bool);
                }
                let ta = self.value(a, None)?;
                let tb = self.value(b, Some(&ta))?;
                // An enum compares against one of its empty variants, or against its own kind when
                // none of its variants holds anything.
                if matches!(op, BinOp::Eq | BinOp::Ne)
                    && ta == tb
                    && let Ty::Rec(i) = ta
                    && !self.types.records[i].is_optional()
                    && !self.types.records[i].variants.is_empty()
                    && (matches!(&b.kind, ExprKind::Variant(_, x) if x.is_empty())
                        || self.types.records[i].variants.iter().all(|v| v.1.is_empty()))
                {
                    return Ok(Ty::Bool);
                }
                if let Some(t) = [&ta, &tb].into_iter().find(|t| self.types.inner(t).is_some()) {
                    let name = [&**a, &**b].into_iter().find_map(|e| if let ExprKind::Var(n) = &e.kind { (e.ty == *t).then_some(n.as_str()) } else { None });
                    let e = Error::new(line, col, format!("this is {}, which may be missing: use '??' or 'match' first", self.name_of(t)));
                    return Err(match name {
                        Some(n) => e.help(format!("'{n} ?? other' is other when {n} is missing; in 'match {n} {{ none => ...  v => ... }}' v is the value inside")),
                        None => e,
                    });
                }
                if ta != tb && ta != Ty::Never && tb != Ty::Never {
                    let e = Error::new(line, col, format!(
                        "both sides must have the same type, found {} and {} (use float(), int() or str())",
                        self.name_of(&ta),
                        self.name_of(&tb)
                    ));
                    // `s[0] == "a"`
                    let byte = |e: &Expr| matches!(&e.kind, ExprKind::Index(s, _) if s.ty == Ty::Str);
                    return Err(if ta == Ty::Str && byte(b) || tb == Ty::Str && byte(a) {
                        e.help("s[i] is the number of a byte; s[i..i + 1] is text, and \"a\"[0] is the number of 'a'")
                    } else {
                        e
                    });
                }
                let ok = match op {
                    BinOp::Eq | BinOp::Ne => self.comparable(&ta, &mut HashSet::new()),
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
                if let Ty::Map(k, v) = bt {
                    self.expect(i, &k)?;
                    return Ok(*v);
                }
                self.expect(i, &Ty::Int)?;
                match bt {
                    Ty::List(t) => *t,
                    Ty::Str => Ty::Int,
                    t => return fail(format!("cannot index {}", self.name_of(&t))),
                }
            }
            ExprKind::Field(base, field) => match self.expr(base, None)? {
                Ty::Rec(i) => match self.types.records[i].fields.iter().find(|f| f.0 == *field) {
                    Some(f) => f.1.clone(),
                    None => {
                        let record = &self.types.records[i];
                        if record.is_tuple() {
                            let e = Error::new(line, col, format!("{} has no part '{field}'", record.name)).len(field.chars().count());
                            return Err(e.help(format!("its parts are .0 to .{}", record.fields.len() - 1)));
                        }
                        let names: Vec<&str> = record.fields.iter().map(|f| f.0.as_str()).collect();
                        let help = closest(field, names.iter().copied()).map(|n| format!("did you mean '{n}'?")).or_else(|| (!names.is_empty()).then(|| format!("'{}' has the fields {}", record.name, names.join(", "))));
                        let e = Error::new(line, col, format!("'{}' has no field '{field}'", record.name)).len(field.chars().count());
                        return Err(match help {
                            Some(h) => e.help(h),
                            None => e,
                        });
                    }
                },
                t => {
                    let e = Error::new(line, col, format!("{} has no field '{field}'", self.name_of(&t))).len(field.chars().count());
                    let long = asks_length(field) && matches!(t, Ty::Str | Ty::List(_) | Ty::Map(..));
                    let number = field.parse::<u64>().is_ok() && matches!(t, Ty::Str | Ty::List(_));
                    return Err(if long {
                        e.help("write 'len(...)' around it")
                    } else if number {
                        e.help(format!("write '[{field}]'"))
                    } else {
                        e
                    });
                }
            },
            ExprKind::Tuple(items) => {
                let wanted = match want {
                    Some(Ty::Rec(i)) if self.types.records[*i].is_tuple() && self.types.records[*i].args.len() == items.len() => {
                        Some(self.types.records[*i].args.clone())
                    }
                    _ => None,
                };
                let mut parts = Vec::new();
                for (i, item) in items.iter_mut().enumerate() {
                    parts.push(match &wanted {
                        Some(w) => {
                            self.expect(item, &w[i])?;
                            w[i].clone()
                        }
                        None => self.value(item, None)?,
                    });
                }
                Ty::Rec(self.types.tuple(parts, line)?)
            }
            ExprKind::Else(a, b) => {
                let opt = self.maybe(a, "'??'")?;
                let inner = self.types.inner(&opt).expect("may be missing");
                // `b` is a plain value, or one more that may be missing.
                if want == Some(&opt) || self.is_none(b) {
                    self.expect(b, &opt)?;
                    opt
                } else {
                    match self.value(b, Some(&inner))? {
                        t if t == inner || t == Ty::Never => inner,
                        t if t == opt => opt,
                        t => return err(b, format!("expected {}, found {}", self.name_of(&inner), self.name_of(&t))),
                    }
                }
            }
            ExprKind::Cases(value, cases, other) => self.cases(value, cases, other, want, (line, col))?,
            // Made by the checker, which may look at an expression twice.
            ExprKind::Variant(_, _) | ExprKind::Try(_) => e.ty.clone(),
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
            ExprKind::Map(entries) => {
                let mut types = match want {
                    Some(Ty::Map(k, v)) => Some(((**k).clone(), (**v).clone())),
                    _ => None,
                };
                for (k, v) in entries {
                    match &types {
                        Some((kt, vt)) => {
                            self.expect(k, kt)?;
                            self.expect(v, vt)?;
                        }
                        None => {
                            let kt = self.value(k, None)?;
                            if !matches!(kt, Ty::Int | Ty::Str) {
                                return err(k, "a map key is int or str");
                            }
                            types = Some((kt, self.value(v, None)?));
                        }
                    }
                }
                match types {
                    Some((k, v)) => Ty::Map(Box::new(k), Box::new(v)),
                    None => return fail("what goes in this empty map? write it as 'm: {str: int} := {}'".into()),
                }
            }
            ExprKind::Record(name, fields) => self.record(name, fields, want, line, col)?,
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
                let ty = self.value(value, Some(&Ty::Int))?;
                if let Ty::Rec(i) = &ty
                    && !self.types.records[*i].variants.is_empty()
                {
                    return err(value, format!("match arms for '{}' are its variants", self.types.records[*i].name));
                }
                if ty != Ty::Int && ty != Ty::Never {
                    return err(value, format!("expected int, found {}", self.name_of(&ty)));
                }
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
                self.scopes.push(Scope::one(Var { name: var.clone(), ty: elem, constant: false, shared: false, at: (0, 0) }));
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
                let saved = (self.comptime, self.effects, self.comptime_floor);
                if !self.comptime {
                    self.comptime_floor = self.scopes.len();
                }
                self.comptime = true;
                self.effects = false;
                let t = self.value(inner, want)?;
                (self.comptime, self.effects, self.comptime_floor) = saved;
                t
            }
            ExprKind::Invoke(callee, args) => match self.value(callee, None)? {
                Ty::Fn(params, ret) => {
                    if params.len() != args.len() {
                        let s = if params.len() == 1 { "" } else { "s" };
                        return fail(format!("this closure takes {} value{s}, given {}", params.len(), args.len()));
                    }
                    for (a, t) in args.iter_mut().zip(&params) {
                        self.expect(a, t)?;
                    }
                    *ret
                }
                t => return fail(format!("cannot call {}: it is not a function", self.name_of(&t))),
            },
            ExprKind::Method { name, full, args } => {
                // Only when some type has a closure in a field of this name is the receiver looked at first.
                let held = self.types.records.iter().any(|r| r.fields.iter().any(|f| f.0 == *name && matches!(f.1, Ty::Fn(..))));
                let mut field = false;
                if (held || !self.types.templates.is_empty())
                    && let Ty::Rec(i) = self.value(&mut args[0], None)?
                {
                    field = self.types.records[i].fields.iter().any(|f| f.0 == *name && matches!(f.1, Ty::Fn(..)));
                }
                let mut rest = std::mem::take(args);
                e.kind = if field {
                    let receiver = rest.remove(0);
                    let callee = Expr::new(ExprKind::Field(Box::new(receiver), name.clone()), line, col);
                    ExprKind::Invoke(Box::new(callee), rest)
                } else {
                    ExprKind::Call(full.clone(), rest)
                };
                return self.expr_kind(e, want);
            }
            ExprKind::Lambda { params, ret, body, captures } => {
                if let Some(name) = twice(params.iter().map(|p| p.0.as_str())) {
                    return fail(format!("'{name}' is a parameter twice"));
                }
                // Types left out come from the place the closure goes to.
                let (known, known_ret) = match want {
                    Some(Ty::Fn(p, r)) => (Some(p), Some(&**r)),
                    _ => (None, None),
                };
                if let Some(k) = known
                    && k.len() != params.len()
                    && params.iter().any(|p| p.1.is_none())
                {
                    return fail(format!("this closure takes {}, but it is given {}", values(params.len()), k.len()));
                }
                let mut params_ty = Vec::new();
                for (i, (name, ty)) in params.iter().enumerate() {
                    params_ty.push(match (ty, known.and_then(|k| k.get(i))) {
                        (Some(t), _) => self.types.resolve(t, &self.bindings)?,
                        (None, Some(t)) if *t != Ty::Unknown => t.clone(),
                        _ => return Err(Error::new(line, col, format!("nothing here says what '{name}' is")).len(2).help(format!("write its type, as in {name}: int"))),
                    });
                }
                // `Unknown` until the body, or the first 'return', says it.
                let ret_ty = match ret {
                    Some(r) => self.types.resolve(r, &self.bindings)?,
                    None => known_ret.cloned().unwrap_or(Ty::Unit),
                };
                let saved = (std::mem::replace(&mut self.ret, ret_ty.clone()), self.effects, self.loops, self.each_floor);
                (self.effects, self.loops, self.each_floor) = (false, 0, 0);
                let own = params.iter().zip(&params_ty).map(|(p, ty)| Var { name: p.0.clone(), ty: ty.clone(), constant: false, shared: false, at: (0, 0) });
                self.scopes.push(own.collect());
                self.lambdas.push((self.scopes.len() - 1, Vec::new()));
                let wanted = (ret_ty != Ty::Unit && ret_ty != Ty::Unknown).then(|| ret_ty.clone());
                let got = self.block(body, wanted.as_ref())?;
                let found = self.ret.clone();
                let (ret_ty, wanted) = match (ret_ty, found) {
                    (Ty::Unknown, Ty::Unknown) => (if got == Ty::Never { Ty::Unit } else { got.clone() }, None),
                    (Ty::Unknown, said) => (said.clone(), Some(said).filter(|t| *t != Ty::Unit)),
                    (known, _) => (known, wanted),
                };
                if let Some(w) = &wanted
                    && got != *w
                    && got != Ty::Never
                    && !diverges(body)
                {
                    return fail(format!("this closure should give {} but its last line gives {}", self.name_of(w), self.name_of(&got)));
                }
                *captures = self.lambdas.pop().expect("pushed above").1;
                self.scopes.pop();
                (self.ret, self.effects, self.loops, self.each_floor) = saved;
                Ty::Fn(params_ty, Box::new(ret_ty))
            }
            ExprKind::Call(name, args) => {
                // A variable holding a closure is called before a function of the same name.
                let own = format!("{}.", self.module);
                let bare = name.strip_prefix(own.as_str()).unwrap_or(name);
                if self.is_closure(bare) {
                    let callee = Expr::new(ExprKind::Var(bare.to_string()), line, col);
                    let args = std::mem::take(args);
                    e.kind = ExprKind::Invoke(Box::new(callee), args);
                    return self.expr_kind(e, want);
                }
                let templates = self.templates;
                if let Some(t) = templates.get(name)
                    && self.visible(name)
                {
                    self.soft(self.may_call(name, line, col));
                    let (instance, ret) = self.instantiate(t, args, line, col)?;
                    *name = instance;
                    return Ok(ret);
                }
                let name = name.clone();
                return self.call(&name, args, want, line, col);
            }
        })
    }

    fn record(&mut self, name: &str, fields: &mut [(String, Expr)], want: Option<&Ty>, line: u32, col: u32) -> R<Ty> {
        let fail = |msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        let template = self.types.templates.get(name).cloned();
        let made = self.types.names.get(name).map(|i| &self.types.records[*i]);
        if template.as_ref().is_some_and(|t| !t.variants.is_empty()) || made.is_some_and(|r| !r.variants.is_empty()) {
            return fail(format!("'{name}' is an enum; write one of its variants, as in {name}.Variant(..)"));
        }
        // A generic type is already decided when the place it goes to says which copy it wants.
        let decided = match (&template, want) {
            (Some(_), Some(Ty::Rec(i))) if self.types.records[*i].base == name => Some(*i),
            (Some(_), _) => None,
            (None, _) => match self.types.names.get(name) {
                Some(i) => Some(*i),
                None => return fail(format!("unknown type '{name}'")),
            },
        };
        let declared: Vec<String> = match (&template, decided) {
            (Some(t), None) => t.fields.iter().map(|f| f.0.clone()).collect(),
            (_, i) => self.types.records[i.expect("decided")].fields.iter().map(|f| f.0.clone()).collect(),
        };
        if let Some((f, _)) = fields.iter().find(|f| !declared.contains(&f.0)) {
            return fail(format!("'{name}' has no field '{f}'"));
        }
        if let Some(f) = declared.iter().find(|d| fields.iter().filter(|x| x.0 == **d).count() != 1) {
            return fail(format!("field '{f}' of '{name}' must be given exactly once"));
        }
        if let Some(i) = decided {
            for (f, v) in fields.iter_mut() {
                let t = self.types.records[i].fields.iter().find(|d| d.0 == *f).expect("declared").1.clone();
                self.expect(v, &t)?;
            }
            return Ok(Ty::Rec(i));
        }
        // Otherwise the values decide. An empty list or map says nothing, so those go last.
        let t = template.expect("not decided");
        let mut order: Vec<usize> = (0..fields.len()).collect();
        order.sort_by_key(|&i| match &fields[i].1.kind {
            ExprKind::List(items) => items.is_empty(),
            ExprKind::Map(entries) => entries.is_empty(),
            _ => false,
        });
        let mut bound = HashMap::new();
        for i in order {
            let (f, v) = &mut fields[i];
            let written_as = &t.fields.iter().find(|d| d.0 == *f).expect("declared").1;
            if t.generics.iter().any(|g| !bound.contains_key(g) && mentions(written_as, g)) {
                let got = match self.value(v, None) {
                    Ok(got) => got,
                    Err(_) if matches!(&v.kind, ExprKind::List(x) if x.is_empty()) || matches!(&v.kind, ExprKind::Map(x) if x.is_empty()) => {
                        let g = t.generics.iter().find(|g| !bound.contains_key(*g)).expect("one is left");
                        return fail(format!("cannot tell what '{g}' is here; write the type: 'x: {name}<...> := ...'"));
                    }
                    Err(e) => return Err(e),
                };
                if got != Ty::Never && !self.types.unify(written_as, &got, &t.generics, &mut bound)? {
                    return err(v, format!("expected {}, found {}", written(written_as), self.name_of(&got)));
                }
            } else {
                let want = self.types.resolve(written_as, &bound)?;
                self.expect(v, &want)?;
            }
        }
        if let Some(g) = t.generics.iter().find(|g| !bound.contains_key(*g)) {
            return fail(format!("cannot tell what '{g}' is here; write the type: 'x: {name}<...> := ...'"));
        }
        let args = t.generics.iter().map(|g| bound[g].clone()).collect();
        let i = self.types.instance(name, args, line)?;
        // A plain value given for a field that may be missing.
        for (f, v) in fields.iter_mut() {
            let t = self.types.records[i].fields.iter().find(|d| d.0 == *f).expect("declared").1.clone();
            self.coerce(v, &t);
            if v.ty != t && v.ty != Ty::Never {
                return err(v, format!("expected {}, found {}", self.name_of(&t), self.name_of(&v.ty)));
            }
        }
        Ok(Ty::Rec(i))
    }

    /// A module's own functions were given their full names; a bare one in it is the main file's.
    fn visible(&self, name: &str) -> bool {
        if name.starts_with("__") {
            return true;
        }
        !self.runtime && (self.module.is_empty() || name.contains('.'))
    }

    /// Whether `==` can look through a value of this type. Functions and files have nothing to
    /// compare. `seen` stops at a type that holds itself.
    fn comparable(&self, ty: &Ty, seen: &mut HashSet<usize>) -> bool {
        match ty {
            Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Never => true,
            Ty::List(item) => self.comparable(item, seen),
            Ty::Map(_, value) => self.comparable(value, seen),
            Ty::Rec(i) => {
                if !seen.insert(*i) {
                    return true;
                }
                let rec = &self.types.records[*i];
                rec.fields.iter().map(|f| &f.1).chain(rec.variants.iter().flat_map(|v| v.1.iter())).all(|t| self.comparable(t, seen))
            }
            _ => false,
        }
    }

    /// `!` functions only from `!` functions and the top level.
    fn may_call(&self, name: &str, line: u32, col: u32) -> R<()> {
        // A loop over a file calls the runtime; the user wrote `lines!` or `chunks!`.
        let shown = match name {
            "__f_more!" | "__f_line!" => "lines!",
            "__f_chunk!" => "chunks!",
            n => n,
        };
        let name = shown;
        if name.ends_with('!') && !self.effects && !(self.comptime && name == "read!") {
            return Err(Error::new(line, col, if !self.lambdas.is_empty() {
                format!("a closure cannot touch the outside world, so it cannot call '{name}'")
            } else if self.comptime {
                format!("'$' runs while compiling and cannot call '{name}'")
            } else if self.each_floor > 0 {
                format!("an 'each' body runs in parallel and cannot call '{name}'")
            } else {
                format!("'{name}' touches the outside world, so the function calling it needs '!' in its name")
            }));
        }
        Ok(())
    }

    /// A file may be handed to a function: the one place a file can go besides where it was opened.
    fn file_arg(&mut self, a: &mut Expr) -> bool {
        let ExprKind::Var(name) = &mut a.kind else { return false };
        self.qualify(name);
        let known = match self.lookup(name) {
            Some((depth, v)) => {
                v.ty == Ty::File
                    && !self.lambdas.last().is_some_and(|l| depth < l.0)
                    && depth >= self.each_floor
            }
            None => matches!(name.as_str(), "stdin" | "stdout" | "stderr"),
        };
        if known {
            a.ty = Ty::File;
        }
        known
    }

    fn call(&mut self, name: &str, args: &mut [Expr], want: Option<&Ty>, line: u32, col: u32) -> R<Ty> {
        let own = name.strip_prefix(BUILT_IN);
        let name = own.unwrap_or(name);
        let fail = |msg: String| Err::<Ty, _>(Error::new(line, col, msg));
        let opener = std::mem::take(&mut self.in_opener);
        let opens = matches!(name, "open!" | "create!" | "append!");
        if opens && !opener {
            return fail(format!("a file has to be opened by 'with': with f := {name} path {{ ... }}"));
        }
        if matches!(name, "lines!" | "chunks!") {
            return fail(format!("'{name}' only works in a for loop: for x in {name}(f) {{ ... }}"));
        }
        let visible = own.is_none() && self.visible(name);
        let user = self.sigs.get(name).filter(|_| visible).map(|s| (s.params.clone(), s.ret.clone()));
        let external = self.externs.iter().find(|x| visible && x.name == name);
        // Not stopping here, so the arguments are checked too and their mistakes are reported with it.
        self.soft(self.may_call(name, line, col));
        if let Some((params, ret)) = user {
            if params.len() != args.len() {
                let shape = params.iter().map(|t| self.name_of(t)).collect::<Vec<_>>().join(", ");
                return Err(Error::new(line, col, format!("'{name}' takes {}, given {}", values(params.len()), args.len())).len(name.chars().count()).help(format!("it is written {name}({shape})")));
            }
            for (n, (a, t)) in args.iter_mut().zip(&params).enumerate() {
                if self.file_arg(a) {
                    if *t != Ty::File && !(self.prelude && *t == Ty::Int) {
                        return err(a, format!("expected {}, found file", self.name_of(t)));
                    }
                    continue;
                }
                let shape = params.iter().map(|t| self.name_of(t)).collect::<Vec<_>>().join(", ");
                self.expect(a, t).map_err(|e| e.help_if_none(format!("value {} of '{name}', which is written {name}({shape})", n + 1)))?;
            }
            return Ok(ret);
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

        // `[value; n]`
        if name == "__filled" {
            let [value, n] = args else { return fail("internal: filled list".into()) };
            let elem = match want {
                Some(Ty::List(t)) => {
                    self.expect(value, t)?;
                    (**t).clone()
                }
                _ => self.value(value, None)?,
            };
            self.expect(n, &Ty::Int)?;
            return Ok(Ty::List(Box::new(elem)));
        }

        let want_list = match want {
            Some(t @ Ty::List(_)) => Some(t.clone()),
            _ => None,
        };
        let mut types = Vec::with_capacity(args.len());
        for (i, a) in args.iter_mut().enumerate() {
            if self.file_arg(a) {
                types.push(Ty::File);
                continue;
            }
            // `push(xs, [])` needs the list type as a hint for its second value.
            let hint = match (name, i, types.first()) {
                ("push" | "contains", 1, Some(Ty::List(t))) => Some((**t).clone()),
                ("contains" | "get" | "remove", 1, Some(Ty::Map(k, _))) => Some((**k).clone()),
                ("get", 2, Some(Ty::Map(_, v))) => Some((**v).clone()),
                ("sort", 1, Some(Ty::List(t))) => Some(Ty::Fn(vec![(**t).clone(), (**t).clone()], Box::new(Ty::Bool))),
                ("filter", 1, Some(Ty::List(t))) => Some(Ty::Fn(vec![(**t).clone()], Box::new(Ty::Bool))),
                ("join" | "sort" | "copy" | "sum" | "len" | "reverse", 0, _) => want_list.clone(),
                _ => None,
            };
            types.push(self.value(a, hint.as_ref())?);
        }
        use Ty::*;
        let list = |t: Ty| List(Box::new(t));
        let ty = match (name, &types[..]) {
            ("print!" | "show!", _) if types.contains(&File) => {
                return Err(Error::new(line, col, format!("'{name}' cannot show a file")).len(name.chars().count()).help("put text in a file with write!(file, text)"));
            }
            ("print!" | "show!", _) => Unit,
            ("read!", [Str]) => Str,
            ("read!", [Str, Int]) => list(Int),
            ("write!", [Str, Str] | [File, Str]) => Unit,
            ("open!" | "create!" | "append!", [Str]) => File,
            ("__f_more!", [File]) => Bool,
            ("__f_line!", [File]) => Str,
            ("__f_chunk!", [File, Int]) => Str,
            ("input!", [] | [Str]) => Str,
            ("exists!", [Str]) => Bool,
            ("eof!", []) => Bool,
            ("args!", []) => list(Str),
            ("exit!", [Int]) => Never,
            ("clock!", []) => Int,
            ("sleep!", [Int]) => Unit,
            ("random!", [Int]) => Int,
            ("syscall!", [Int, rest @ ..]) if rest.len() <= 6 && rest.iter().all(|t| *t == Int) => Int,
            ("len", [Str | List(_) | Map(..)]) => Int,
            ("contains", [Map(k, _), key]) if **k == *key => Bool,
            ("get", [Map(k, v), key, other]) if **k == *key && **v == *other => (**v).clone(),
            ("remove", [Map(k, _), key]) if **k == *key => Bool,
            ("keys" | "__keys", [Map(k, _)]) => list((**k).clone()),
            ("values", [Map(_, v)]) => list((**v).clone()),
            ("copy", [t @ Map(..)]) => t.clone(),
            ("push", [List(a), b]) if **a == *b => Unit,
            ("pop", [List(a)]) => (**a).clone(),
            ("sum", [List(a)]) if matches!(**a, Int | Float) => (**a).clone(),
            ("min" | "max", [List(a)]) if matches!(**a, Int | Float | Str) => (**a).clone(),
            ("min" | "max", [a @ (Int | Float | Str), b]) if a == b => a.clone(),
            ("abs", [a @ (Int | Float)]) => a.clone(),
            ("sqrt" | "floor" | "ceil" | "round" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "exp" | "log" | "log2" | "log10", [Float]) => Float,
            ("atan2" | "pow", [Float, Float]) => Float,
            ("pow", [Int, Int]) => Int,
            ("str", [_]) => Str,
            ("int", [Int | Float | Str | Bool]) => Int,
            ("float", [Int | Float | Str]) => Float,
            ("sort", [List(a)]) if matches!(**a, Int | Float | Str) => Unit,
            ("filter", [List(a), Fn(p, r)]) if p[..] == [(**a).clone()] && **r == Bool => list((**a).clone()),
            ("sort", [List(a), Fn(p, r)]) if **a != Bool && p[..] == [(**a).clone(), (**a).clone()] && **r == Bool => Unit,
            ("__chars", [Str]) => list(Str),
            ("__fixed", [Int | Float, Int]) => Str,
            ("__fixed", _) => return fail("only numbers have decimals".into()),
            ("__hex", [Int]) => Str,
            ("__hex", _) => return fail("only whole numbers have hexadecimal digits".into()),
            ("__pad", [Str | Bool, Int, Int]) if matches!(args[2].kind, ExprKind::Int(2)) && !matches!(&args[0].kind, ExprKind::Call(n, _) if n == "__hex" || n == "__fixed") => {
                return fail("only numbers can have zeros in front".into());
            }
            ("__pad", [Int | Float | Str | Bool, Int, Int]) => Str,
            ("__pad", _) => return Err(Error::new(line, col, format!("{} has no width", self.name_of(&types[0]))).help("put str(...) around it")),
            ("split", [Str, Str]) => list(Str),
            ("lines" | "words", [Str]) => list(Str),
            ("join", [List(a), Str]) if **a == Str => Str,
            ("trim" | "upper" | "lower" | "reverse", [Str]) => Str,
            ("reverse", [t @ List(_)]) => t.clone(),
            ("replace", [Str, Str, Str]) => Str,
            ("starts_with" | "ends_with", [Str, Str]) => Bool,
            ("find", [Str, Str]) => Int,
            ("contains", [Str, Str]) => Bool,
            ("contains", [List(a), b]) if **a == *b && matches!(**a, Int | Bool | Str | Float) => Bool,
            ("slice", [t @ (Str | List(_)), Int, Int]) => t.clone(),
            ("__slice", [t @ (Str | List(_)), Int] | [t @ (Str | List(_)), Int, Int]) => t.clone(),
            ("__slice", [Str | List(_), ..]) => {
                let bad = args[1..].iter().find(|a| a.ty != Int).unwrap_or(&args[0]);
                return err(bad, format!("expected int, found {}", self.name_of(&bad.ty)));
            }
            ("__slice", [t, ..]) => return fail(format!("only a list or text has slices, not {}", self.name_of(t))),
            ("__text_arm", [Str | Never, ..]) => Int,
            ("__text_arm", [t, ..]) => return err(&args[0], format!("the arms are text, but this is {}", self.name_of(t))),
            ("repeat", [Str, Int]) => Str,
            ("chr", [Int]) => Str,
            ("ord", [Str]) => Int,
            ("range", [Int, Int]) => list(Int),
            ("copy", [t @ List(_)]) => t.clone(),
            ("copy", [t @ Rec(i)]) if self.types.records[*i].variants.is_empty() => t.clone(),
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
            ("__cast_int_rows", [Int]) if self.prelude => List(Box::new(List(Box::new(Int)))),
            ("__cast_float_rows", [Int]) if self.prelude => List(Box::new(List(Box::new(Float)))),
            ("__callptr3" | "__clone" | "__protect", _) if self.prelude => Int,
            ("__escape", [Int]) if self.prelude => Unit,
            ("ushr" | "udiv" | "urem" | "umulh" | "mulh" | "wadd" | "wsub" | "wmul", [Int, Int]) => Int,
            ("ult" | "ule", [Int, Int]) => Bool,
            ("bits", [Float]) => Int,
            ("frombits", [Int]) => Float,
            _ => {
                let given: Vec<String> = types.iter().map(|t| self.name_of(t)).collect();
                if self.lookup(name).is_some() {
                    return fail(format!("'{name}' is a variable, not a function"));
                }
                let known = ["print!", "show!", "read!", "write!", "open!", "create!", "append!", "lines!", "chunks!", "input!", "exists!", "eof!", "args!", "exit!", "clock!", "sleep!", "random!", "len", "push", "pop", "sum", "min", "max", "abs", "sqrt", "floor", "ceil", "round", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "log", "log2", "log10", "pow", "str", "int", "float", "sort", "split", "lines", "words", "join", "trim", "upper", "lower", "find", "contains", "slice", "repeat", "chr", "ord", "range", "copy", "assert", "get", "remove", "keys", "values", "filter", "reverse", "replace", "starts_with", "ends_with"];
                if known.contains(&name) {
                    let e = Error::new(line, col, format!("'{name}' does not work with ({})", given.join(", "))).len(name.chars().count());
                    return Err(match (name, types.first()) {
                        ("range", Some(Int)) if types.len() == 1 => e.help("write 'for i in 0..n' to count, or range(0, n) for a list"),
                        ("push", Some(Ty::List(t))) => e.help(format!("the list holds {}, so push {}", self.name_of(t), self.name_of(t))),
                        _ => e,
                    });
                }
                let e = Error::new(line, col, format!("unknown function '{name}'")).len(name.chars().count());
                if asks_length(name) && matches!(types[..], [Str | List(_) | Map(..)]) {
                    return Err(e.help("did you mean 'len'?"));
                }
                if matches!((name, &types[..]), ("append" | "add", [List(_), _])) {
                    return Err(e.help("did you mean 'push'?"));
                }
                let bang = format!("{name}!");
                if known.contains(&bang.as_str()) || self.sigs.contains_key(&bang) {
                    return fail(format!("'{name}' touches the outside world; write it as '{bang}'"));
                }
                let near = closest(name, known.iter().copied().chain(self.sigs.keys().map(String::as_str)).chain(self.templates.keys().map(String::as_str)));
                return Err(match near {
                    Some(n) => e.help(format!("did you mean '{n}'?")),
                    None => e,
                });
            }
        };
        if matches!(name, "push" | "pop" | "sort" | "remove") && !self.prelude {
            if self.each_floor > 0 {
                return fail("an 'each' body cannot change lists or maps".into()).map_err(|e| e.help("change them in a function of their own, and call that here"));
            }
            if let Some(n) = args.first().and_then(|a| self.shared_root(a)) {
                return fail(constant_message(n));
            }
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
        ExprKind::Call(_, args) | ExprKind::List(args) | ExprKind::Tuple(args) | ExprKind::Variant(_, args) => {
            for a in args {
                walk_expr(a, f, g);
            }
        }
        ExprKind::Try(a) => walk_expr(a, f, g),
        ExprKind::Else(a, b) => {
            walk_expr(a, f, g);
            walk_expr(b, f, g);
        }
        ExprKind::Cases(v, cases, other) => {
            walk_expr(v, f, g);
            for c in cases {
                body(&c.body, f, g);
            }
            if let Some(b) = other {
                body(b, f, g);
            }
        }
        ExprKind::Record(_, fields) => {
            for (_, a) in fields {
                walk_expr(a, f, g);
            }
        }
        ExprKind::Map(entries) => {
            for (k, v) in entries {
                walk_expr(k, f, g);
                walk_expr(v, f, g);
            }
        }
        ExprKind::Invoke(callee, args) => {
            walk_expr(callee, f, g);
            for a in args {
                walk_expr(a, f, g);
            }
        }
        ExprKind::Method { args, .. } => {
            for a in args {
                walk_expr(a, f, g);
            }
        }
        ExprKind::Rewind(b) | ExprKind::Lambda { body: b, .. } => body(b, f, g),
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

pub fn walk(body: &[Stmt], f: &mut impl FnMut(&Expr), g: &mut impl FnMut(&Stmt)) {
    for s in body {
        g(s);
        match s {
            Stmt::Let { value, .. } => walk_expr(value, f, g),
            Stmt::Assign { target, value, .. } => {
                walk_expr(target, f, g);
                walk_expr(value, f, g);
            }
            Stmt::Expr(e) => walk_expr(e, f, g),
            Stmt::Unpack { targets, value, .. } => {
                for t in targets {
                    walk_expr(t, f, g);
                }
                walk_expr(value, f, g);
            }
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
            Stmt::With { opener, fail, body, .. } => {
                walk_expr(opener, f, g);
                if let Some(fail) = fail {
                    walk(fail, f, g);
                }
                walk(body, f, g);
            }
            Stmt::Return(Some(e), _) => walk_expr(e, f, g),
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }
}

fn constant_message(name: &str) -> String {
    format!("'{name}' is a $ constant and cannot change; change a copy of it")
}

/// The module in a full name: `shapes` for `shapes.unit`, nothing for `unit`.
fn module_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |s| s.0)
}

/// The constants among `known` that running `e`, written in `module`, can read: directly or
/// through the functions it calls.
pub fn const_reads(e: &Expr, module: &str, funcs: &[Func], known: &HashSet<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut called = HashSet::new();
    // Code still to look at, its module, and the names that are its own variables.
    let mut work = vec![(e.clone(), module.to_string(), HashSet::<String>::new())];
    while let Some((e, module, locals)) = work.pop() {
        // Names the code declares for itself hide constants.
        let mut locals = locals;
        let declared = RefCell::new(Vec::new());
        walk_expr(
            &e,
            &mut |x| match &x.kind {
                ExprKind::Lambda { params, .. } => declared.borrow_mut().extend(params.iter().map(|p| p.0.clone())),
                ExprKind::Each { var, .. } => declared.borrow_mut().push(var.clone()),
                ExprKind::Cases(_, cases, _) => {
                    for c in cases {
                        // On `T?` the arm's name is itself the variable.
                        declared.borrow_mut().extend(c.binds.iter().cloned().chain([c.name.clone()]));
                    }
                }
                _ => {}
            },
            &mut |s| match s {
                Stmt::For { place, var, .. } => declared.borrow_mut().extend(place.iter().chain([var]).cloned()),
                Stmt::Let { name, .. } | Stmt::With { var: name, .. } => declared.borrow_mut().push(name.clone()),
                Stmt::Unpack { targets, declare: true, .. } => {
                    for t in targets {
                        if let ExprKind::Var(n) = &t.kind {
                            declared.borrow_mut().push(n.clone());
                        }
                    }
                }
                _ => {}
            },
        );
        locals.extend(declared.into_inner());
        let mut calls = Vec::new();
        walk_expr(
            &e,
            &mut |x| match &x.kind {
                ExprKind::Var(n) if !locals.contains(n) => {
                    let own = format!("{module}.{n}");
                    if !module.is_empty() && known.contains(own.as_str()) {
                        out.push(own);
                    } else if known.contains(n.as_str()) {
                        out.push(n.clone());
                    }
                }
                ExprKind::Call(n, _) => calls.push(n.clone()),
                ExprKind::Method { full, .. } => calls.push(full.clone()),
                _ => {}
            },
            &mut |_| {},
        );
        for f in funcs.iter().filter(|f| !f.prelude && calls.contains(&f.name)) {
            if !called.insert(f.name.clone()) {
                continue;
            }
            let body = Expr::new(ExprKind::Rewind(f.body.clone()), 1, 1);
            work.push((body, f.module.clone(), f.params.iter().map(|p| p.0.clone()).collect()));
        }
    }
    out
}

/// Module constants in an order where each comes after the ones it is made from. Files may
/// import each other, so the order of the files says nothing.
fn order_consts(consts: Vec<Stmt>, funcs: &[Func]) -> Vec<Stmt> {
    fn visit(i: usize, consts: &[Stmt], funcs: &[Func], known: &HashSet<&str>, seen: &mut [bool], out: &mut Vec<Stmt>) {
        let Stmt::Let { name, value, .. } = &consts[i] else { return };
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        for read in const_reads(value, module_of(name), funcs, known) {
            if let Some(j) = consts.iter().position(|c| matches!(c, Stmt::Let { name, .. } if *name == read)) {
                visit(j, consts, funcs, known, seen, out);
            }
        }
        out.push(consts[i].clone());
    }
    let known: HashSet<&str> = consts.iter().filter_map(|c| if let Stmt::Let { name, .. } = c { Some(name.as_str()) } else { None }).collect();
    let mut seen = vec![false; consts.len()];
    let mut out = Vec::new();
    for i in 0..consts.len() {
        visit(i, &consts, funcs, &known, &mut seen, &mut out);
    }
    out
}

/// Builtins that only read: everything else that makes or changes data is listed by exclusion.
const SHAREABLE: &[&str] = &[
    "len", "get", "sum", "min", "max", "abs", "sqrt", "floor", "ceil", "round", "sin", "cos", "tan", "asin", "acos", "atan",
    "atan2", "exp", "log", "log2", "log10", "pow", "int", "float", "find", "contains", "starts_with", "ends_with", "ord", "__text_arm",
    "assert", "ushr", "udiv", "urem", "umulh", "mulh", "wadd", "wsub", "wmul", "ult", "ule", "bits", "frombits", "addr",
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
            ExprKind::List(_) | ExprKind::Map(_) | ExprKind::Record(..) | ExprKind::Rewind(_) | ExprKind::Each { .. } => found = true,
            ExprKind::Tuple(_) | ExprKind::Variant(..) | ExprKind::Try(_) => found = true,
            // What a closure does when called is not known here.
            ExprKind::Lambda { .. } | ExprKind::Invoke(..) | ExprKind::Method { .. } => found = true,
            ExprKind::Binary(BinOp::Add, ..) if x.ty.is_heap() => found = true,
            ExprKind::Call(n, _) if user.contains(n) => found |= bad.contains(n),
            ExprKind::Call(n, _) if !SHAREABLE.contains(&n.strip_prefix(BUILT_IN).unwrap_or(n)) => found = true,
            _ => {}
        },
        &mut |s| writes |= writes_memory(s),
    );
    found || writes
}

fn writes_memory(s: &Stmt) -> bool {
    let memory = |t: &Expr| !matches!(t.kind, ExprKind::Var(_));
    match s {
        // A text that grows with `+=` is a new one.
        Stmt::Assign { target, op, value, .. } => memory(target) || op.is_some() && value.ty.is_heap(),
        // It also builds the tuple it takes apart.
        Stmt::Unpack { .. } => true,
        _ => false,
    }
}

/// The same for statements.
pub fn body_unshareable(body: &[Stmt], user: &HashSet<String>, bad: &HashSet<String>) -> bool {
    let mut writes = false;
    let mut exprs = Vec::new();
    walk(body, &mut |e| exprs.push(e.clone()), &mut |s| writes |= writes_memory(s));
    writes || exprs.iter().any(|e| expr_unshareable(e, user, bad))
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
            // What nobody has read may do anything.
            if f.unread.is_some() || f.name.ends_with('!') || body_unshareable(&f.body, &user, &bad) {
                bad.insert(f.name.clone());
            }
        }
        if bad.len() == before {
            return bad;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function with `**` in it may run on several threads, also next to a `pow` of the program's own that may not.
    #[test]
    fn a_power_can_run_on_all_cores() {
        let text = "fn a(x: int) -> int { x ** 3 }\nfn b(x: int) -> int { x **= 3; x }\nfn pow(x: int) -> int { xs := [x]; xs[0] }\nfn c(x: int) -> int { pow(x) }\n";
        let mut prog = Program::default();
        crate::parse::parse(text, &mut prog, false, &[]).unwrap();
        let mut bad: Vec<String> = unshareable(&prog).into_iter().collect();
        bad.sort();
        assert_eq!(bad, ["c", "pow"]);
    }

    #[test]
    fn near_names_are_suggested_and_far_ones_are_not() {
        assert_eq!(distance("lenn", "len"), 1);
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(closest("lenn", ["len", "sum"]), Some("len"));
        assert_eq!(closest("totl", ["total", "x"]), Some("total"));
        // Too different, the same word, and the runtime's own names are never offered.
        assert_eq!(closest("banana", ["len", "sum"]), None);
        assert_eq!(closest("len", ["len"]), None);
        assert_eq!(closest("lenn", ["__len"]), None);
        // The nearest wins, then the shorter.
        assert_eq!(closest("sorr", ["sort", "sorry", "sore"]), Some("sore"));
    }

    #[test]
    fn plural_is_right_for_one() {
        assert_eq!((values(1), values(2)), ("1 value".to_string(), "2 values".to_string()));
    }
}
