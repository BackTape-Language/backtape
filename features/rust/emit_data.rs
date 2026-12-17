//! Types in BackTape, and the values, places and operators made from them.

use super::*;

impl<'p> Emitter<'p> {
    pub fn fieldless(&self, adt: usize) -> bool {
        matches!(&self.prog.adts[adt].body, AdtBody::Enum(vs) if vs.iter().all(|v| matches!(v.fields, Fields::Unit)))
    }

    pub fn is_aggregate(&self, t: &Ty) -> bool {
        match t {
            Ty::Vec(_) | Ty::Map(..) | Ty::Set(..) | Ty::Tuple(_) | Ty::Result(..) => true,
            Ty::Adt(id, _) => !self.fieldless(*id),
            Ty::Option(t) => self.is_aggregate(t),
            _ => false,
        }
    }

    /// A short word for a type, used in the names of generated types and helpers.
    pub fn mangle(&mut self, t: &Ty) -> String {
        match t {
            Ty::Int(k) => k.name().to_string(),
            Ty::Float => "f64".into(),
            Ty::Bool => "bool".into(),
            Ty::Char => "char".into(),
            Ty::Str => "str".into(),
            Ty::Ordering => "ord".into(),
            Ty::Unit | Ty::Never => "unit".into(),
            Ty::Vec(t) => format!("list_{}", self.mangle(t)),
            Ty::Option(t) => format!("opt_{}", self.mangle(t)),
            Ty::Set(t, _) => format!("set_{}", self.mangle(t)),
            Ty::Map(k, v, _) => format!("map_{}_{}", self.mangle(k), self.mangle(v)),
            Ty::Tuple(_) | Ty::Result(..) | Ty::Adt(..) => {
                let n = self.bt_type(t, 0);
                if n == "int" { self.prog.adts[match t {
                    Ty::Adt(id, _) => *id,
                    _ => 0,
                }]
                .name
                .clone() } else { n }
            }
            Ty::Fn(a, r) => {
                let a: Vec<String> = a.iter().map(|t| self.mangle(t)).collect();
                format!("fn_{}_{}", a.join("_"), self.mangle(r))
            }
            _ => "value".into(),
        }
    }

