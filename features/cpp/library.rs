//! Calls: the program's own functions, and the parts of the C and C++ libraries that have a meaning
//! in BackTape. Anything else is refused by name.

use crate::emit::{bare, peel, Node, F, MARK, STATE};
use crate::expr::{c_string, literal};
use crate::json::Value;
use crate::types::{self, Ty};
use std::collections::BTreeSet;

/// BackTape functions the translations call, one per blank-line-separated block.
const HELPERS: &str = include_str!("helpers.bt");

/// The chosen helpers and the ones they call.
pub fn helpers(chosen: &BTreeSet<&'static str>) -> String {
    let blocks: Vec<(&str, &str)> = HELPERS
        .split("\n\n")
        .filter_map(|b| Some((b.lines().find_map(|l| l.strip_prefix("fn "))?.split('(').next()?, b.trim())))
        .collect();
    let mut wanted: BTreeSet<&str> = chosen.iter().copied().collect();
    loop {
        let called: Vec<&str> = blocks
            .iter()
            .filter(|(name, _)| wanted.contains(name))
            .flat_map(|(_, body)| blocks.iter().filter(|(other, _)| body.contains(&format!("{other}("))).map(|(other, _)| *other))
            .filter(|other| !wanted.contains(other))
            .collect();
        if called.is_empty() {
            break;
        }
        wanted.extend(called);
    }
    blocks.iter().filter(|(name, _)| wanted.contains(name)).map(|(_, body)| *body).collect::<Vec<_>>().join("\n\n")
}

fn joined(parts: &[Part]) -> String {
    let each = |p: &Part| match p {
        Part::Text(t) => literal(t),
        Part::Value(v) => v.clone(),
    };
    parts.iter().map(each).collect::<Vec<_>>().join(" + ")
}

/// Pieces of one line of output, joined when written.
#[derive(Default)]
struct Out {
    parts: Vec<Part>,
}

enum Part {
    Text(String),
    Value(String),
}

impl Out {
    fn text(&mut self, s: &str) {
        match self.parts.last_mut() {
            Some(Part::Text(t)) => t.push_str(s),
            _ => self.parts.push(Part::Text(s.into())),
        }
    }

    fn value(&mut self, v: String) {
        self.parts.push(Part::Value(v));
    }
}

/// `-5.2lf` and the like.
#[derive(Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    zero: bool,
    alt: bool,
    width: usize,
    precision: Option<usize>,
}