    fn key_type(&mut self, k: &Ty, line: u32) -> &'static str {
        match k {
            Ty::Int(_) => "int",
            Ty::Str | Ty::Char => "str",
            Ty::Adt(id, _) if self.fieldless(*id) => "int",
            _ => {
                self.error(line, "a map or set keyed by something other than a number, text or a plain enum");
                "int"
            }
        }
    }

    /// The type of a field that may be absent.
    fn optional(&mut self, t: &Ty, line: u32) -> String {
        match t {
            Ty::Option(_) => {
                self.error(line, "an Option inside an Option, a Result or an enum variant");
                "int?".into()
            }
            Ty::Unit => "int?".into(),
            _ => format!("{}?", self.bt_type(t, line)),
        }
    }

    pub fn bt_type(&mut self, t: &Ty, line: u32) -> String {
        match t {
            Ty::Int(_) | Ty::Ordering => "int".into(),
            Ty::Float => "float".into(),
            Ty::Bool => "bool".into(),
            Ty::Char | Ty::Str | Ty::File => "str".into(),
            Ty::Unit | Ty::Never => "int".into(),
            Ty::Vec(t) => format!("[{}]", self.bt_type(t, line)),
            Ty::Option(t) => self.optional(t, line),
            Ty::Map(k, v, _) => {
                let k = self.key_type(k, line);
                format!("{{{k}: {}}}", self.bt_type(v, line))
            }
            Ty::Set(k, _) => format!("{{{}: int}}", self.key_type(k, line)),
            Ty::Fn(a, r) => {
                let a: Vec<String> = a.iter().map(|t| self.bt_type(t, line)).collect();
                if **r == Ty::Unit { format!("fn({})", a.join(", ")) } else { format!("fn({}) -> {}", a.join(", "), self.bt_type(r, line)) }
            }
            Ty::Adt(id, _) if self.fieldless(*id) => "int".into(),
            Ty::Tuple(_) | Ty::Result(..) | Ty::Adt(..) => self.declared(t, line),
            _ => {
                self.error(line, "a value of a type this translator cannot write (an iterator or range kept as a value)");
                "int".into()
            }
        }
    }

    /// The record type for a tuple, Result, struct or enum, declaring it the first time.
    fn declared(&mut self, t: &Ty, line: u32) -> String {
        if let Some(n) = self.type_names.get(t) {
            return n.clone();
        }
        let base = match t {
            Ty::Tuple(ts) => format!("Pair_{}", ts.iter().map(|t| self.mangle(t)).collect::<Vec<_>>().join("_")),
            Ty::Result(a, b) => format!("Result_{}_{}", self.mangle(a), self.mangle(b)),
            Ty::Adt(id, args) => {
                let mut n = self.prog.adts[*id].name.clone();
                for a in args {
                    n.push('_');
                    n.push_str(&self.mangle(a));
                }
                n
            }
            _ => unreachable!(),
        };
        let name = self.unique(&base);
        self.type_names.insert(t.clone(), name.clone());
        let fields: Vec<String> = match t {
            Ty::Tuple(ts) => ts
                .iter()
                .enumerate()
                .map(|(i, t)| format!("f{i}: {}", self.bt_type(t, line)))
                .collect(),
            Ty::Result(a, b) => vec!["ok: bool".into(), format!("v: {}", self.optional(a, line)), format!("e: {}", self.optional(b, line))],
            Ty::Adt(id, args) => {
                let adt_line = self.prog.adts[*id].line;
                match &self.prog.adts[*id].body {
                    AdtBody::Struct(_) => {
                        let fs = self.fields_of(*id, None, args);
                        fs.iter().map(|(n, t)| format!("{n}: {}", self.bt_type(t, adt_line))).collect()
                    }
                    AdtBody::Enum(vs) => {
                        let count = vs.len();
                        let mut out = vec!["tag: int".to_string()];
                        for i in 0..count {
                            for (n, t) in self.fields_of(*id, Some(i), args) {
                                out.push(format!("v{i}_{n}: {}", self.optional(&t, adt_line)));
                            }
                        }
                        out
                    }
                }
            }
            _ => unreachable!(),
        };
        let fields = if fields.is_empty() { "nothing: int".to_string() } else { fields.join(", ") };
        self.types.push(format!("type {name} {{ {fields} }}"));
        name
    }

    /// The names and types of the fields of a struct or of one variant.
    pub fn fields_of(&mut self, adt: usize, variant: Option<usize>, args: &[Ty]) -> Vec<(String, Ty)> {
        let prog = self.prog;
        let a = &prog.adts[adt];
        let fields = match (&a.body, variant) {
            (AdtBody::Struct(f), None) => f,
            (AdtBody::Enum(vs), Some(i)) => &vs[i].fields,
            _ => return vec![],
        };
        let env: HashMap<String, Ty> = a.generics.iter().cloned().zip(args.iter().cloned()).collect();
        let list: Vec<(String, &Type)> = match fields {
            Fields::Unit => vec![],
            Fields::Tuple(ts) => ts.iter().enumerate().map(|(i, t)| (format!("f{i}"), t)).collect(),
            Fields::Named(fs) => fs.iter().map(|(n, t)| (field_name(n), t)).collect(),
        };
        let mut inf = Infer::default();
        list.into_iter()
            .map(|(n, t)| {
                let t = check::lower_type(prog, &mut inf, a.module, &env, None, None, t).unwrap_or_else(|(l, w)| {
                    self.errors.push((l, w));
                    Ty::Unit
                });
                (n, inf.finish(&t))
            })
            .collect()
    }

    /// A value of the type to start a variable with.
    pub fn zero(&mut self, t: &Ty, line: u32) -> String {
        match t {
            Ty::Int(_) | Ty::Ordering | Ty::Unit | Ty::Never => "0".into(),
            Ty::Float => "0.0".into(),
            Ty::Bool => "false".into(),
            Ty::Char | Ty::Str => "\"\"".into(),
            Ty::Vec(_) => "[]".into(),
            Ty::Map(..) | Ty::Set(..) => "{}".into(),
            Ty::Option(_) => "none".into(),
            Ty::Adt(id, _) if self.fieldless(*id) => "0".into(),
            Ty::Tuple(ts) => {
                let n = self.bt_type(t, line);
                let fs: Vec<String> = ts.iter().enumerate().map(|(i, t)| format!("f{i}: {}", self.zero(t, line))).collect();
                format!("{n} {{ {} }}", fs.join(", "))
            }
            Ty::Result(..) => format!("{} {{ ok: false, v: none, e: none }}", self.bt_type(t, line)),
            Ty::Adt(id, args) => match &self.prog.adts[*id].body {
                AdtBody::Struct(_) => {
                    let n = self.bt_type(t, line);
                    let fs = self.fields_of(*id, None, args);
                    if fs.is_empty() {
                        return format!("{n} {{ nothing: 0 }}");
                    }
                    let fs: Vec<String> = fs.iter().map(|(f, t)| format!("{f}: {}", self.zero(t, line))).collect();
                    format!("{n} {{ {} }}", fs.join(", "))
                }
                AdtBody::Enum(_) => {
                    let n = self.bt_type(t, line);
                    format!("{n} {{ {} }}", self.variant_fields(*id, args, 0, &[]).join(", "))
                }
            },
            _ => {
                self.error(line, "a variable of a closure or iterator type declared before it has a value");
                "0".into()
            }
        }
    }

    /// The fields of an enum value of variant `idx` with these payloads.
    pub fn variant_fields(&mut self, adt: usize, args: &[Ty], idx: usize, values: &[String]) -> Vec<String> {
        let count = match &self.prog.adts[adt].body {
            AdtBody::Enum(vs) => vs.len(),
            _ => 0,
        };
        let mut out = vec![format!("tag: {idx}")];
        for i in 0..count {
            for (k, (n, _)) in self.fields_of(adt, Some(i), args).into_iter().enumerate() {
                let v = if i == idx { values.get(k).cloned().unwrap_or_else(|| "none".into()) } else { "none".into() };
                out.push(format!("v{i}_{n}: {v}"));
            }
        }
        out
    }

    pub fn field(&mut self, at: &Ty, v: &str, name: &str, _line: u32) -> String {
        match at {
            Ty::Tuple(_) => format!("{v}.f{name}"),
            _ => {
                if name.chars().all(|c| c.is_ascii_digit()) {
                    format!("{v}.f{name}")
                } else {
                    format!("{v}.{}", field_name(name))
                }
            }
        }
    }

    /// A helper function, written once. `body` gets the helper's name.
    pub fn helper(&mut self, name: String, make: impl FnOnce(&mut Self, &str) -> String) -> String {
        if !self.helpers.contains_key(&name) {
            self.helpers.insert(name.clone(), String::new());
            let text = make(self, &name);
            self.helpers.insert(name.clone(), text);
        }
        name
    }

    /// A helper there is one of for each type.
    pub fn helper_for(&mut self, prefix: &str, t: &Ty, make: impl FnOnce(&mut Self, &str) -> String) -> String {
        let name = format!("{prefix}_{}__", self.mangle(t));
        self.helper(name, make)
    }

    pub fn clone_value(&mut self, t: &Ty, v: &str) -> String {
        if !self.is_aggregate(t) {
            return v.to_string();
        }
        if let Ty::Vec(x) | Ty::Map(_, x, _) = t
            && !self.is_aggregate(x)
        {
            return format!("copy({v})");
        }
        if let Ty::Set(..) = t {
            return format!("copy({v})");
        }
        let name = format!("clone_{}__", self.mangle(t));
        let t = t.clone();
        let name = self.helper(name, |g, name| {
            let ty = g.bt_type(&t, 0);
            let body = match &t {
                Ty::Vec(x) => {
                    let item = g.clone_value(x, "item");
                    format!("out: {ty} := []\nfor item in x {{\nout.push({item})\n}}\nout")
                }
                Ty::Map(_, x, _) => {
                    let item = g.clone_value(x, "x[key]");
                    format!("out: {ty} := {{}}\nfor key in x {{\nout[key] = {item}\n}}\nout")
                }
                Ty::Option(x) => {
                    let never = x.clone();
                    let inner = g.clone_value(x, "inner");
                    let _ = never;
                    format!("match x {{\nnone => none\ninner => {inner}\n}}")
                }
                Ty::Tuple(ts) => {
                    let fs: Vec<String> = ts.iter().enumerate().map(|(i, t)| format!("f{i}: {}", g.clone_value(t, &format!("x.f{i}")))).collect();
                    format!("{ty} {{ {} }}", fs.join(", "))
                }
                Ty::Result(a, b) => {
                    let v = g.clone_optional(a, "x.v");
                    let e = g.clone_optional(b, "x.e");
                    format!("{ty} {{ ok: x.ok, v: {v}, e: {e} }}")
                }
                Ty::Adt(id, args) => match &g.prog.adts[*id].body {
                    AdtBody::Struct(_) => {
                        let fs = g.fields_of(*id, None, args);
                        if fs.is_empty() {
                            "x".to_string()
                        } else {
                            let fs: Vec<String> = fs.iter().map(|(f, t)| format!("{f}: {}", g.clone_value(t, &format!("x.{f}")))).collect();
                            format!("{ty} {{ {} }}", fs.join(", "))
                        }
                    }
                    AdtBody::Enum(vs) => {
                        let count = vs.len();
                        let mut fs = vec!["tag: x.tag".to_string()];
                        for i in 0..count {
                            for (n, t) in g.fields_of(*id, Some(i), args) {
                                let f = format!("v{i}_{n}");
                                let c = g.clone_optional(&t, &format!("x.{f}"));
                                fs.push(format!("{f}: {c}"));
                            }
                        }
                        format!("{ty} {{ {} }}", fs.join(", "))
                    }
                },
                _ => "x".into(),
            };
            format!("fn {name}(x: {ty}) -> {ty} {{\n{body}\n}}")
        });
        format!("{name}({v})")
    }

    fn clone_optional(&mut self, t: &Ty, v: &str) -> String {
        if !self.is_aggregate(t) {
            return v.to_string();
        }
        self.clone_value(&Ty::Option(Box::new(t.clone())), v)
    }

    /// Whether two values are equal, as `derive(PartialEq)` would say.
    pub fn equal(&mut self, t: &Ty, a: &str, b: &str) -> String {
        match t {
            Ty::Int(_) | Ty::Float | Ty::Bool | Ty::Char | Ty::Str | Ty::Ordering => format!("{a} == {b}"),
            Ty::Adt(id, _) if self.fieldless(*id) => format!("{a} == {b}"),
            Ty::Unit => "true".into(),
            _ => {
                let name = format!("eq_{}__", self.mangle(t));
                let t = t.clone();
                let name = self.helper(name, |g, name| {
                    let ty = g.bt_type(&t, 0);
                    let body = match &t {
                        Ty::Vec(x) => {
                            let e = g.equal(x, "a[i]", "b[i]");
                            format!("if len(a) != len(b) {{\nreturn false\n}}\nfor i in 0..len(a) {{\nif not ({e}) {{\nreturn false\n}}\n}}\ntrue")
                        }
                        Ty::Map(_, x, _) => {
                            let e = g.equal(x, "a[key]", "b[key]");
                            format!("if len(a) != len(b) {{\nreturn false\n}}\nfor key in a {{\nif not contains(b, key) {{\nreturn false\n}}\nif not ({e}) {{\nreturn false\n}}\n}}\ntrue")
                        }
                        Ty::Set(..) => "if len(a) != len(b) {\nreturn false\n}\nfor key in a {\nif not contains(b, key) {\nreturn false\n}\n}\ntrue".into(),
                        Ty::Option(x) => {
                            let e = g.equal(x, "p", "q");
                            format!("match a {{\nnone => b == none\np => match b {{\nnone => false\nq => {e}\n}}\n}}")
                        }
                        Ty::Tuple(ts) => {
                            let es: Vec<String> = ts.iter().enumerate().map(|(i, t)| format!("({})", g.equal(t, &format!("a.f{i}"), &format!("b.f{i}")))).collect();
                            es.join(" and ")
                        }
                        Ty::Result(x, y) => {
                            let ok = g.equal(&Ty::Option(x.clone()), "a.v", "b.v");
                            let err = g.equal(&Ty::Option(y.clone()), "a.e", "b.e");
                            format!("if a.ok != b.ok {{\nreturn false\n}}\nif a.ok {{\n{ok}\n}} else {{\n{err}\n}}")
                        }
                        Ty::Adt(id, args) => match &g.prog.adts[*id].body {
                            AdtBody::Struct(_) => {
                                let es: Vec<String> = g
                                    .fields_of(*id, None, args)
                                    .iter()
                                    .map(|(f, t)| format!("({})", g.equal(t, &format!("a.{f}"), &format!("b.{f}"))))
                                    .collect();
                                if es.is_empty() { "true".into() } else { es.join(" and ") }
                            }
                            AdtBody::Enum(vs) => {
                                let count = vs.len();
                                let mut text = String::from("if a.tag != b.tag {\nreturn false\n}\n");
                                for i in 0..count {
                                    for (n, t) in g.fields_of(*id, Some(i), args) {
                                        let e = g.equal(&Ty::Option(Box::new(t)), &format!("a.v{i}_{n}"), &format!("b.v{i}_{n}"));
                                        text.push_str(&format!("if a.tag == {i} and not ({e}) {{\nreturn false\n}}\n"));
                                    }
                                }
                                text + "true"
                            }
                        },
                        _ => {
                            g.error(0, "comparing values of this type");
                            "false".into()
                        }
                    };
                    format!("fn {name}(a: {ty}, b: {ty}) -> bool {{\n{body}\n}}")
                });
                format!("{name}({a}, {b})")
            }
        }
    }

    /// -1, 0 or 1, in the order `derive(Ord)` gives. A float that does not compare stops.
    pub fn compare(&mut self, t: &Ty, a: &str, b: &str) -> String {
        let name = format!("cmp_{}__", self.mangle(t));
        let t = t.clone();
        let name = self.helper(name, |g, name| {
            let ty = g.bt_type(&t, 0);
            let scalar = "if a < b {\n-1\n} else if a == b {\n0\n} else {\n1\n}".to_string();
            let chain = |parts: Vec<String>| {
                let mut text = String::new();
                for (i, p) in parts.iter().enumerate() {
                    text.push_str(&format!("c{i} := {p}\nif c{i} != 0 {{\nreturn c{i}\n}}\n"));
                }
                text + "0"
            };
            let body = match &t {
                Ty::Int(IntTy::U64) => "if a == b {\n0\n} else if ult(a, b) {\n-1\n} else {\n1\n}".into(),
                Ty::Int(_) | Ty::Char | Ty::Str | Ty::Ordering => scalar,
                Ty::Bool => "if a == b {\n0\n} else if b {\n-1\n} else {\n1\n}".into(),
                Ty::Float => scalar,
                Ty::Adt(id, _) if g.fieldless(*id) => scalar,
                Ty::Tuple(ts) => chain(ts.iter().enumerate().map(|(i, t)| g.compare(t, &format!("a.f{i}"), &format!("b.f{i}"))).collect()),
                Ty::Adt(id, args) => match &g.prog.adts[*id].body {
                    AdtBody::Struct(_) => chain(g.fields_of(*id, None, args).iter().map(|(f, t)| g.compare(t, &format!("a.{f}"), &format!("b.{f}"))).collect()),
                    AdtBody::Enum(_) => {
                        g.error(0, "ordering enums that carry data");
                        "0".into()
                    }
                },
                Ty::Vec(x) => {
                    let c = g.compare(x, "a[i]", "b[i]");
                    let lens = g.compare(&Ty::Int(IntTy::Usize), "len(a)", "len(b)");
                    format!("for i in 0..min(len(a), len(b)) {{\nc := {c}\nif c != 0 {{\nreturn c\n}}\n}}\n{lens}")
                }
                Ty::Option(x) => {
                    let c = g.compare(x, "p", "q");
                    format!("match a {{\nnone => match b {{\nnone => 0\nother => -1\n}}\np => match b {{\nnone => 1\nq => {c}\n}}\n}}")
                }
                _ => {
                    g.error(0, "ordering values of this type");
                    "0".into()
                }
            };
            format!("fn {name}(a: {ty}, b: {ty}) -> int {{\n{body}\n}}")
        });
        format!("{name}({a}, {b})")
    }

    /// `a op b` for two numbers of kind `k`, stopping where Rust would.
    pub fn arith(&mut self, op: &str, k: &Ty, a: &str, b: &str, line: u32) -> String {
        let Ty::Int(k) = *k else {
            if op == "%" && *k == Ty::Float {
                self.error(line, "the remainder of floats");
            }
            return format!("{a} {op} {b}");
        };
        // Rust stops at a shift by the width or more; BackTape would take it modulo 64.
        let count;
        let b = if matches!(op, "<<" | ">>") && !b.parse::<u32>().is_ok_and(|n| n < k.bits() as u32) {
            let side = if op == "<<" { "left" } else { "right" };
            let name = self.helper(format!("shift_{side}_{}__", k.bits()), |_, n| format!("fn {n}(by: int) -> int {{\nassert(ult(by, {}), \"attempt to shift {side} with overflow\")\nby\n}}", k.bits()));
            count = format!("{name}({b})");
            &count
        } else {
            b
        };
        let raw = format!("{a} {op} {b}");
        match op {
            "&" | "|" | "^" => raw,
            "<<" => match k {
                IntTy::I64 | IntTy::Isize | IntTy::U64 | IntTy::Usize => raw,
                _ => self.wrap(k, &raw),
            },
            ">>" => match k {
                IntTy::U64 | IntTy::Usize => format!("ushr({a}, {b})"),
                _ => raw,
            },
            "/" | "%" if k == IntTy::U64 => format!("{}({a}, {b})", if op == "/" { "udiv" } else { "urem" }),
            "-" if !k.signed() => {
                let name = format!("sub_{}__", k.name());
                let test = if k == IntTy::U64 { "ule(b, a)" } else { "b <= a" };
                let name = self.helper(name, |_, n| format!("fn {n}(a: int, b: int) -> int {{\nassert({test}, \"attempt to subtract with overflow\")\nwsub(a, b)\n}}"));
                format!("{name}({a}, {b})")
            }
            _ => match k {
                IntTy::I64 | IntTy::Isize | IntTy::U64 | IntTy::Usize => raw,
                _ => self.checked(k, &raw),
            },
        }
    }

    /// Stops if a value does not fit a narrow type.
    pub fn checked(&mut self, k: IntTy, v: &str) -> String {
        let name = self.helper(format!("fit_{}__", k.name()), |_, n| {
            format!("fn {n}(x: int) -> int {{\nassert(x >= {} and x <= {}, \"attempt to compute with overflow\")\nx\n}}", k.min(), k.max())
        });
        format!("{name}({v})")
    }

    /// Keeps the low bits of a value, as `as` and the wrapping operations do.
    pub fn wrap(&mut self, k: IntTy, v: &str) -> String {
        if k.bits() == 64 {
            return v.to_string();
        }
        let name = self.helper(format!("wrap_{}__", k.name()), |_, n| {
            let mask = (1i64 << k.bits()) - 1;
            if k.signed() {
                let half = 1i64 << (k.bits() - 1);
                format!("fn {n}(x: int) -> int {{\ny := x & {mask}\nif y >= {half} {{\ny - {}\n}} else {{\ny\n}}\n}}", mask + 1)
            } else {
                format!("fn {n}(x: int) -> int {{\nx & {mask}\n}}")
            }
        });
        format!("{name}({v})")
    }
}

pub fn field_name(n: &str) -> String {
    if RESERVED.contains(&n) || n == "tag" || n == "nothing" { format!("{n}_") } else { n.to_string() }
}

pub fn int_text(digits: &str) -> Option<i64> {
    let s: String = digits.chars().filter(|c| *c != '_').collect();
    let (radix, body) = match s.get(..2) {
        Some("0x") => (16, &s[2..]),
        Some("0o") => (8, &s[2..]),
        Some("0b") => (2, &s[2..]),
        _ => (10, s.as_str()),
    };
    u128::from_str_radix(body, radix).ok().filter(|v| *v <= u64::MAX as u128).map(|v| v as u64 as i64)
}

pub fn number(v: i64) -> String {
    if v == i64::MIN {
        "wsub(-9223372036854775807, 1)".into()
    } else {
        v.to_string()
    }
}

pub fn float_text(v: f64) -> String {
    if v.is_nan() {
        return "(0.0 / 0.0)".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "(1.0 / 0.0)".into() } else { "(-1.0 / 0.0)".into() };
    }
    let s = format!("{v:?}");
    match s.find('e') {
        Some(at) if !s[..at].contains('.') => format!("{}.0{}", &s[..at], &s[at..]),
        _ => s,
    }
}

impl<'e, 'p> F<'e, 'p> {
    pub fn literal(&mut self, e: &Expr, l: &Lit) -> String {
        match l {
            Lit::Int(digits, _) => {
                if self.ty(e) == Ty::Float {
                    return float_text(digits.replace('_', "").parse().unwrap_or(0.0));
                }
                match int_text(digits) {
                    Some(v) => number(v),
                    None => {
                        self.error(e.line, "a number too large");
                        "0".into()
                    }
                }
            }
            Lit::Float(digits, _) => float_text(digits.replace('_', "").parse().unwrap_or(0.0)),
            Lit::Str(s) => quote(s),
            Lit::Char(c) => quote(&c.to_string()),
            Lit::Byte(b) => b.to_string(),
            Lit::Bool(b) => b.to_string(),
        }
    }