impl F<'_> {
    fn emit_output(&mut self, out: &mut Out, to_error: bool) {
        if out.parts.is_empty() {
            return;
        }
        let mut parts = std::mem::take(&mut out.parts);
        let mut newline = false;
        if !to_error {
            if let Some(Part::Text(t)) = parts.last_mut() {
                if t.ends_with('\n') {
                    t.pop();
                    newline = true;
                    if t.is_empty() && parts.len() > 1 {
                        parts.pop();
                    }
                }
            }
        }
        let text = joined(&parts);
        self.effect = true;
        self.line(match (to_error, newline) {
            (true, _) => format!("write!(stderr, {text})"),
            (false, true) => format!("print!({text})"),
            (false, false) => format!("show!({text})"),
        });
    }

    pub fn helper(&mut self, name: &'static str, args: &[&str]) -> String {
        self.g.helpers.insert(name);
        format!("{name}({})", args.iter().map(|a| bare(a)).collect::<Vec<_>>().join(", "))
    }

    /// A value as the digits C prints for its type.
    fn integer_text(&mut self, v: String, ty: &Ty) -> String {
        match ty {
            Ty::Int(64, false) => self.helper("u64_text__", &[&v]),
            _ => format!("str({})", bare(&v)),
        }
    }

    /// Calls a function of the program's, filling in default arguments.
    fn user_call(&mut self, i: usize, object: Option<String>, args: &[&Value]) -> String {
        if self.g.fns[i].node.is_none() {
            let what = format!("a call to {}, which has no body here (translate the .c or .cpp that defines it)", self.g.fns[i].c_name);
            return self.error(what);
        }
        let params = self.g.fns[i].params.clone();
        let mut given: Vec<String> = object.into_iter().collect();
        for (n, param) in params.iter().enumerate() {
            let arg = args.get(n).copied().filter(|a| a.kind() != "CXXDefaultArgExpr");
            let v = match arg {
                Some(a) => {
                    let to = self.ty(param);
                    // An array and a single record are different things here, though both are `T *`.
                    if let Ty::Pointer(e) = &to {
                        if matches!(**e, Ty::Record(_)) && peel(a).kind() == "UnaryOperator" && peel(a).op() == "&" && subscripted(&self.g.fns[i].node, param.id()) {
                            self.error("passing one record where an array is indexed");
                        }
                        if matches!(**e, Ty::Record(_)) && a.get("castKind").str() == "ArrayToPointerDecay" && !subscripted(&self.g.fns[i].node, param.id()) {
                            self.error("passing an array where one record is used");
                        }
                    }
                    // A record passed by value is a copy, which Clang has marked in C and C++ alike.
                    self.value(a)
                }
                None => match param.children().first().copied() {
                    Some(default) => self.value(default),
                    None => self.error("an argument left out that has no default"),
                },
            };
            given.push(bare(&v).to_string());
        }
        self.calls.push(i);
        format!("{MARK}{i}{MARK}({STATE}{i}{STATE}{})", given.join(", "))
    }

    /// Any call. Empty when it was written as statements and has no value.
    pub fn call(&mut self, node: &Value, statement: bool) -> String {
        match node.kind() {
            "CXXMemberCallExpr" => self.member_call(node, statement),
            "CXXOperatorCallExpr" => self.operator_call(node, statement),
            _ => self.plain_call(node, statement),
        }
    }

    fn plain_call(&mut self, node: &Value, statement: bool) -> String {
        let children = node.children();
        let Some((callee, args)) = children.split_first() else { return self.error("a call of an unexpected shape") };
        let callee = peel(callee);
        if callee.kind() != "DeclRefExpr" {
            return self.error("a call through a pointer to a function");
        }
        let decl = callee.get("referencedDecl");
        if let Some(i) = self.g.funcs.get(decl.id()).copied() {
            return self.user_call(i, None, args);
        }
        let name = decl.name();
        let ty = self.ty(node);
        match (name, args.len()) {
            ("printf", _) | ("fprintf", _) => {
                if !statement {
                    return self.error("using the result of printf");
                }
                let (to_error, args) = match name {
                    "printf" => (false, args),
                    _ => match args.first().map(|a| stream_name(a)) {
                        Some("stderr") => (true, &args[1..]),
                        Some("stdout") => (false, &args[1..]),
                        _ => return self.error("fprintf to a file"),
                    },
                };
                self.printf(args, to_error);
                String::new()
            }
            ("puts", 1) => {
                let v = self.value(args[0]);
                self.effect = true;
                self.line(format!("print!({})", bare(&v)));
                String::new()
            }
            ("putchar", 1) => {
                let v = self.value(args[0]);
                self.effect = true;
                self.line(format!("show!(chr({}))", bare(&v)));
                String::new()
            }
            ("exit", 1) => {
                let v = self.value(args[0]);
                self.effect = true;
                self.line(format!("exit!({})", bare(&v)));
                String::new()
            }
            ("abs" | "labs" | "llabs" | "fabs", 1) => {
                let v = self.value(args[0]);
                match ty {
                    Ty::Int(32, true) => self.helper("fit_i32__", &[&format!("abs({})", bare(&v))]),
                    _ => format!("abs({})", bare(&v)),
                }
            }
            ("sqrt" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "exp" | "log" | "log2" | "log10" | "floor" | "ceil" | "round", 1) => {
                if ty != Ty::Float {
                    return self.error(format!("{name} on something other than double"));
                }
                let v = self.value(args[0]);
                format!("{name}({})", bare(&v))
            }
            ("pow" | "atan2", 2) => {
                let (a, b) = (self.value(args[0]), self.value(args[1]));
                format!("{name}({}, {})", bare(&a), bare(&b))
            }
            ("strlen", 1) => {
                let v = self.value(args[0]);
                format!("len({})", bare(&v))
            }
            ("strcpy" | "strcat" | "sprintf" | "snprintf", 2..) => self.text_call(name, args, statement),
            ("strcmp", 2) => {
                let (a, b) = (self.value(args[0]), self.value(args[1]));
                self.helper("strcmp__", &[&a, &b])
            }
            ("max" | "min", 2) => {
                let (a, b) = (self.value(args[0]), self.value(args[1]));
                format!("{name}({}, {})", bare(&a), bare(&b))
            }
            ("swap", 2) => {
                let ty = self.ty(args[0]);
                let (a, b) = (self.place(args[0]), self.place(args[1]));
                let old = self.fresh("old");
                let first = if ty.aggregate() { self.copy_of(&ty, &a) } else { a.clone() };
                self.line(format!("{old} := {first}"));
                let second = if ty.aggregate() { self.copy_of(&ty, &b) } else { b.clone() };
                self.put(&a, &second, &ty);
                self.put(&b, &old, &ty);
                String::new()
            }
            ("sort", 2 | 3) => {
                let Some(list) = self.whole(args[0], args[1]) else { return self.error("sorting part of an array") };
                match args.get(2) {
                    None => self.line(format!("sort({list})")),
                    Some(by) => {
                        let by = self.comparison(by);
                        self.line(format!("sort({list}, {by})"));
                    }
                }
                String::new()
            }
            ("reverse", 2) => {
                let Some(list) = self.whole(args[0], args[1]) else { return self.error("reversing part of an array") };
                let i = self.fresh("i");
                let old = self.fresh("old");
                self.line(format!(
                    "for {i} in 0..len({list}) / 2 {{\n{old} := {list}[{i}]\n{list}[{i}] = {list}[len({list}) - 1 - {i}]\n{list}[len({list}) - 1 - {i}] = {old}\n}}"
                ));
                String::new()
            }
            ("accumulate", 3) => {
                let Some(list) = self.whole(args[0], args[1]) else { return self.error("adding up part of an array") };
                let element = match self.iterated(args[0]) {
                    Some(t) => t,
                    None => return self.error("adding up something that is not a list"),
                };
                let start = self.value(args[2]);
                let total = self.fresh("total");
                let kind = self.bt(&ty);
                self.line(format!("{total}: {kind} := {}", bare(&start)));
                let x = self.fresh("x");
                let (before, sum) = self.apart(|f| {
                    // The sum is worked out in the wider of the two types, then cut back.
                    let add = if element == Ty::Float || ty == Ty::Float {
                        if element != ty {
                            return f.error("adding up numbers of two different kinds");
                        }
                        f.arithmetic("+", total.clone(), x.clone(), &ty)
                    } else {
                        let wide = match (&ty, &element) {
                            (Ty::Int(a, s), Ty::Int(b, t)) if a >= b => Ty::Int(*a, *s && (*t || a > b)),
                            (_, e) => e.clone(),
                        };
                        let sum = f.arithmetic("+", total.clone(), x.clone(), &wide);
                        f.convert(sum, &wide, &ty)
                    };
                    add
                });
                self.line(format!("for {x} in {list} {{\n{}{total} = {}\n}}", before.join("\n"), bare(&sum)));
                total
            }
            ("to_string", 1) => {
                let from = self.ty(args[0]);
                let v = self.value(args[0]);
                match from {
                    Ty::Float => {
                        let x = self.fresh("x");
                        self.line(format!("{x} := {}", bare(&v)));
                        format!("\"{{{x}:.6}}\"")
                    }
                    _ => self.integer_text(v, &from),
                }
            }
            ("move" | "forward", 1) => self.value(args[0]),
            // Lists are given back with the block that made them.
            ("free", 1) => String::new(),
            ("fclose", 1) => String::new(),
            ("malloc" | "calloc" | "realloc", _) => self.error(format!("{name}: memory managed by hand")),
            _ => self.error(format!("the library function {name}")),
        }
    }

    /// `v.begin(), v.end()` as `v`.
    fn whole(&mut self, begin: &Value, end: &Value) -> Option<String> {
        let (a, first) = iterator(begin)?;
        let (b, last) = iterator(end)?;
        if first != "begin" || last != "end" || a.kind() != "DeclRefExpr" && a.kind() != "MemberExpr" {
            return None;
        }
        let (a, b) = (self.value(a), self.value(b));
        (a == b).then_some(a)
    }

    fn iterated(&mut self, begin: &Value) -> Option<Ty> {
        let (object, _) = iterator(begin)?;
        self.ty(object).element().cloned()
    }

    /// The `<` that `sort` was given.
    fn comparison(&mut self, by: &Value) -> String {
        let mut inner = by;
        while matches!(inner.kind(), "ImplicitCastExpr" | "MaterializeTemporaryExpr" | "CXXBindTemporaryExpr" | "ExprWithCleanups") || (inner.kind() == "CXXConstructExpr" && inner.children().len() == 1) {
            inner = inner.child(0);
        }
        let written = inner.type_text();
        if let Some(of) = written.strip_prefix("greater<").or_else(|| written.strip_prefix("std::greater<")) {
            let element = self.g.resolve(of.trim_end_matches('>'));
            let kind = self.bt(&element);
            return format!("fn(a: {kind}, b: {kind}) -> bool {{ a > b }}");
        }
        match peel(inner).kind() {
            "LambdaExpr" => self.closure(peel(inner)),
            "DeclRefExpr" => {
                let decl = peel(inner).get("referencedDecl");
                if let Some(v) = self.vars.get(decl.id()) {
                    return v.text.clone();
                }
                match self.g.funcs.get(decl.id()).copied() {
                    Some(i) => {
                        // A function of the program's, wrapped since closures cannot name one that prints.
                        let params = self.g.fns[i].params.clone();
                        let Some(p) = params.first() else { return self.error("a comparison with no arguments") };
                        let ty = self.ty(p);
                        let kind = self.bt(&ty);
                        self.calls.push(i);
                        format!("fn(a: {kind}, b: {kind}) -> bool {{ {MARK}{i}{MARK}({STATE}{i}{STATE}a, b) }}")
                    }
                    None => self.error("this comparison for sort"),
                }
            }
            _ => self.error("this comparison for sort"),
        }
    }

    fn member_call(&mut self, node: &Value, statement: bool) -> String {
        let children = node.children();
        let Some((member, args)) = children.split_first() else { return self.error("a call of an unexpected shape") };
        if member.kind() != "MemberExpr" {
            return self.error("a call through a pointer to a member");
        }
        let object = peel(member.child(0));
        let id = member.get("referencedMemberDecl").str();
        if let Some(i) = self.g.funcs.get(id).copied() {
            let object = self.value(object);
            return self.user_call(i, Some(object), args);
        }
        let name = member.name();
        let ty = self.ty(object);
        let ty = match ty {
            Ty::Pointer(t) => *t,
            t => t,
        };
        // `operator int()` and the like on a library type.
        match (&ty, name, args.len()) {
            (Ty::Str, "size" | "length", 0) | (Ty::List(_) | Ty::Array(..) | Ty::Map(..), "size", 0) => {
                let v = self.value(object);
                format!("len({v})")
            }
            (Ty::Str | Ty::List(_) | Ty::Array(..) | Ty::Map(..), "empty", 0) => {
                let v = self.value(object);
                format!("(len({v}) == 0)")
            }
            (Ty::Str, "c_str" | "data", 0) => self.value(object),
            (Ty::Str, "substr", 1 | 2) => {
                let s = self.value(object);
                let from = self.value(args[0]);
                let count = args.get(1).filter(|a| a.kind() != "CXXDefaultArgExpr").map(|a| self.value(a));
                let count = count.unwrap_or_else(|| "-1".into());
                self.helper("substr__", &[&s, &from, &count])
            }
            (Ty::Str, "find", 1 | 2) if args.get(1).is_none_or(|a| a.kind() == "CXXDefaultArgExpr") => {
                let s = self.value(object);
                let what = self.value(args[0]);
                let what = if self.ty(args[0]).is_int() { format!("chr({what})") } else { what };
                format!("find({s}, {})", bare(&what))
            }
            (Ty::Str, "push_back" | "append", 1) => {
                let c = self.value(args[0]);
                let c = if self.ty(args[0]).is_int() { format!("chr({})", bare(&c)) } else { c };
                let s = self.place(object);
                self.line(format!("{s} = {s} + {c}"));
                String::new()
            }
            (Ty::Str, "pop_back", 0) => {
                let s = self.place(object);
                self.line(format!("{s} = slice({s}, 0, len({s}) - 1)"));
                String::new()
            }
            (Ty::Str, "clear", 0) => {
                let s = self.place(object);
                self.line(format!("{s} = \"\""));
                String::new()
            }
            (Ty::Str, "at", 1) => {
                let s = self.value(object);
                let i = self.value(args[0]);
                format!("{s}[{}]", bare(&i))
            }
            (Ty::Str | Ty::List(_) | Ty::Array(..), "front", 0) => format!("{}[0]", self.value(object)),
            (Ty::Str | Ty::List(_) | Ty::Array(..), "back", 0) => {
                let v = self.value(object);
                format!("{v}[len({v}) - 1]")
            }
            (Ty::List(_) | Ty::Array(..), "at", 1) => {
                let v = self.value(object);
                let i = self.value(args[0]);
                format!("{v}[{}]", bare(&i))
            }
            (Ty::List(element), "push_back", 1) => {
                let element = (**element).clone();
                let v = self.value(object);
                let item = self.value(args[0]);
                // `push_back(const T &)` takes a copy of what it is shown.
                let item = if element.aggregate() && args[0].get("valueCategory").str() == "lvalue" { self.copy_of(&element, &item) } else { item };
                self.line(format!("{v}.push({})", bare(&item)));
                String::new()
            }
            (Ty::List(element), "emplace_back", _) => {
                let element = (**element).clone();
                let v = self.value(object);
                let item = self.emplaced(&element, args);
                self.line(format!("{v}.push({})", bare(&item)));
                String::new()
            }
            (Ty::List(_), "pop_back", 0) => {
                let v = self.value(object);
                let unused = self.fresh("unused");
                self.line(format!("{unused} := pop({v})"));
                String::new()
            }
            (Ty::List(_), "clear", 0) => {
                let v = self.value(object);
                let unused = self.fresh("unused");
                self.line(format!("while len({v}) > 0 {{\n{unused} := pop({v})\n}}"));
                String::new()
            }
            (Ty::List(element), "resize", 1 | 2) => {
                let element = (**element).clone();
                let v = self.value(object);
                let size = self.value(args[0]);
                let n = self.fresh("size");
                self.line(format!("{n} := {}", bare(&size)));
                let fill = args.get(1).filter(|a| a.kind() != "CXXDefaultArgExpr");
                let (before, one) = self.apart(|f| match fill {
                    Some(a) => {
                        let x = f.value(a);
                        if element.aggregate() { f.copy_of(&element, &x) } else { x }
                    }
                    None => f.zero(&element),
                });
                let unused = self.fresh("unused");
                self.line(format!("while len({v}) > {n} {{\n{unused} := pop({v})\n}}\nwhile len({v}) < {n} {{\n{}{v}.push({})\n}}", before.join("\n"), bare(&one)));
                String::new()
            }
            (Ty::List(_), "reserve" | "shrink_to_fit", _) => String::new(),
            (Ty::Map(..), "count" | "contains", 1) => {
                let m = self.value(object);
                let k = self.value(args[0]);
                match name {
                    "contains" => format!("contains({m}, {})", bare(&k)),
                    _ => format!("(if contains({m}, {}) {{ 1 }} else {{ 0 }})", bare(&k)),
                }
            }
            (Ty::Map(..), "at", 1) => {
                let m = self.value(object);
                let k = self.value(args[0]);
                format!("{m}[{}]", bare(&k))
            }
            (Ty::Map(..), "erase", 1) if self.ty(args[0]) != Ty::Str || !args[0].type_text().contains("iterator") => {
                if !statement {
                    return self.error("using the result of erase");
                }
                let m = self.value(object);
                let k = self.value(args[0]);
                self.line(format!("if contains({m}, {}) {{\nremove({m}, {})\n}}", bare(&k), bare(&k)));
                String::new()
            }
            (Ty::Map(..), "clear", 0) => {
                let m = self.value(object);
                let k = self.fresh("key");
                self.line(format!("for {k} in keys({m}) {{\nremove({m}, {k})\n}}"));
                String::new()
            }
            _ => {
                let what = format!("the library method {name}");
                self.error(what)
            }
        }
    }

    /// The element `emplace_back(args...)` builds.
    fn emplaced(&mut self, element: &Ty, args: &[&Value]) -> String {
        if let [one] = args {
            if self.ty(one) == *element {
                let v = self.value(one);
                return if element.aggregate() && one.get("valueCategory").str() == "lvalue" { self.copy_of(element, &v) } else { v };
            }
        }
        match element {
            Ty::Record(r) => {
                let ctors = self.g.records.get(r).map(|r| r.ctors.clone()).unwrap_or_default();
                let fits: Vec<usize> = ctors.iter().map(|c| c.1).filter(|i| self.g.fns[*i].params.len() == args.len()).collect();
                match fits[..] {
                    [i] => self.user_call(i, None, args),
                    [] if ctors.is_empty() => {
                        let fields = self.g.records.get(r).map(|r| r.fields.clone()).unwrap_or_default();
                        if fields.len() != args.len() {
                            return self.error("emplace_back with these arguments");
                        }
                        let mut parts = Vec::new();
                        for (field, a) in fields.iter().zip(args) {
                            let v = self.value(a);
                            parts.push(format!("{}: {}", field.name, bare(&v)));
                        }
                        format!("{r} {{ {} }}", parts.join(", "))
                    }
                    _ => self.error("emplace_back where more than one constructor could be meant"),
                }
            }
            Ty::Float | Ty::Int(..) if args.len() == 1 => self.value(args[0]),
            _ => self.error("emplace_back with these arguments"),
        }
    }

    fn operator_call(&mut self, node: &Value, statement: bool) -> String {
        let children = node.children();
        let Some((callee, args)) = children.split_first() else { return self.error("a call of an unexpected shape") };
        let decl = peel(callee).get("referencedDecl");
        let op = decl.name();
        if let Some(i) = self.g.funcs.get(decl.id()).copied() {
            return if self.g.fns[i].record.is_some() {
                match args.split_first() {
                    Some((object, rest)) => {
                        let object = self.value(object);
                        self.user_call(i, Some(object), rest)
                    }
                    None => self.error("an operator with no object"),
                }
            } else {
                self.user_call(i, None, args)
            };
        }
        let Some(first) = args.first().copied() else { return self.error("an operator with no operands") };
        let ty = self.ty(first);
        match (op, args.len()) {
            ("operator()", _) => {
                // A lambda, kept in a variable.
                let f = self.value(first);
                let mut given = Vec::new();
                for a in &args[1..] {
                    let v = self.value(a);
                    given.push(bare(&v).to_string());
                }
                format!("{f}({})", given.join(", "))
            }
            ("operator<<", 2) if ty == Ty::Stream => {
                if !statement {
                    return self.error("using a stream as a value");
                }
                self.stream(node);
                String::new()
            }
            ("operator[]", 2) => match ty {
                Ty::Map(..) => self.indexed(first, args[1]),
                Ty::List(_) | Ty::Array(..) | Ty::Str => {
                    let base = self.value(first);
                    let index = self.value(args[1]);
                    format!("{base}[{}]", bare(&index))
                }
                _ => self.error("indexing this"),
            },
            ("operator=", 2) => self.assign(first, args[1]),
            ("operator+=", 2) if ty == Ty::Str => {
                let v = self.value(args[1]);
                let v = if self.ty(args[1]).is_int() { format!("chr({})", bare(&v)) } else { v };
                let s = self.place(first);
                self.line(format!("{s} = {s} + {v}"));
                if statement { String::new() } else { s }
            }
            ("operator+", 2) => {
                let second = self.ty(args[1]);
                if ty != Ty::Str && second != Ty::Str {
                    return self.error("adding these");
                }
                let a = self.value(first);
                let a = if ty.is_int() { format!("chr({})", bare(&a)) } else { a };
                let b = self.value(args[1]);
                let b = if second.is_int() { format!("chr({})", bare(&b)) } else { b };
                format!("({a} + {b})")
            }
            ("operator==" | "operator!=", 2) => {
                // `m.find(k) != m.end()` asks whether the key is there.
                if let (Some((m, key)), Some((n, "end"))) = (found(first), iterator(args[1])) {
                    let (m, n) = (self.value(m), self.value(n));
                    if m != n {
                        return self.error("comparing iterators of two containers");
                    }
                    let key = self.value(key);
                    let there = format!("contains({m}, {})", bare(&key));
                    return if op == "operator!=" { there } else { format!("(not {there})") };
                }
                self.compare(&op[8..], first, args[1])
            }
            ("operator<" | "operator>" | "operator<=" | "operator>=", 2) => self.compare(&op[8..], first, args[1]),
            _ => {
                let what = format!("{op} from the library");
                self.error(what)
            }
        }
    }

    fn compare(&mut self, op: &str, a: &Value, b: &Value) -> String {
        if self.ty(a) != Ty::Str && self.ty(b) != Ty::Str {
            return self.error("comparing these");
        }
        let (a, b) = (self.value(a), self.value(b));
        format!("({a} {op} {b})")
    }

    /// `std::cout << a << b`: the operands from left to right.
    fn stream(&mut self, node: &Value) {
        let mut operands = Vec::new();
        let mut at = node;
        // Walk down the left side of the chain to the stream itself.
        let to_error = loop {
            let inner = peel(at);
            if inner.kind() == "CXXOperatorCallExpr" && peel(inner.child(0)).get("referencedDecl").name() == "operator<<" {
                operands.push(inner.child(2));
                at = inner.child(1);
                continue;
            }
            match stream_name(inner) {
                "cout" => break false,
                "cerr" | "clog" => break true,
                _ => {
                    self.error("output to a stream other than cout and cerr");
                    return;
                }
            }
        };
        let mut out = Out::default();
        for operand in operands.into_iter().rev() {
            self.at_node(operand);
            let plain = peel(operand);
            match plain.get("referencedDecl").name() {
                "endl" => {
                    out.text("\n");
                    continue;
                }
                "fixed" | "scientific" | "hex" | "oct" | "boolalpha" | "left" | "right" => {
                    let what = format!("the stream setting {}", plain.get("referencedDecl").name());
                    self.error(what);
                    continue;
                }
                _ => {}
            }
            if plain.kind() == "StringLiteral" {
                match c_string(plain.get("value").str()) {
                    Some(s) => out.text(&s),
                    None => {
                        self.error("a string literal that is not text");
                    }
                }
                continue;
            }
            // What is already gathered comes out before anything the operand prints itself.
            if calls_something(operand) {
                self.emit_output(&mut out, to_error);
            }
            let ty = self.ty(operand);
            let v = self.value(operand);
            let shown = match ty {
                Ty::Str => v,
                Ty::Int(8, _) => format!("chr({})", bare(&v)),
                Ty::Bool => format!("(if {v} {{ \"1\" }} else {{ \"0\" }})"),
                Ty::Int(..) => self.integer_text(v, &ty),
                Ty::Float => self.helper("fmt_g__", &[&v, "6"]),
                _ => self.error("printing this type"),
            };
            out.value(shown);
        }
        self.emit_output(&mut out, to_error);
    }

    fn printf(&mut self, args: &[&Value], to_error: bool) {
        let Some((format, rest)) = args.split_first() else { return };
        let mut out = self.formatted(format, rest);
        self.emit_output(&mut out, to_error);
    }

    /// The same text as an expression, for `sprintf`.
    pub fn formatted_text(&mut self, format: &Value, args: &[&Value]) -> String {
        let parts = self.formatted(format, args).parts;
        if parts.is_empty() {
            return "\"\"".into();
        }
        joined(&parts)
    }

    fn formatted(&mut self, format: &Value, args: &[&Value]) -> Out {
        let Some(format) = Some(peel(format)).filter(|a| a.kind() == "StringLiteral").and_then(|a| c_string(a.get("value").str())) else {
            self.error("a printf format that is not written in place");
            return Out::default();
        };
        let mut rest = args.iter().copied();
        let mut out = Out::default();
        let mut chars = format.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.text(c.encode_utf8(&mut [0; 4]));
                continue;
            }
            let mut spec = Spec::default();
            while let Some(flag) = chars.peek().copied().filter(|c| "-+ 0#".contains(*c)) {
                chars.next();
                match flag {
                    '-' => spec.left = true,
                    '+' => spec.plus = true,
                    ' ' => spec.space = true,
                    '0' => spec.zero = true,
                    _ => spec.alt = true,
                }
            }
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                chars.next();
                spec.width = spec.width * 10 + d as usize;
            }
            if chars.peek() == Some(&'.') {
                chars.next();
                let mut p = 0;
                while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                    chars.next();
                    p = p * 10 + d as usize;
                }
                spec.precision = Some(p);
            }
            while chars.peek().is_some_and(|c| "hlLzjt".contains(*c)) {
                chars.next();
            }
            let Some(kind) = chars.next() else { break };
            if kind == '%' {
                out.text("%");
                continue;
            }
            if kind == '*' {
                self.error("a printf width given as an argument");
                return out;
            }
            let Some(arg) = rest.next() else {
                self.error("a printf format with too few arguments");
                return out;
            };
            self.at_node(arg);
            if calls_something(arg) && !out.parts.is_empty() {
                // All the arguments are worked out before any of the text is printed.
                self.effect = true;
            }
            let ty = self.ty(arg);
            let v = self.value(arg);
            let text = self.converted(kind, &spec, v, &ty);
            out.value(text);
        }
        out
    }

    /// One `%` conversion.
    fn converted(&mut self, kind: char, spec: &Spec, v: String, ty: &Ty) -> String {
        // How many characters at the front a zero fill goes after.
        let mut prefix = 0;
        let number = matches!(kind, 'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'f' | 'F' | 'g');
        if spec.precision.is_some() && matches!(kind, 'd' | 'i' | 'u' | 'x' | 'X' | 'o') {
            return self.error("a precision on a whole number in printf");
        }
        let mut text = match kind {
            'd' | 'i' | 'u' => self.integer_text(v.clone(), ty),
            'x' | 'X' | 'o' => {
                let bits = match ty {
                    Ty::Int(b, _) if *b < 64 => (*b).max(32),
                    _ => 64,
                };
                let low = if bits < 64 { format!("({v} & {})", (1i64 << bits) - 1) } else { v.clone() };
                let digit_bits = if kind == 'o' { "3" } else { "4" };
                let digits = self.helper("radix__", &[&low, digit_bits, if kind == 'X' { "true" } else { "false" }]);
                if spec.alt {
                    let lead = match kind {
                        'x' => "0x",
                        'X' => "0X",
                        _ => "0",
                    };
                    prefix = lead.len();
                    format!("\"{lead}\" + {digits}")
                } else {
                    digits
                }
            }
            'f' | 'F' => {
                if *ty != Ty::Float {
                    return self.error("%f on something other than a floating point number");
                }
                let x = self.fresh("x");
                self.line(format!("{x} := {}", bare(&v)));
                format!("\"{{{x}:.{}}}\"", spec.precision.unwrap_or(6))
            }
            'g' => self.helper("fmt_g__", &[&v, &spec.precision.unwrap_or(6).to_string()]),
            'c' => format!("chr({})", bare(&v)),
            's' => {
                if *ty != Ty::Str {
                    return self.error("%s on something other than a string");
                }
                match spec.precision {
                    Some(p) => format!("slice({v}, 0, min(len({v}), {p}))"),
                    None => v.clone(),
                }
            }
            other => return self.error(format!("the printf conversion %{other}")),
        };
        if number && (spec.plus || spec.space) && matches!(kind, 'd' | 'i' | 'f' | 'F' | 'g') {
            let sign = if spec.plus { "\"+\"" } else { "\" \"" };
            let s = self.fresh("text");
            self.line(format!("{s} := {text}"));
            self.line(format!("if len({s}) > 0 and {s}[0] != 45 {{\n{s} = {sign} + {s}\n}}"));
            text = s;
            prefix = 1;
        }
        if spec.width > 0 {
            let width = spec.width.to_string();
            text = if spec.zero && number && !spec.left {
                self.helper("zeros__", &[&text, &width, &prefix.to_string()])
            } else {
                self.helper("pad__", &[&text, &width, if spec.left { "true" } else { "false" }])
            };
        }
        text
    }

    /// `T v(...)`, and the copies and moves C++ writes as constructors.
    pub fn construct(&mut self, node: &Value) -> String {
        let ty = self.ty(node);
        let args: Vec<&Value> = node.children().into_iter().filter(|a| a.kind() != "CXXDefaultArgExpr").collect();
        // Copying or moving the same type: a copy only of something that stays where it is.
        if let [one] = args[..] {
            let from = self.ty(one);
            if from == ty || (node.flag("elidable")) {
                let v = self.value(one);
                return if ty.aggregate() && !node.flag("elidable") && one.get("valueCategory").str() == "lvalue" { self.copy_of(&ty, &v) } else { v };
            }
        }
        match &ty {
            Ty::Record(r) => {
                let signature = node.get("ctorType").get("qualType").str().to_string();
                let ctors = self.g.records.get(r).map(|r| r.ctors.clone()).unwrap_or_default();
                let all: Vec<&Value> = node.children();
                match ctors.iter().find(|c| c.0 == signature) {
                    Some((_, i)) => self.user_call(*i, None, &all),
                    None if args.is_empty() => self.zero(&ty),
                    None => self.error("a constructor this translator did not read"),
                }
            }
            Ty::Str => match args[..] {
                [] => "\"\"".into(),
                [one] if self.ty(one) == Ty::Str => self.value(one),
                [n, c] if self.ty(c).is_int() => {
                    let (n, c) = (self.value(n), self.value(c));
                    format!("repeat(chr({}), {})", bare(&c), bare(&n))
                }
                _ => self.error("building a string this way"),
            },
            Ty::List(element) => {
                let element = (**element).clone();
                match args[..] {
                    [] => self.zero(&ty),
                    [one] if peel(one).kind() == "CXXStdInitializerListExpr" || one.kind() == "CXXStdInitializerListExpr" => self.value(one),
                    [n] if self.ty(n).is_int() => {
                        let n = self.value(n);
                        let z = self.zero(&element);
                        let i = self.fresh("i");
                        format!("each {i} in 0..{} -> {z}", bare(&n))
                    }
                    [n, fill] if self.ty(n).is_int() && self.ty(fill) == element => {
                        let n = self.value(n);
                        let filler = self.value(fill);
                        let one = self.fresh("filler");
                        self.line(format!("{one} := {}", bare(&filler)));
                        let each = if element.aggregate() { self.copy_of(&element, &one) } else { one };
                        let i = self.fresh("i");
                        format!("each {i} in 0..{} -> {each}", bare(&n))
                    }
                    [first, last] => match self.whole(first, last) {
                        Some(list) => self.copy_of(&ty, &list),
                        None => self.error("building a vector from part of another"),
                    },
                    _ => self.error("building a vector this way"),
                }
            }
            Ty::Map(..) if args.is_empty() => self.zero(&ty),
            Ty::Array(..) if args.is_empty() => self.zero(&ty),
            _ => match args[..] {
                // A closure being copied into its variable.
                [one] => self.value(one),
                _ => {
                    let written = node.type_text().to_string();
                    let what = match types::parse(&written, &|_| None) {
                        Ty::Unknown(name) => format!("building a {name}"),
                        _ => format!("building a value of type {written}"),
                    };
                    self.error(what)
                }
            },
        }
    }
}