    pub fn path(&mut self, e: &Expr, p: &Path) -> String {
        let line = e.line;
        match self.c.res.get(&e.id).cloned() {
            Some(Resolved::Local(id)) => match self.names.get(&id) {
                Some(n) => n.clone(),
                None => self.name_local(id),
            },
            Some(Resolved::Const(c)) => self.constant(c, 0),
            Some(Resolved::Variant { adt, idx, targs }) => {
                if self.g.fieldless(adt) {
                    return idx.to_string();
                }
                let args: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
                match self.ty(e) {
                    Ty::Fn(params, ret) => self.lambda(&params, &ret, line, |f, names| f.construct(adt, &args, Some(idx), names, line)),
                    _ => self.construct(adt, &args, Some(idx), &[], line),
                }
            }
            Some(Resolved::Ctor { adt, targs }) => {
                let args: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
                match self.ty(e) {
                    Ty::Fn(params, ret) => self.lambda(&params, &ret, line, |f, names| f.construct(adt, &args, None, names, line)),
                    _ => self.construct(adt, &args, None, &[], line),
                }
            }
            Some(Resolved::Fn { def, targs, self_ty }) => {
                let (params, ret) = match self.ty(e) {
                    Ty::Fn(p, r) => (p, *r),
                    _ => (vec![], Ty::Unit),
                };
                let mark = self.call_mark(def, &targs, self_ty.as_ref());
                self.lambda(&params, &ret, line, |_, names| format!("{mark}({})", names.join(", ")))
            }
            Some(Resolved::Std(key)) => self.std_value(e, &key),
            _ => {
                self.error(line, format!("the name {}", p.text()));
                "0".into()
            }
        }
    }