fn subscripted(function: &Option<Value>, id: &str) -> bool {
    fn in_node(node: &Value, id: &str) -> bool {
        (node.kind() == "ArraySubscriptExpr" && peel(node.child(0)).get("referencedDecl").id() == id) || node.children().iter().any(|c| in_node(c, id))
    }
    function.as_ref().is_some_and(|f| in_node(f, id))
}

/// `cout`, `stderr` and the other streams, however the headers spell them.
fn stream_name(node: &Value) -> &str {
    let node = peel(node);
    if node.kind() == "UnaryOperator" || node.kind() == "CallExpr" {
        return stream_name(node.child(0));
    }
    match node.get("referencedDecl").name() {
        "__stderrp" | "stderr" | "__acrt_iob_func" => "stderr",
        "__stdoutp" | "stdout" => "stdout",
        other => other,
    }
}

/// `object.begin()` or `object.end()`, past what wraps it.
fn iterator(node: &Value) -> Option<(&Value, &str)> {
    let mut at = node;
    loop {
        match at.kind() {
            "CXXMemberCallExpr" => {
                let member = at.child(0);
                let name = member.name();
                return matches!(name, "begin" | "end" | "cbegin" | "cend").then(|| (peel(member.child(0)), name.trim_start_matches('c')));
            }
            "ImplicitCastExpr" | "MaterializeTemporaryExpr" | "CXXBindTemporaryExpr" | "ExprWithCleanups" => at = at.children().first().copied()?,
            "CXXConstructExpr" if at.children().len() == 1 => at = at.children()[0],
            _ => return None,
        }
    }
}

/// `m.find(k)`.
fn found(node: &Value) -> Option<(&Value, &Value)> {
    let mut at = node;
    loop {
        match at.kind() {
            "CXXMemberCallExpr" => {
                let member = at.child(0);
                if member.name() != "find" {
                    return None;
                }
                return Some((peel(member.child(0)), at.children().get(1).copied()?));
            }
            "ImplicitCastExpr" | "MaterializeTemporaryExpr" | "CXXBindTemporaryExpr" | "ExprWithCleanups" => at = at.children().first().copied()?,
            "CXXConstructExpr" if at.children().len() == 1 => at = at.children()[0],
            _ => return None,
        }
    }
}

fn calls_something(node: &Value) -> bool {
    (node.kind() == "CallExpr" || node.kind() == "CXXMemberCallExpr") || node.children().iter().any(|c| calls_something(c))
}