    /// The mark standing for a function's final name, recording the call.
    pub fn call_mark(&mut self, def: usize, targs: &[Ty], self_ty: Option<&Ty>) -> String {
        let targs: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
        let self_ty = self_ty.map(|t| self.finish(t));
        if self.g.prog.fns[def].decl.body.is_none() {
            let line = self.g.prog.fns[def].line;
            self.error(line, format!("a call of {}, which has no body here", self.g.prog.fns[def].name));
            return "missing".into();
        }
        let i = self.g.instance(def, targs, self_ty);
        self.calls.push(i);
        if self.in_closure {
            // A closure cannot call a function that prints; BackTape's checker says so if it does.
            self.effect = false;
        }
        format!("{MARK}{i}{MARK}")
    }

    /// A function as a value: `fn(a, b) { body }`.
    pub fn lambda(&mut self, params: &[Ty], ret: &Ty, line: u32, body: impl FnOnce(&mut Self, &[String]) -> String) -> String {
        let names: Vec<String> = params.iter().map(|_| self.fresh("a")).collect();
        let heads: Vec<String> = names.iter().zip(params).map(|(n, t)| format!("{n}: {}", self.g.bt_type(t, line))).collect();
        let saved = std::mem::take(&mut self.lines);
        let v = body(self, &names);
        let mut lines = std::mem::replace(&mut self.lines, saved);
        lines.push(v);
        let suffix = if *ret == Ty::Unit { String::new() } else { format!(" -> {}", self.g.bt_type(ret, line)) };
        format!("fn({}){suffix} {{\n{}\n}}", heads.join(", "), lines.join("\n"))
    }

    pub fn constant(&mut self, c: usize, depth: u32) -> String {
        let prog = self.g.prog;
        let def = &prog.consts[c];
        let mut inf = Infer::default();
        let t = match check::lower_type(prog, &mut inf, def.module, &HashMap::new(), None, None, &def.ty) {
            Ok(t) => inf.finish(&t),
            Err((l, w)) => {
                self.error(l, w);
                Ty::Unit
            }
        };
        self.const_expr(&def.value, &t, def.module, depth)
    }

    /// The value of a constant expression: literals, other constants, arithmetic, arrays, tuples.
    fn const_expr(&mut self, e: &Expr, t: &Ty, module: usize, depth: u32) -> String {
        let prog = self.g.prog;
        match &e.kind {
            _ if depth > 16 => {
                self.error(e.line, "constants that refer to each other");
                "0".into()
            }
            ExprKind::Lit(Lit::Int(d, _)) if *t == Ty::Float => float_text(d.replace('_', "").parse().unwrap_or(0.0)),
            ExprKind::Lit(Lit::Int(d, _)) => number(int_text(d).unwrap_or(0)),
            ExprKind::Lit(l) => self.literal(e, l),
            ExprKind::Unary("-", a) => {
                let v = self.const_expr(a, t, module, depth + 1);
                format!("(0{} - {v})", if *t == Ty::Float { ".0" } else { "" })
            }
            ExprKind::Binary(op, a, b) if matches!(*op, "+" | "-" | "*" | "/" | "%" | "<<" | ">>" | "&" | "|" | "^") => {
                let a = self.const_expr(a, t, module, depth + 1);
                let b = self.const_expr(b, t, module, depth + 1);
                format!("({a} {op} {b})")
            }
            ExprKind::Ref(a, _) => self.const_expr(a, t, module, depth),
            ExprKind::Array(es) => {
                let item = match t {
                    Ty::Vec(x) => (**x).clone(),
                    _ => Ty::Unit,
                };
                let vs: Vec<String> = es.iter().map(|x| self.const_expr(x, &item, module, depth + 1)).collect();
                format!("[{}]", vs.join(", "))
            }
            ExprKind::Repeat(x, n) => {
                let item = match t {
                    Ty::Vec(x) => (**x).clone(),
                    _ => Ty::Unit,
                };
                let v = self.const_expr(x, &item, module, depth + 1);
                let n = self.const_expr(n, &Ty::Int(IntTy::Usize), module, depth + 1);
                let list = self.fresh("list");
                let i = self.fresh("i");
                let ty = self.g.bt_type(t, e.line);
                self.line(format!("{list}: {ty} := []\nfor {i} in 0..{n} {{\n{list}.push({v})\n}}"));
                list
            }
            ExprKind::Tuple(es) => {
                let ts = match t {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => vec![Ty::Unit; es.len()],
                };
                let name = self.g.bt_type(t, e.line);
                let vs: Vec<String> = es.iter().zip(&ts).enumerate().map(|(i, (x, t))| format!("f{i}: {}", self.const_expr(x, t, module, depth + 1))).collect();
                format!("{name} {{ {} }}", vs.join(", "))
            }
            ExprKind::Path(p) => match prog.resolve(module, p, true) {
                Found::Item(Res::Const(c)) => self.constant(c, depth + 1),
                Found::Item(Res::Variant(adt, idx)) if self.g.fieldless(adt) => idx.to_string(),
                _ => {
                    self.error(e.line, "a constant built from something this translator cannot fold");
                    "0".into()
                }
            },
            _ => {
                self.error(e.line, "a constant built from something this translator cannot fold");
                "0".into()
            }
        }
    }

    /// A struct or enum value from its parts, given in declaration order.
    pub fn construct(&mut self, adt: usize, args: &[Ty], variant: Option<usize>, values: &[String], line: u32) -> String {
        if self.g.fieldless(adt) {
            return variant.unwrap_or(0).to_string();
        }
        let t = Ty::Adt(adt, args.to_vec());
        let name = self.g.bt_type(&t, line);
        match variant {
            Some(i) => format!("{name} {{ {} }}", self.g.variant_fields(adt, args, i, values).join(", ")),
            None => {
                let fs = self.g.fields_of(adt, None, args);
                if fs.is_empty() {
                    return format!("{name} {{ nothing: 0 }}");
                }
                let parts: Vec<String> = fs.iter().zip(values).map(|((f, _), v)| format!("{f}: {v}")).collect();
                format!("{name} {{ {} }}", parts.join(", "))
            }
        }
    }

    pub fn struct_literal(&mut self, e: &Expr, fields: &[(String, Expr)], base: Option<&Expr>) -> String {
        let line = e.line;
        let (adt, variant, targs) = match self.c.res.get(&e.id).cloned() {
            Some(Resolved::Ctor { adt, targs }) => (adt, None, targs),
            Some(Resolved::Variant { adt, idx, targs }) => (adt, Some(idx), targs),
            _ => {
                self.error(line, "a struct literal");
                return "0".into();
            }
        };
        let args: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
        let decl = self.g.fields_of(adt, variant, &args);
        let written = self.operands(&fields.iter().map(|(_, v)| v).collect::<Vec<_>>());
        let base = base.map(|b| {
            let t = self.ty(b);
            let v = self.expr(b);
            self.bind_temp(v, &t, line)
        });
        let values: Vec<String> = decl
            .iter()
            .map(|(name, t)| {
                let found = fields.iter().position(|(n, _)| field_name(n) == *name || format!("f{n}") == *name);
                match (found, &base) {
                    (Some(i), _) => written[i].clone(),
                    (None, Some(b)) => self.g.clone_value(t, &format!("{b}.{name}")),
                    (None, None) => "none".into(),
                }
            })
            .collect();
        self.construct(adt, &args, variant, &values, line)
    }

    pub fn index(&mut self, e: &Expr, a: &Expr, i: &Expr) -> String {
        let at = self.ty(a);
        let v = self.expr(a);
        if let ExprKind::Range(lo, hi, inclusive) = &strip(i).kind {
            let v = self.bind_temp(v, &at, e.line);
            let lo = lo.as_ref().map(|x| self.expr(x)).unwrap_or_else(|| "0".into());
            let hi = match hi {
                Some(x) => {
                    let h = self.expr(x);
                    if *inclusive { format!("{h} + 1") } else { h }
                }
                None => format!("len({v})"),
            };
            return format!("slice({v}, {lo}, {hi})");
        }
        if matches!(self.ty(i), Ty::Range(_)) {
            self.error(e.line, "indexing by a range kept in a variable");
        }
        let idx = self.expr(i);
        format!("{v}[{idx}]")
    }

    /// Somewhere a value can be stored; its index expressions are evaluated once.
    pub fn place(&mut self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Path(p) => self.path(e, p),
            ExprKind::Field(a, name) => {
                let at = self.ty(a);
                let v = self.place(a);
                self.g.field(&at, &v, name, e.line)
            }
            ExprKind::Index(a, i) => {
                let v = self.place(a);
                let it = self.ty(i);
                if matches!(it, Ty::Range(_)) {
                    self.error(e.line, "changing a slice of a list in place");
                }
                let idx = self.expr(i);
                let idx = self.bind_temp(idx, &it, e.line);
                format!("{v}[{idx}]")
            }
            ExprKind::Deref(a) | ExprKind::Ref(a, _) => self.place(a),
            ExprKind::Method { name, .. } if matches!(name.as_str(), "or_insert" | "or_insert_with" | "or_default" | "unwrap" | "get_mut" | "last_mut" | "first_mut") => self.expr(e),
            _ => {
                self.error(e.line, "assigning through this expression");
                "lost".into()
            }
        }
    }

    pub fn assign(&mut self, id: Id, a: &Expr, op: Option<&str>, b: &Expr) {
        let t = self.ty(a);
        // A number borrowed with `&mut` cannot be changed through the borrow.
        if let ExprKind::Deref(inner) = &a.kind
            && let ExprKind::Path(_) = &inner.kind
            && !self.g.is_aggregate(&t)
            && !matches!(self.c.res.get(&inner.id), Some(Resolved::Local(id)) if self.names.get(id).is_some_and(|n| n.contains('[')))
        {
            self.error(a.line, "changing a value through a `&mut` reference to a number or text");
        }
        let saved = std::mem::take(&mut self.lines);
        let v = self.expr(b);
        let v = self.owned(b, v);
        let pre = std::mem::replace(&mut self.lines, saved);
        let v = if pre.is_empty() {
            v
        } else {
            self.lines.extend(pre);
            let bt = self.ty(b);
            self.bind_temp(v, &bt, b.line)
        };
        let place = self.place(a);
        match op {
            None => self.line(format!("{place} = {v}")),
            Some(op) => {
                if let Some(Resolved::Op { def, targs, self_ty }) = self.c.res.get(&id).cloned() {
                    let mark = self.call_mark(def, &targs, self_ty.as_ref());
                    // `add_assign` changes its receiver, so there is nothing to assign.
                    self.line(format!("{mark}({place}, {v})"));
                    return;
                }
                let value = self.g.arith(op, &t, &place, &v, a.line);
                self.line(format!("{place} = {value}"));
            }
        }
    }

    pub fn unary(&mut self, e: &Expr, op: &str, a: &Expr) -> String {
        let t = self.ty(a);
        let v = self.expr(a);
        if let Some(Resolved::Op { def, targs, self_ty }) = self.c.res.get(&e.id).cloned() {
            let v = self.owned(a, v);
            let mark = self.call_mark(def, &targs, self_ty.as_ref());
            return format!("{mark}({v})");
        }
        match (op, &t) {
            ("!", Ty::Bool) => format!("not {}", paren(&v)),
            ("!", Ty::Int(k)) => {
                let k = *k;
                if k.signed() || k.bits() == 64 { format!("({v} ^ -1)") } else { format!("({v} ^ {})", k.max()) }
            }
            ("-", Ty::Int(k)) => {
                let k = *k;
                if v.parse::<i64>().is_ok() {
                    return format!("-{v}");
                }
                if k.bits() == 64 { format!("(0 - {v})") } else { self.g.checked(k, &format!("0 - {}", paren(&v))) }
            }
            ("-", Ty::Float) => {
                if v.parse::<f64>().is_ok() {
                    format!("-{v}")
                } else {
                    format!("(-1.0 * {})", paren(&v))
                }
            }
            _ => {
                self.error(e.line, format!("the operator {op} on this type"));
                v
            }
        }
    }

    pub fn binary(&mut self, e: &Expr, op: &str, a: &Expr, b: &Expr) -> String {
        if op == "&&" || op == "||" {
            let word = if op == "&&" { "and" } else { "or" };
            let x = self.expr(a);
            let saved = std::mem::take(&mut self.lines);
            let y = self.expr(b);
            let pre = std::mem::replace(&mut self.lines, saved);
            if pre.is_empty() {
                return format!("{} {word} {}", paren(&x), paren(&y));
            }
            // The right side needs statements, which must only run when it is evaluated.
            let r = self.fresh("both");
            self.line(format!("{r} := {x}"));
            let test = if op == "&&" { r.clone() } else { format!("not {r}") };
            self.line(format!("if {test} {{\n{}\n{r} = {y}\n}}", pre.join("\n")));
            return r;
        }
        let at = self.ty(a);
        // A user's operator takes its operands by value, and may change its copy.
        let by_value = matches!(self.c.res.get(&e.id), Some(Resolved::Op { .. })) && !matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
        let vs = if by_value { self.operands(&[a, b]) } else { self.operands_unowned(&[a, b]) };
        let (x, y) = (vs[0].clone(), vs[1].clone());
        if let Some(Resolved::Op { def, targs, self_ty }) = self.c.res.get(&e.id).cloned() {
            let mark = self.call_mark(def, &targs, self_ty.as_ref());
            return format!("{mark}({x}, {y})");
        }
        match op {
            "==" | "!=" => {
                let eq = self.g.equal(&at, &paren(&x), &paren(&y));
                if op == "==" { eq } else { format!("not ({eq})") }
            }
            "<" | ">" | "<=" | ">=" => match &at {
                Ty::Int(IntTy::U64) => match op {
                    "<" => format!("ult({x}, {y})"),
                    ">" => format!("ult({y}, {x})"),
                    "<=" => format!("ule({x}, {y})"),
                    _ => format!("ule({y}, {x})"),
                },
                Ty::Int(_) | Ty::Float | Ty::Char | Ty::Str | Ty::Ordering => format!("{} {op} {}", paren(&x), paren(&y)),
                Ty::Adt(id, _) if self.g.fieldless(*id) => format!("{} {op} {}", paren(&x), paren(&y)),
                _ => format!("{} {op} 0", self.g.compare(&at, &x, &y)),
            },
            _ => {
                let t = self.ty(e);
                if t == Ty::Str {
                    return format!("{} + {}", paren(&x), paren(&y));
                }
                let k = if matches!(op, "<<" | ">>") { at } else { t };
                let r = self.g.arith(op, &k, &paren(&x), &paren(&y), e.line);
                if r.ends_with(')') && !r.starts_with('(') { r } else { format!("({r})") }
            }
        }
    }

    /// `operands` for reading only: nothing is copied.
    pub fn operands_unowned(&mut self, es: &[&Expr]) -> Vec<String> {
        let mut parts: Vec<(Vec<String>, String)> = Vec::new();
        for e in es {
            let saved = std::mem::take(&mut self.lines);
            let v = self.expr(e);
            let pre = std::mem::replace(&mut self.lines, saved);
            parts.push((pre, v));
        }
        let mut out = Vec::new();
        for i in 0..parts.len() {
            let pre = std::mem::take(&mut parts[i].0);
            self.lines.extend(pre);
            let mut v = parts[i].1.clone();
            let later_writes = parts[i + 1..].iter().any(|(pre, _)| !pre.is_empty());
            if later_writes && !is_literal(&v) {
                let t = self.ty(es[i]);
                v = self.force_temp(v, &t, es[i].line);
            }
            out.push(v);
        }
        out
    }

    /// Stores a value in a new variable even if it is a name, so later changes do not reach it.
    pub fn force_temp(&mut self, v: String, t: &Ty, line: u32) -> String {
        let n = self.fresh("t");
        if needs_annotation(t, &v) {
            let ty = self.g.bt_type(t, line);
            self.line(format!("{n}: {ty} := {v}"));
        } else {
            self.line(format!("{n} := {v}"));
        }
        n
    }

    pub fn cast(&mut self, e: &Expr, a: &Expr) -> String {
        let (from, to) = (self.ty(a), self.ty(e));
        let v = self.expr(a);
        match (&from, &to) {
            (Ty::Int(f), Ty::Int(t)) => {
                let fits = f.min() >= t.min() && f.max() <= t.max();
                if fits || t.bits() == 64 { v } else { self.g.wrap(*t, &v) }
            }
            (Ty::Int(IntTy::U64), Ty::Float) => {
                let n = self.g.helper("u64_float__".into(), |_, n| {
                    format!("fn {n}(x: int) -> float {{\nif x >= 0 {{\nfloat(x)\n}} else {{\nfloat(ushr(x, 1) | (x & 1)) * 2.0\n}}\n}}")
                });
                format!("{n}({v})")
            }
            (Ty::Int(_), Ty::Float) => format!("float({v})"),
            (Ty::Float, Ty::Float) => v,
            (Ty::Float, Ty::Int(k)) => {
                let k = *k;
                let (lo, hi) = (k.min().max(i64::MIN as i128) as i64, k.max().min(i64::MAX as i128) as i64);
                let n = self.g.helper(format!("float_{}__", k.name()), |_, n| {
                    if k.bits() == 64 && k.signed() {
                        format!("fn {n}(x: float) -> int {{\nint(x)\n}}")
                    } else if k.bits() == 64 {
                        format!("fn {n}(x: float) -> int {{\nif x != x or x <= 0.0 {{\n0\n}} else if x >= 18446744073709551615.0 {{\n-1\n}} else if x >= 9223372036854775808.0 {{\nwadd(int(x - 9223372036854775808.0), wsub(-9223372036854775807, 1))\n}} else {{\nint(x)\n}}\n}}")
                    } else {
                        format!("fn {n}(x: float) -> int {{\nif x != x {{\n0\n}} else {{\nmin(max(int(x), {lo}), {hi})\n}}\n}}")
                    }
                });
                format!("{n}({v})")
            }
            (Ty::Bool, Ty::Int(_)) => format!("int({v})"),
            (Ty::Char, Ty::Int(k)) => {
                let n = self.g.codepoint();
                self.g.wrap(*k, &format!("{n}({v})"))
            }
            (Ty::Int(IntTy::U8), Ty::Char) => {
                let n = self.g.from_codepoint();
                format!("{n}({v})")
            }
            (Ty::Adt(id, _), Ty::Int(k)) if self.g.fieldless(*id) => {
                let discs: Vec<i64> = match &self.g.prog.adts[*id].body {
                    AdtBody::Enum(vs) => vs.iter().map(|v| v.disc.unwrap_or(0)).collect(),
                    _ => vec![],
                };
                let k = *k;
                if discs.iter().enumerate().all(|(i, d)| *d == i as i64) {
                    return self.g.wrap(k, &v);
                }
                let id = *id;
                let name = format!("disc_{}__", clean(&self.g.prog.adts[id].name));
                let n = self.g.helper(name, |_, n| {
                    let list: Vec<String> = discs.iter().map(|d| d.to_string()).collect();
                    format!("fn {n}(x: int) -> int {{\ntable := [{}]\ntable[x]\n}}", list.join(", "))
                });
                self.g.wrap(k, &format!("{n}({v})"))
            }
            (x, y) if x == y => v,
            _ => {
                self.error(e.line, "this `as` conversion");
                v
            }
        }
    }

    pub fn try_op(&mut self, e: &Expr, a: &Expr) -> String {
        let at = self.ty(a);
        if self.in_closure {
            self.error(e.line, "`?` inside a closure");
        }
        if let ExprKind::Macro(name, _) = &strip(a).kind
            && matches!(name.as_str(), "write" | "writeln")
        {
            self.stmt_expr(a);
            return String::new();
        }
        let v = self.expr(a);
        let v = self.bind_temp(v, &at, e.line);
        let ret = self.ret.clone();
        let t = self.ty(e);
        match &at {
            Ty::Option(_) => {
                let out = match ret {
                    Ty::Option(_) => "none".to_string(),
                    _ => {
                        self.error(e.line, "`?` on an Option where the function does not return one");
                        "none".into()
                    }
                };
                self.line(format!("if {v} == none {{\nreturn {out}\n}}"));
                let never = self.never(&t, "unreachable", e.line);
                if t == Ty::Unit { String::new() } else { format!("({v} ?? {never})") }
            }
            Ty::Result(..) => {
                let name = self.g.bt_type(&ret, e.line);
                self.line(format!("if not {v}.ok {{\nreturn {name} {{ ok: false, v: none, e: {v}.e }}\n}}"));
                if t == Ty::Unit {
                    return String::new();
                }
                let never = self.never(&t, "unreachable", e.line);
                format!("({v}.v ?? {never})")
            }
            _ => {
                self.error(e.line, "`?` on this type");
                v
            }
        }
    }

    pub fn closure(&mut self, e: &Expr, params: &[(Pat, Option<Type>)], body: &Expr) -> String {
        let line = e.line;
        let (ptys, ret) = match self.ty(e) {
            Ty::Fn(p, r) => (p, *r),
            _ => {
                self.error(line, "a closure");
                return "0".into();
            }
        };
        // BackTape closures cannot change what they capture.
        let inside: HashSet<usize> = {
            let mut s = HashSet::new();
            let res = &self.c.pat_res;
            let mut declared = |p: &Pat| {
                if let Some(PatRes::Local(id)) = res.get(&p.id) {
                    s.insert(*id);
                }
            };
            params.iter().for_each(|(p, _)| declared(p));
            s
        };
        let names = self.names.keys().copied().collect::<HashSet<_>>();
        let mut bad = false;
        {
            let res = &self.c.res;
            walk_expr(body, &mut |x| {
                let target = match &x.kind {
                    ExprKind::Assign(a, _) | ExprKind::AssignOp(_, a, _) => Some(a),
                    _ => None,
                };
                if let Some(t) = target
                    && let ExprKind::Path(_) = &t.kind
                    && let Some(Resolved::Local(id)) = res.get(&t.id)
                    && names.contains(id)
                    && !inside.contains(id)
                {
                    bad = true;
                }
            });
        }
        if bad {
            self.error(line, "a stored closure that changes a variable it captured");
        }
        let mut heads = Vec::new();
        let was = self.in_closure;
        let ret_was = std::mem::replace(&mut self.ret, ret.clone());
        self.in_closure = true;
        let saved = std::mem::take(&mut self.lines);
        for ((p, _), t) in params.iter().zip(&ptys) {
            let ty = self.g.bt_type(t, line);
            match (&p.kind, self.c.pat_res.get(&p.id)) {
                (PatKind::Bind { sub: None, .. }, Some(PatRes::Local(id))) => {
                    let id = *id;
                    self.refs.insert(id);
                    let n = self.name_local(id);
                    heads.push(format!("{n}: {ty}"));
                }
                _ => {
                    let n = self.fresh("arg");
                    heads.push(format!("{n}: {ty}"));
                    self.destructure(p, &n, t);
                }
            }
        }
        if ret == Ty::Unit {
            self.stmt_expr(body);
        } else {
            let v = self.expr(body);
            if !v.is_empty() {
                self.line(v);
            }
        }
        let lines = std::mem::replace(&mut self.lines, saved);
        self.in_closure = was;
        self.ret = ret_was;
        let suffix = if ret == Ty::Unit { String::new() } else { format!(" -> {}", self.g.bt_type(&ret, line)) };
        format!("fn({}){suffix} {{\n{}\n}}", heads.join(", "), lines.join("\n"))
    }
}

pub fn paren(v: &str) -> String {
    if is_atom(v) || (v.ends_with(')') && is_call(v)) {
        v.to_string()
    } else {
        format!("({v})")
    }
}

/// `name(...)` or a parenthesised whole: the brackets close only at the end.
fn is_call(v: &str) -> bool {
    let mut depth = 0;
    let mut quoted = false;
    let mut chars = v.chars().peekable();
    let mut seen = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            '(' if !quoted => {
                depth += 1;
                seen = true;
            }
            ')' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return chars.peek().is_none();
                }
            }
            c if !quoted && depth == 0 && !seen && !(c.is_alphanumeric() || c == '_' || c == '.' || c == MARK) => return false,
            _ => {}
        }
    }
    false
}
