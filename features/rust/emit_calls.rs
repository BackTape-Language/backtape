//! Calls, standard-library methods and functions, and macros.

use super::data::{float_text, number, paren};
use super::iter::Item;
use super::*;

/// Methods that change their receiver, so it is named rather than copied.
const MUTATING: &[&str] = &[
    "push", "pop", "clear", "insert", "remove", "swap_remove", "extend", "extend_from_slice", "append", "truncate", "resize", "swap", "reverse", "sort",
    "sort_unstable", "sort_by", "sort_unstable_by", "sort_by_key", "sort_unstable_by_key", "dedup", "retain", "push_str", "take", "entry", "or_insert",
    "or_insert_with", "or_default", "get_mut",
];

impl<'e, 'p> F<'e, 'p> {
    pub fn call(&mut self, e: &Expr, f: &Expr, args: &[Expr]) -> String {
        let line = e.line;
        let target = strip(f);
        let all: Vec<&Expr> = args.iter().collect();
        match self.c.res.get(&target.id).cloned() {
            Some(Resolved::Fn { def, targs, self_ty }) => {
                let lent = self.lent(def);
                let values = self.operands_lent(&all, &lent);
                let mark = self.call_mark(def, &targs, self_ty.as_ref());
                format!("{mark}({})", values.join(", "))
            }
            Some(Resolved::Variant { adt, idx, targs }) => {
                let values = self.operands(&all);
                let targs: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
                self.construct(adt, &targs, Some(idx), &values, line)
            }
            Some(Resolved::Ctor { adt, targs }) => {
                let values = self.operands(&all);
                let targs: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
                self.construct(adt, &targs, None, &values, line)
            }
            Some(Resolved::Std(key)) => {
                let types: Vec<Ty> = args.iter().map(|a| self.ty(a)).collect();
                let ret = self.ty(e);
                if let Some(method) = key.strip_prefix("method:") {
                    if let Some((recv, rest)) = args.split_first() {
                        return self.std_method(e, recv, method, rest);
                    }
                }
                let values = if matches!(key.as_str(), "max" | "min") { self.operands_unowned(&all) } else { self.operands(&all) };
                self.std_call(&key, &values, &types, &ret, line)
            }
            _ => {
                let t = self.ty(f);
                let v = self.expr(f);
                let v = self.bind_temp(v, &t, line);
                let values = self.operands(&all);
                format!("{v}({})", values.join(", "))
            }
        }
    }

    /// A standard constant, or a standard function used as a value.
    pub fn std_value(&mut self, e: &Expr, key: &str) -> String {
        let line = e.line;
        let t = self.ty(e);
        let (head, last) = key.split_once("::").unwrap_or(("", key));
        if let Some(k) = IntTy::from_name(head) {
            match last {
                "MAX" => return if k == IntTy::U64 || k == IntTy::Usize { "-1".into() } else { k.max().to_string() },
                "MIN" => return number(k.min() as i64),
                "BITS" => return k.bits().to_string(),
                _ => {}
            }
        }
        if head == "f64" {
            use std::f64::consts as c;
            let v = match last {
                "MAX" => f64::MAX,
                "MIN" => f64::MIN,
                "EPSILON" => f64::EPSILON,
                "MIN_POSITIVE" => f64::MIN_POSITIVE,
                "INFINITY" => f64::INFINITY,
                "NEG_INFINITY" => f64::NEG_INFINITY,
                "NAN" => f64::NAN,
                "PI" => c::PI,
                "E" => c::E,
                "TAU" => c::TAU,
                "SQRT_2" => c::SQRT_2,
                "LN_2" => c::LN_2,
                "LN_10" => c::LN_10,
                "FRAC_PI_2" => c::FRAC_PI_2,
                "FRAC_PI_4" => c::FRAC_PI_4,
                "FRAC_1_SQRT_2" => c::FRAC_1_SQRT_2,
                _ => 0.0,
            };
            return float_text(v);
        }
        match key {
            "None" => "none".into(),
            "Ordering::Less" => "-1".into(),
            "Ordering::Equal" => "0".into(),
            "Ordering::Greater" => "1".into(),
            _ => match t {
                Ty::Fn(params, ret) => {
                    let ptys = params.clone();
                    let key = key.to_string();
                    self.lambda(&params, &ret.clone(), line, move |f, names| f.std_call(&key, names, &ptys, &ret, line))
                }
                _ => {
                    self.error(line, format!("{key} used as a value"));
                    "0".into()
                }
            },
        }
    }

    /// A function of the standard library named by a path, on values already computed.
    /// The helper that turns text into the list of its bytes.
    pub fn bytes_of(&mut self) -> String {
        self.g.helper("bytes_of__".into(), |_, n| format!("fn {n}(s: str) -> [int] {{\nout: [int] := []\nfor i in 0..len(s) {{\nout.push(s[i])\n}}\nout\n}}"))
    }

    pub fn std_call(&mut self, key: &str, v: &[String], types: &[Ty], ret: &Ty, line: u32) -> String {
        let arg = |i: usize| v.get(i).cloned().unwrap_or_default();
        match key {
            "Vec::new" | "Vec::with_capacity" => "[]".into(),
            "String::new" | "String::with_capacity" => "\"\"".into(),
            "HashMap::new" | "HashMap::with_capacity" | "BTreeMap::new" | "HashSet::new" | "BTreeSet::new" => "{}".into(),
            "Some" | "Box::new" | "String::from" => {
                let x = arg(0);
                if types.first() == Some(&Ty::Char) || key != "Some" || types.first() != Some(&Ty::Unit) { x } else { "0".into() }
            }
            "BufReader::new" => arg(0),
            // Opened here only to learn whether it can be; reading opens it again.
            "File::open" | "read_to_string" => {
                let name = self.g.bt_type(ret, line);
                let whole = key == "read_to_string";
                let helper = if whole { "read_file__!" } else { "open_file__!" };
                let helper = self.g.helper(helper.into(), |_, n| {
                    // `read!` takes what follows it, so the text is read before it goes in the record.
                    let (read, value) = if whole { ("text := read! path\n", "text") } else { ("", "path") };
                    format!("fn {n}(path: str) -> {name} {{\nwith f := open! path else {{\nreturn {name} {{ ok: false, v: none, e: \"cannot open \" + path }}\n}} {{ }}\n{read}{name} {{ ok: true, v: {value}, e: none }}\n}}")
                });
                self.effect = true;
                format!("{helper}({})", arg(0))
            }
            "Ok" | "Err" => {
                let name = self.g.bt_type(ret, line);
                let unit = types.first() == Some(&Ty::Unit);
                let x = if unit { "0".to_string() } else { arg(0) };
                if key == "Ok" { format!("{name} {{ ok: true, v: {x}, e: none }}") } else { format!("{name} {{ ok: false, v: none, e: {x} }}") }
            }
            "max" | "min" => {
                let t = types.first().cloned().unwrap_or(Ty::Unit);
                match &t {
                    Ty::Int(IntTy::U64) => {
                        let (a, b) = (arg(0), arg(1));
                        if key == "max" { format!("if ult({a}, {b}) {{ {b} }} else {{ {a} }}") } else { format!("if ult({b}, {a}) {{ {b} }} else {{ {a} }}") }
                    }
                    Ty::Int(_) => format!("{key}({}, {})", arg(0), arg(1)),
                    _ => {
                        let c = self.g.compare(&t, &arg(0), &arg(1));
                        let (a, b) = (arg(0), arg(1));
                        if key == "max" { format!("if {c} <= 0 {{ {b} }} else {{ {a} }}") } else { format!("if {c} <= 0 {{ {a} }} else {{ {b} }}") }
                    }
                }
            }
            "char::from" => {
                let n = self.g.from_codepoint();
                format!("{n}({})", arg(0))
            }
            "char::from_u32" => {
                let n = self.g.from_codepoint();
                let x = arg(0);
                let out = self.fresh("char_of");
                self.line(format!("{out}: str? := none"));
                self.line(format!("if {x} < 55296 or ({x} > 57343 and {x} <= 1114111) {{\n{out} = {n}({x})\n}}"));
                out
            }
            "char::from_digit" => {
                let (d, r) = (arg(0), arg(1));
                let out = self.fresh("char_of");
                self.line(format!("{out}: str? := none"));
                self.line(format!("if {d} < {r} {{\n{out} = slice(\"0123456789abcdefghijklmnopqrstuvwxyz\", {d}, {d} + 1)\n}}"));
                out
            }
            "f64::from" => match types.first() {
                Some(Ty::Float) => arg(0),
                Some(Ty::Bool) => format!("float(int({}))", arg(0)),
                _ => format!("float({})", arg(0)),
            },
            "String::from_utf8_lossy" => {
                let x = arg(0);
                let out = self.fresh("text");
                let b = self.fresh("byte");
                self.line(format!("{out} := \"\""));
                self.line(format!("for {b} in {x} {{\n{out} = {out} + chr({b})\n}}"));
                out
            }
            _ => {
                if let Some((head, what)) = key.split_once("::")
                    && let Some(k) = IntTy::from_name(head)
                {
                    let from = types.first().cloned().unwrap_or(Ty::Unit);
                    match what {
                        "from" => {
                            return match from {
                                Ty::Bool => format!("int({})", arg(0)),
                                Ty::Char => {
                                    let n = self.g.codepoint();
                                    format!("{n}({})", arg(0))
                                }
                                _ => arg(0),
                            };
                        }
                        "try_from" if from.is_int() => {
                            let name = self.g.bt_type(ret, line);
                            let x = arg(0);
                            let test = if k.bits() == 64 { if k.signed() { "true".to_string() } else { format!("{x} >= 0") } } else { format!("{x} >= {} and {x} <= {}", k.min(), k.max()) };
                            return format!("if {test} {{ {name} {{ ok: true, v: {x}, e: none }} }} else {{ {name} {{ ok: false, v: none, e: \"out of range integral type conversion attempted\" }} }}");
                        }
                        _ => {}
                    }
                }
                self.error(line, format!("the function {key}"));
                "0".into()
            }
        }
    }

    /// Which arguments of a function, the receiver included, are only borrowed.
    fn lent(&self, def: usize) -> Vec<bool> {
        let decl = &self.g.prog.fns[def].decl;
        let receiver = decl.receiver.iter().map(|r| *r != Receiver::Value);
        receiver.chain(decl.params.iter().map(|(_, t)| matches!(t, Type::Ref(..)))).collect()
    }

    pub fn method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        if let Some(Resolved::Fn { def, targs, self_ty }) = self.c.res.get(&e.id).cloned() {
            let mut all: Vec<&Expr> = vec![recv];
            all.extend(args.iter());
            // `&self` and `&mut self` share; `self` takes a copy when Rust would.
            let mut lent = self.lent(def);
            if let Some(first) = lent.first_mut() {
                *first = self.g.prog.fns[def].decl.receiver != Some(Receiver::Value);
            }
            let mut values = self.operands_lent(&all, &lent);
            if values.is_empty() {
                values.push("0".into());
            }
            let mark = self.call_mark(def, &targs, self_ty.as_ref());
            return format!("{mark}({})", values.join(", "));
        }
        self.std_method(e, recv, name, args)
    }

    /// The value of the receiver of a standard method.
    fn receiver(&mut self, recv: &Expr, name: &str) -> String {
        let t = self.ty(recv);
        if MUTATING.contains(&name) && !matches!(t, Ty::Iter(_)) {
            let inner = strip(recv);
            return match &inner.kind {
                ExprKind::Path(_) | ExprKind::Field(..) | ExprKind::Index(..) | ExprKind::Deref(_) | ExprKind::Method { .. } => self.place(inner),
                _ => {
                    let v = self.expr(inner);
                    self.bind_temp(v, &t, recv.line)
                }
            };
        }
        self.expr(recv)
    }

    pub fn std_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        let rt = self.ty(recv);
        let t = self.ty(e);
        // Consumers of a chain become loops.
        if matches!(rt, Ty::Iter(_) | Ty::Range(_)) && Self::is_terminal(name) {
            return self.terminal(e, recv, name, args);
        }
        if let Ty::Range(_) = rt {
            if matches!(name, "contains" | "len" | "is_empty")
                && let ExprKind::Range(lo, hi, inclusive) = &strip(recv).kind
            {
                let lo = lo.as_ref().map(|x| self.expr(x));
                let hi = hi.as_ref().map(|x| self.expr(x));
                if name != "contains" {
                    let (lo, mut hi) = (lo.unwrap_or_else(|| "0".into()), hi.unwrap_or_else(|| "0".into()));
                    if *inclusive {
                        hi = format!("{hi} + 1");
                    }
                    let n = format!("max({hi} - {}, 0)", paren(&lo));
                    return if name == "len" { n } else { format!("{n} == 0") };
                }
                let item = self.ty(&args[0]);
                let x = self.expr(&args[0]);
                let x = self.bind_temp(x, &item, line);
                let mut tests = vec![];
                if let Some(lo) = lo {
                    tests.push(format!("{x} >= {lo}"));
                }
                if let Some(hi) = hi {
                    tests.push(format!("{x} {} {hi}", if *inclusive { "<=" } else { "<" }));
                }
                return if tests.is_empty() { "true".into() } else { format!("({})", tests.join(" and ")) };
            }
        }
        if matches!(rt, Ty::Iter(_) | Ty::Range(_)) {
            self.error(line, format!("an iterator kept as a value ({name})"));
            return "0".into();
        }
        // Things any value has.
        match name {
            "clone" | "to_owned" | "cloned" | "copied" | "to_vec" if !matches!(rt, Ty::Option(_)) => {
                let v = self.expr(recv);
                return self.g.clone_value(&rt, &v);
            }
            "borrow" | "as_ref" | "as_mut" | "into" | "as_str" | "as_deref" if args.is_empty() => {
                if name == "into" && rt != t && !(rt == Ty::Str && t == Ty::Str) {
                    let v = self.expr(recv);
                    return match (&rt, &t) {
                        (Ty::Int(_), Ty::Int(_)) => v,
                        (Ty::Int(_), Ty::Float) => format!("float({v})"),
                        (Ty::Char, Ty::Str) => v,
                        _ => {
                            self.error(line, "this `into` conversion");
                            v
                        }
                    };
                }
                return self.expr(recv);
            }
            "to_string" => {
                let v = self.expr(recv);
                return self.display(&rt, &v, line);
            }
            "eq" | "ne" => {
                let v = self.operands_unowned(&[recv, &args[0]]);
                let eq = self.g.equal(&rt, &v[0], &v[1]);
                return if name == "eq" { eq } else { format!("not ({eq})") };
            }
            "lt" | "le" | "gt" | "ge" => {
                let v = self.operands_unowned(&[recv, &args[0]]);
                let c = self.g.compare(&rt, &v[0], &v[1]);
                let op = match name {
                    "lt" => "<",
                    "le" => "<=",
                    "gt" => ">",
                    _ => ">=",
                };
                return format!("{c} {op} 0");
            }
            "cmp" | "partial_cmp" => {
                let v = self.operands_unowned(&[recv, &args[0]]);
                return self.g.compare(&rt, &v[0], &v[1]);
            }
            _ => {}
        }
        match &rt {
            Ty::Vec(x) => self.vec_method(e, recv, name, args, &x.clone()),
            Ty::Str => self.str_method(e, recv, name, args),
            Ty::Char => self.char_method(e, recv, name, args),
            Ty::Int(k) => self.int_method(e, recv, name, args, *k),
            Ty::Float => self.float_method(e, recv, name, args),
            Ty::Bool => {
                let v = self.expr(recv);
                match name {
                    "then_some" | "then" => {
                        let out = self.fresh("then");
                        let ty = self.g.bt_type(&t, line);
                        self.line(format!("{out}: {ty} := none"));
                        let body = self.nested(|f| {
                            let x = if name == "then" { f.apply(&args[0], &[], line) } else { f.expr(&args[0]) };
                            f.line(format!("{out} = {x}"));
                            None
                        });
                        self.line(format!("if {v} {body}"));
                        out
                    }
                    _ => self.unsupported(line, name),
                }
            }
            Ty::Ordering => {
                let v = self.expr(recv);
                match name {
                    "reverse" => format!("(0 - {v})"),
                    "then" => {
                        let other = self.expr(&args[0]);
                        format!("if {v} != 0 {{ {v} }} else {{ {other} }}")
                    }
                    "then_with" => {
                        let v = self.bind_temp(v, &Ty::Ordering, line);
                        let body = self.nested(|f| Some(f.apply(&args[0], &[], line)));
                        format!("if {v} != 0 {{ {v} }} else {body}")
                    }
                    "is_lt" => format!("{v} < 0"),
                    "is_gt" => format!("{v} > 0"),
                    "is_eq" => format!("{v} == 0"),
                    _ => self.unsupported(line, name),
                }
            }
            Ty::Option(x) => self.option_method(e, recv, name, args, &x.clone()),
            Ty::Result(a, b) => self.result_method(e, recv, name, args, &a.clone(), &b.clone()),
            Ty::Map(k, v, _) => self.map_method(e, recv, name, args, &k.clone(), &v.clone()),
            Ty::Set(k, _) => self.set_method(e, recv, name, args, &k.clone()),
            Ty::Entry(..) => self.entry_method(e, recv, name, args),
            _ => self.unsupported(line, name),
        }
    }

    fn unsupported(&mut self, line: u32, name: &str) -> String {
        self.error(line, format!("the method {name} here"));
        "0".into()
    }

    /// Declares `name: type := value`.
    pub fn declare(&mut self, base: &str, t: &Ty, value: &str, line: u32) -> String {
        let n = self.fresh(base);
        let ty = self.g.bt_type(t, line);
        self.line(format!("{n}: {ty} := {value}"));
        n
    }

    fn args(&mut self, args: &[Expr]) -> Vec<String> {
        self.operands(&args.iter().collect::<Vec<_>>())
    }

    fn vec_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], x: &Ty) -> String {
        let line = e.line;
        let t = self.ty(e);
        let vt = Ty::Vec(Box::new(x.clone()));
        if matches!(name, "iter" | "iter_mut" | "into_iter" | "windows" | "chunks") {
            self.error(line, format!("an iterator kept as a value ({name})"));
            return "0".into();
        }
        let v = self.receiver(recv, name);
        let item_bt = self.g.bt_type(x, line);
        let list_bt = self.g.bt_type(&vt, line);
        match name {
            "len" => format!("len({v})"),
            "is_empty" => format!("len({v}) == 0"),
            "capacity" => format!("len({v})"),
            "push" => {
                let a = self.args(args);
                self.line(format!("{v}.push({})", a[0]));
                String::new()
            }
            "pop" => {
                let out = self.fresh("popped");
                let ot = self.g.bt_type(&t, line);
                self.line(format!("{out}: {ot} := pop({v})"));
                out
            }
            "get" | "get_mut" | "first" | "last" | "first_mut" | "last_mut" => {
                let at = match name {
                    "get" | "get_mut" => {
                        let a = self.expr(&args[0]);
                        self.bind_temp(a, &Ty::Int(IntTy::Usize), line)
                    }
                    "first" | "first_mut" => "0".into(),
                    _ => format!("len({v}) - 1"),
                };
                let ot = self.g.bt_type(&t, line);
                let out = self.fresh("found");
                self.line(format!("{out}: {ot} := none"));
                self.line(format!("if {at} >= 0 and {at} < len({v}) {{\n{out} = {v}[{at}]\n}}"));
                out
            }
            "contains" => {
                let a = self.expr(&args[0]);
                let a = self.bind_temp(a, x, line);
                if matches!(x, Ty::Int(_) | Ty::Bool | Ty::Str | Ty::Char | Ty::Float) {
                    format!("contains({v}, {a})")
                } else {
                    let eq = self.g.equal(x, "item", "wanted");
                    let n = self.g.helper_for("has", x, |_, n| {
                        format!("fn {n}(list: {list_bt}, wanted: {item_bt}) -> bool {{\nfor item in list {{\nif {eq} {{\nreturn true\n}}\n}}\nfalse\n}}")
                    });
                    format!("{n}({v}, {a})")
                }
            }
            "clear" => {
                let i = self.fresh("i");
                self.line(format!("for {i} in 0..len({v}) {{\nunused_{i} := pop({v})\n}}"));
                String::new()
            }
            "truncate" => {
                let a = self.args(args);
                let n = self.bind_temp(a[0].clone(), &Ty::Int(IntTy::Usize), line);
                self.line(format!("while len({v}) > {n} {{\nunused_cut := pop({v})\n}}"));
                String::new()
            }
            "insert" => {
                let a = self.args(args);
                let n = self.g.helper_for("insert", x, |_, n| {
                    format!("fn {n}(list: {list_bt}, at: int, item: {item_bt}) {{\nassert(at >= 0 and at <= len(list), \"insertion index is out of bounds\")\nlist.push(item)\nk := len(list) - 1\nwhile k > at {{\nlist[k] = list[k - 1]\nk -= 1\n}}\nlist[at] = item\n}}")
                });
                self.line(format!("{n}({v}, {}, {})", a[0], a[1]));
                String::new()
            }
            "remove" => {
                let a = self.args(args);
                let n = self.g.helper_for("remove", x, |_, n| {
                    format!("fn {n}(list: {list_bt}, at: int) -> {item_bt} {{\nitem := list[at]\nfor k in at..len(list) - 1 {{\nlist[k] = list[k + 1]\n}}\nunused_last := pop(list)\nitem\n}}")
                });
                format!("{n}({v}, {})", a[0])
            }
            "swap_remove" => {
                let a = self.args(args);
                let n = self.g.helper_for("swap_remove", x, |_, n| {
                    format!("fn {n}(list: {list_bt}, at: int) -> {item_bt} {{\nitem := list[at]\nlist[at] = list[len(list) - 1]\nunused_last := pop(list)\nitem\n}}")
                });
                format!("{n}({v}, {})", a[0])
            }
            "swap" => {
                let a = self.args(args);
                let i = self.bind_temp(a[0].clone(), &Ty::Int(IntTy::Usize), line);
                let j = self.bind_temp(a[1].clone(), &Ty::Int(IntTy::Usize), line);
                let tmp = self.fresh("swapped");
                self.line(format!("{tmp} := {v}[{i}]"));
                self.line(format!("{v}[{i}] = {v}[{j}]"));
                self.line(format!("{v}[{j}] = {tmp}"));
                String::new()
            }
            "extend" => {
                let target = v.clone();
                let src = &args[0];
                let stop = None;
                self.each(src, &stop, &mut |f, it| f.push_into(&target, &vt, &it, line));
                String::new()
            }
            "extend_from_slice" | "append" => {
                let other = self.expr(&args[0]);
                let other = self.bind_temp(other, &vt, line);
                let item = self.fresh("item");
                let value = self.g.clone_value(x, &item);
                self.line(format!("for {item} in {other} {{\n{v}.push({value})\n}}"));
                if name == "append" {
                    let i = self.fresh("i");
                    self.line(format!("for {i} in 0..len({other}) {{\nunused_{i} := pop({other})\n}}"));
                }
                String::new()
            }
            "resize" => {
                let a = self.args(args);
                let n = self.bind_temp(a[0].clone(), &Ty::Int(IntTy::Usize), line);
                let fill = self.bind_temp(a[1].clone(), x, line);
                let value = self.g.clone_value(x, &fill);
                self.line(format!("while len({v}) > {n} {{\nunused_cut := pop({v})\n}}"));
                self.line(format!("while len({v}) < {n} {{\n{v}.push({value})\n}}"));
                String::new()
            }
            "reverse" => {
                let n = self.g.helper_for("reverse", x, |_, n| {
                    format!("fn {n}(list: {list_bt}) {{\ni := 0\nj := len(list) - 1\nwhile i < j {{\nheld := list[i]\nlist[i] = list[j]\nlist[j] = held\ni += 1\nj -= 1\n}}\n}}")
                });
                self.line(format!("{n}({v})"));
                String::new()
            }
            "sort" | "sort_unstable" => {
                if matches!(*x, Ty::Int(k) if k != IntTy::U64) || matches!(*x, Ty::Str | Ty::Char) {
                    self.line(format!("sort({v})"));
                } else {
                    let c = self.g.compare(x, "a", "b");
                    let merge = self.merge_sort(x, line);
                    self.line(format!("{merge}({v}, fn(a: {item_bt}, b: {item_bt}) -> bool {{ {c} < 0 }})"));
                }
                String::new()
            }
            "sort_by" | "sort_unstable_by" | "sort_by_key" | "sort_unstable_by_key" => {
                let by_key = name.ends_with("_key");
                let key_ty = if by_key { self.returns(&args[0]) } else { Ty::Ordering };
                let ft = self.ty(strip(&args[0]));
                let f = self.expr(&args[0]);
                let by = self.declare("order", &ft, &f, line);
                let less = if by_key {
                    self.g.compare(&key_ty, &format!("{by}(a)"), &format!("{by}(b)"))
                } else {
                    format!("{by}(a, b)")
                };
                let merge = self.merge_sort(x, line);
                self.line(format!("{merge}({v}, fn(a: {item_bt}, b: {item_bt}) -> bool {{ {less} < 0 }})"));
                String::new()
            }
            "is_sorted" => {
                let out = self.fresh("sorted");
                let i = self.fresh("i");
                let c = self.g.compare(x, &format!("{v}[{i}]"), &format!("{v}[{i} - 1]"));
                self.line(format!("{out} := true"));
                self.line(format!("for {i} in 1..len({v}) {{\nif {c} < 0 {{\n{out} = false\n}}\n}}"));
                out
            }
            "dedup" => {
                let eq = self.g.equal(x, "list[i]", "list[n - 1]");
                let n = self.g.helper_for("dedup", x, |_, n| {
                    format!("fn {n}(list: {list_bt}) {{\nn := 0\nfor i in 0..len(list) {{\nif n == 0 or not ({eq}) {{\nlist[n] = list[i]\nn += 1\n}}\n}}\nwhile len(list) > n {{\nunused_cut := pop(list)\n}}\n}}")
                });
                self.line(format!("{n}({v})"));
                String::new()
            }
            "retain" => {
                let kept = self.counter("kept");
                let item = self.fresh("item");
                let x = x.clone();
                let body = self.nested(|f| {
                    let keep = f.apply(&args[0], &[Item::V(item.clone(), x.clone())], line);
                    f.line(format!("if {keep} {{\n{v}[{kept}] = {item}\n{kept} += 1\n}}"));
                    None
                });
                self.line(format!("for {item} in {v} {body}"));
                self.line(format!("while len({v}) > {kept} {{\nunused_cut := pop({v})\n}}"));
                String::new()
            }
            "split_at" => {
                let a = self.args(args);
                let at = self.bind_temp(a[0].clone(), &Ty::Int(IntTy::Usize), line);
                let pair = self.g.bt_type(&t, line);
                format!("{pair} {{ f0: slice({v}, 0, {at}), f1: slice({v}, {at}, len({v})) }}")
            }
            "starts_with" | "ends_with" => {
                let other = self.expr(&args[0]);
                let other = self.bind_temp(other, &vt, line);
                let part = if name == "starts_with" { format!("slice({v}, 0, len({other}))") } else { format!("slice({v}, len({v}) - len({other}), len({v}))") };
                let eq = self.g.equal(&vt, "a", "b");
                let n = self.g.helper_for("part_eq", x, |_, n| format!("fn {n}(a: {list_bt}, b: {list_bt}) -> bool {{\n{eq}\n}}"));
                let out = self.fresh("matches");
                self.line(format!("{out} := false"));
                self.line(format!("if len({other}) <= len({v}) {{\n{out} = {n}({part}, {other})\n}}"));
                out
            }
            "binary_search" => {
                let a = self.args(args);
                let c = self.g.compare(x, "list[mid]", "wanted");
                let rt = self.g.bt_type(&t, line);
                let n = self.g.helper_for("search", x, |_, n| {
                    format!("fn {n}(list: {list_bt}, wanted: {item_bt}) -> {rt} {{\nlow := 0\nhigh := len(list)\nwhile low < high {{\nmid := low + (high - low) / 2\nc := {c}\nif c < 0 {{\nlow = mid + 1\n}} else if c > 0 {{\nhigh = mid\n}} else {{\nreturn {rt} {{ ok: true, v: mid, e: none }}\n}}\n}}\n{rt} {{ ok: false, v: none, e: low }}\n}}")
                });
                format!("{n}({v}, {})", a[0])
            }
            "join" => {
                let a = self.args(args);
                format!("join({v}, {})", a[0])
            }
            "concat" => match x {
                Ty::Str => format!("join({v}, \"\")"),
                Ty::Vec(inner) => {
                    let it = self.g.bt_type(&Ty::Vec(inner.clone()), line);
                    let out = self.fresh("joined");
                    self.line(format!("{out}: {it} := []"));
                    let part = self.fresh("part");
                    let item = self.fresh("item");
                    self.line(format!("for {part} in {v} {{\nfor {item} in {part} {{\n{out}.push({item})\n}}\n}}"));
                    out
                }
                _ => self.unsupported(line, name),
            },
            _ => self.unsupported(line, name),
        }
    }

    /// A stable sort taking "comes before", as Rust's `sort_by` is stable.
    fn merge_sort(&mut self, x: &Ty, line: u32) -> String {
        let item = self.g.bt_type(x, line);
        let list = self.g.bt_type(&Ty::Vec(Box::new(x.clone())), line);
        let name = format!("sort_{}__", self.g.mangle(x));
        self.g.helper(name, |_, n| {
            format!("fn {n}(list: {list}, before: fn({item}, {item}) -> bool) {{\ncount := len(list)\nwork := copy(list)\nwidth := 1\nwhile width < count {{\nat := 0\nwhile at < count {{\nmid := min(at + width, count)\nend := min(at + 2 * width, count)\ni := at\nj := mid\nfor k in at..end {{\nif i < mid and (j >= end or not before(list[j], list[i])) {{\nwork[k] = list[i]\ni += 1\n}} else {{\nwork[k] = list[j]\nj += 1\n}}\n}}\nat += 2 * width\n}}\nfor k in 0..count {{\nlist[k] = work[k]\n}}\nwidth *= 2\n}}\n}}")
        })
    }

    fn str_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        let t = self.ty(e);
        if matches!(name, "chars" | "bytes" | "char_indices") {
            self.error(line, format!("an iterator kept as a value ({name})"));
            return "0".into();
        }
        let v = match name {
            "push" | "push_str" | "truncate" | "clear" | "pop" | "insert" => {
                let inner = strip(recv);
                self.place(inner)
            }
            _ => {
                let v = self.expr(recv);
                self.bind_temp(v, &Ty::Str, line)
            }
        };
        if args.iter().any(|a| matches!(self.ty(a), Ty::Fn(..))) {
            self.error(line, format!("{name} with a closure as the pattern"));
            return "0".into();
        }
        let a: Vec<String> = self.args(args).into_iter().enumerate().map(|(i, x)| {
            let ty = self.ty(&args[i]);
            self.bind_temp(x, &ty, line)
        }).collect();
        let starts = |f: &mut Self| {
            f.g.helper("starts_with__".into(), |_, n| format!("fn {n}(s: str, p: str) -> bool {{\nlen(s) >= len(p) and slice(s, 0, len(p)) == p\n}}"))
        };
        let ends = |f: &mut Self| {
            f.g.helper("ends_with__".into(), |_, n| format!("fn {n}(s: str, p: str) -> bool {{\nif len(s) < len(p) {{\nreturn false\n}}\nslice(s, len(s) - len(p), len(s)) == p\n}}"))
        };
        match name {
            "len" => format!("len({v})"),
            "is_empty" => format!("len({v}) == 0"),
            "push" | "push_str" => {
                self.line(format!("{v} = {v} + {}", a[0]));
                String::new()
            }
            "clear" => {
                self.line(format!("{v} = \"\""));
                String::new()
            }
            "truncate" => {
                self.line(format!("if {} < len({v}) {{\n{v} = slice({v}, 0, {})\n}}", a[0], a[0]));
                String::new()
            }
            "insert" => {
                self.line(format!("{v} = slice({v}, 0, {}) + {} + slice({v}, {}, len({v}))", a[0], a[1], a[0]));
                String::new()
            }
            "pop" => {
                let out = self.fresh("popped");
                self.line(format!("{out}: str? := none"));
                let c = self.fresh("c");
                let last = self.fresh("last");
                self.line(format!("if len({v}) > 0 {{\n{last} := \"\"\nfor {c} in {v} {{\n{last} = {c}\n}}\n{out} = {last}\n{v} = slice({v}, 0, len({v}) - len({last}))\n}}"));
                out
            }
            "trim" => format!("trim({v})"),
            "trim_start" | "trim_end" => {
                let n = self.g.helper(format!("{name}__"), |_, n| {
                    let body = if name == "trim_start" {
                        "i := 0\nwhile i < len(s) and (s[i] == 32 or (s[i] >= 9 and s[i] <= 13)) {\ni += 1\n}\nslice(s, i, len(s))"
                    } else {
                        "i := len(s)\nwhile i > 0 and (s[i - 1] == 32 or (s[i - 1] >= 9 and s[i - 1] <= 13)) {\ni -= 1\n}\nslice(s, 0, i)"
                    };
                    format!("fn {n}(s: str) -> str {{\n{body}\n}}")
                });
                format!("{n}({v})")
            }
            "trim_matches" => {
                let s = starts(self);
                let en = ends(self);
                let n = self.g.helper("trim_matches__".into(), |_, n| {
                    format!("fn {n}(s: str, p: str) -> str {{\nout := s\nif len(p) == 0 {{\nreturn out\n}}\nwhile {s}(out, p) {{\nout = slice(out, len(p), len(out))\n}}\nwhile {en}(out, p) {{\nout = slice(out, 0, len(out) - len(p))\n}}\nout\n}}")
                });
                format!("{n}({v}, {})", a[0])
            }
            "to_uppercase" | "to_ascii_uppercase" => format!("upper({v})"),
            "to_lowercase" | "to_ascii_lowercase" => format!("lower({v})"),
            "eq_ignore_ascii_case" => format!("lower({v}) == lower({})", a[0]),
            "contains" => format!("contains({v}, {})", a[0]),
            "starts_with" => format!("{}({v}, {})", starts(self), a[0]),
            "ends_with" => format!("{}({v}, {})", ends(self), a[0]),
            "find" => {
                let out = self.fresh("found");
                let at = self.fresh("at");
                self.line(format!("{out}: int? := none"));
                self.line(format!("{at} := find({v}, {})", a[0]));
                self.line(format!("if {at} >= 0 {{\n{out} = {at}\n}}"));
                out
            }
            "rfind" => {
                let n = self.g.helper("rfind__".into(), |_, n| {
                    format!("fn {n}(s: str, p: str) -> int? {{\nk := len(s) - len(p)\nwhile k >= 0 {{\nif slice(s, k, k + len(p)) == p {{\nreturn k\n}}\nk -= 1\n}}\nnone\n}}")
                });
                format!("{n}({v}, {})", a[0])
            }
            "replace" => {
                if a[0] == "\"\"" {
                    return self.unsupported(line, "replace of an empty pattern");
                }
                format!("join(split({v}, {}), {})", a[0], a[1])
            }
            "split" => format!("split({v}, {})", a[0]),
            "split_whitespace" => format!("words({v})"),
            "lines" => format!("lines({v})"),
            "splitn" => {
                let n = self.g.helper("splitn__".into(), |_, n| {
                    format!("fn {n}(s: str, count: int, p: str) -> [str] {{\nparts := split(s, p)\nif len(parts) <= count {{\nreturn parts\n}}\nout: [str] := []\nif count == 0 {{\nreturn out\n}}\nfor i in 0..count - 1 {{\nout.push(parts[i])\n}}\nout.push(join(slice(parts, count - 1, len(parts)), p))\nout\n}}")
                });
                format!("{n}({v}, {}, {})", a[0], a[1])
            }
            "repeat" => format!("repeat({v}, {})", a[0]),
            "as_bytes" | "into_bytes" => {
                let n = self.bytes_of();
                format!("{n}({v})")
            }
            "strip_prefix" | "strip_suffix" => {
                let test = if name == "strip_prefix" { starts(self) } else { ends(self) };
                let out = self.fresh("stripped");
                self.line(format!("{out}: str? := none"));
                let part = if name == "strip_prefix" { format!("slice({v}, len({}), len({v}))", a[0]) } else { format!("slice({v}, 0, len({v}) - len({}))", a[0]) };
                self.line(format!("if {test}({v}, {}) {{\n{out} = {part}\n}}", a[0]));
                out
            }
            "split_once" | "rsplit_once" => {
                let Ty::Option(pair) = &t else { return "0".into() };
                let pair_bt = self.g.bt_type(pair, line);
                let out = self.fresh("halves");
                let at = self.fresh("at");
                self.line(format!("{out}: {pair_bt}? := none"));
                if name == "split_once" {
                    self.line(format!("{at} := find({v}, {})", a[0]));
                } else {
                    let p = &a[0];
                    self.line(format!("{at} := len({v}) - len({p})\nwhile {at} >= 0 and slice({v}, {at}, {at} + len({p})) != {p} {{\n{at} -= 1\n}}"));
                }
                self.line(format!("if {at} >= 0 {{\n{out} = {pair_bt} {{ f0: slice({v}, 0, {at}), f1: slice({v}, {at} + len({}), len({v})) }}\n}}", a[0]));
                out
            }
            "cmp" => self.g.compare(&Ty::Str, &v, &a[0]),
            "is_char_boundary" => format!("({} == len({v}) or (({v}[{}] & 192) != 128))", a[0], a[0]),
            "parse" => {
                let Ty::Result(ok, _) = &t else { return "0".into() };
                let n = self.parser_for(ok, &t, line);
                format!("{n}({v})")
            }
            _ => self.unsupported(line, name),
        }
    }

    fn parser_for(&mut self, ok: &Ty, result: &Ty, line: u32) -> String {
        let rt = self.g.bt_type(result, line);
        let float = *ok == Ty::Float;
        let (error, kinds) = if float { ("ParseFloatError", "FloatErrorKind") } else { ("ParseIntError", "IntErrorKind") };
        let (Some(error), Some(kinds)) = (self.g.prog.std_adt(error), self.g.prog.std_adt(kinds)) else {
            self.error(line, "parsing into this type");
            return "parse".into();
        };
        let fail: Vec<String> = (0..if float { 2 } else { 4 })
            .map(|i| {
                let kind = self.construct(kinds, &[], Some(i), &[], line);
                let value = self.construct(error, &[], None, &[kind], line);
                format!("return {rt} {{ ok: false, v: none, e: {value} }}")
            })
            .collect();
        match ok {
            Ty::Int(k) => {
                let k = *k;
                let (empty, digit, big, small) = (&fail[0], &fail[1], &fail[2], &fail[3]);
                let signed = if k.signed() { "s[0] == 43 or s[0] == 45" } else { "s[0] == 43" };
                let (lo, hi) = (k.min().max(i64::MIN as i128) as i64, k.max().min(i64::MAX as i128) as i64);
                let range = if k.bits() == 64 { String::new() } else { format!("if x > {hi} {{\n{big}\n}}\nif x < {} {{\n{small}\n}}\n", number(lo)) };
                self.g.helper(format!("parse_{}__", k.name()), |_, n| {
                    format!("fn {n}(s: str) -> {rt} {{\nif len(s) == 0 {{\n{empty}\n}}\ni := 0\nif {signed} {{\ni = 1\n}}\nif i == len(s) {{\n{digit}\n}}\nfor j in i..len(s) {{\nif s[j] < 48 or s[j] > 57 {{\n{digit}\n}}\n}}\nmatch int(s) {{\nnone => {{\nif s[0] == 45 {{\n{small}\n}}\n{big}\n}}\nx => {{\n{range}{rt} {{ ok: true, v: x, e: none }}\n}}\n}}\n}}")
                })
            }
            Ty::Float => {
                let (empty, bad) = (&fail[0], &fail[1]);
                self.g.helper("parse_f64__".into(), |_, n| {
                    format!("fn {n}(s: str) -> {rt} {{\nif len(s) == 0 {{\n{empty}\n}}\nif s[0] == 32 or s[len(s) - 1] == 32 {{\n{bad}\n}}\nmatch float(s) {{\nnone => {{\n{bad}\n}}\nx => {{\n{rt} {{ ok: true, v: x, e: none }}\n}}\n}}\n}}")
                })
            }
            _ => {
                self.error(line, "parsing into this type");
                "parse".into()
            }
        }
    }

    fn char_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        let v = self.expr(recv);
        let v = self.bind_temp(v, &Ty::Char, line);
        let class = |f: &mut Self, which: &str, test: &str| {
            let test = test.to_string();
            f.g.helper(format!("{which}__"), |_, n| format!("fn {n}(c: str) -> bool {{\nb := ord(c)\n{test}\n}}"))
        };
        const ALPHA: &str = "(b >= 65 and b <= 90) or (b >= 97 and b <= 122)";
        match name {
            "is_alphabetic" | "is_ascii_alphabetic" => format!("{}({v})", class(self, "is_alpha", ALPHA)),
            "is_numeric" | "is_ascii_digit" => format!("({v} >= \"0\" and {v} <= \"9\")"),
            "is_alphanumeric" | "is_ascii_alphanumeric" => format!("{}({v})", class(self, "is_alnum", &format!("{ALPHA} or (b >= 48 and b <= 57)"))),
            "is_uppercase" | "is_ascii_uppercase" => format!("({v} >= \"A\" and {v} <= \"Z\")"),
            "is_lowercase" | "is_ascii_lowercase" => format!("({v} >= \"a\" and {v} <= \"z\")"),
            "is_whitespace" | "is_ascii_whitespace" => format!("{}({v})", class(self, "is_space", "b == 32 or (b >= 9 and b <= 13)")),
            "is_ascii_punctuation" => format!("{}({v})", class(self, "is_punct", "(b >= 33 and b <= 47) or (b >= 58 and b <= 64) or (b >= 91 and b <= 96) or (b >= 123 and b <= 126)")),
            "is_ascii" => format!("ord({v}) < 128"),
            "to_ascii_uppercase" => format!("upper({v})"),
            "to_ascii_lowercase" => format!("lower({v})"),
            "len_utf8" => format!("len({v})"),
            "cmp" => {
                let other = self.expr(&args[0]);
                self.g.compare(&Ty::Char, &v, &other)
            }
            "is_digit" | "to_digit" => {
                let radix = self.expr(&args[0]);
                let n = self.g.helper("to_digit__".into(), |_, n| {
                    format!("fn {n}(c: str, radix: int) -> int? {{\nb := ord(c)\nd := 99\nif b >= 48 and b <= 57 {{\nd = b - 48\n}}\nif b >= 97 and b <= 122 {{\nd = b - 87\n}}\nif b >= 65 and b <= 90 {{\nd = b - 55\n}}\nif d < radix {{\nd\n}} else {{\nnone\n}}\n}}")
                });
                if name == "is_digit" { format!("({n}({v}, {radix}) != none)") } else { format!("{n}({v}, {radix})") }
            }
            _ => self.unsupported(line, name),
        }
    }

    fn int_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], k: IntTy) -> String {
        let line = e.line;
        let t = self.ty(e);
        let kt = Ty::Int(k);
        let v = self.expr(recv);
        let v = self.bind_temp(v, &kt, line);
        let a: Vec<String> = self.args(args).into_iter().map(|x| self.bind_temp(x, &kt, line)).collect();
        let one = a.first().cloned().unwrap_or_default();
        let narrow = k.bits() < 64;
        match name {
            "abs" => {
                if narrow { self.g.checked(k, &format!("abs({v})")) } else { format!("abs({v})") }
            }
            "unsigned_abs" => format!("if {v} < 0 {{ wsub(0, {v}) }} else {{ {v} }}"),
            "pow" => {
                if narrow { self.g.checked(k, &format!("{v} ** {one}")) } else { format!("({v} ** {one})") }
            }
            "min" | "max" => {
                if k == IntTy::U64 {
                    let test = if name == "min" { format!("ult({one}, {v})") } else { format!("ult({v}, {one})") };
                    format!("if {test} {{ {one} }} else {{ {v} }}")
                } else {
                    format!("{name}({v}, {one})")
                }
            }
            "clamp" => {
                self.line(format!("assert({} <= {}, \"clamp: min > max\")", a[0], a[1]));
                format!("min(max({v}, {}), {})", a[0], a[1])
            }
            "wrapping_add" => self.g.wrap(k, &format!("wadd({v}, {one})")),
            "wrapping_sub" => self.g.wrap(k, &format!("wsub({v}, {one})")),
            "wrapping_mul" => self.g.wrap(k, &format!("wmul({v}, {one})")),
            "wrapping_neg" => self.g.wrap(k, &format!("wsub(0, {v})")),
            "wrapping_shl" => self.g.wrap(k, &format!("{v} << ({one} & {})", k.bits() - 1)),
            "wrapping_shr" => {
                let by = format!("({one} & {})", k.bits() - 1);
                if k.signed() { format!("({v} >> {by})") } else { format!("ushr({v}, {by})") }
            }
            "rotate_left" | "rotate_right" => {
                let bits = k.bits();
                let mask = if narrow { format!("{v} & {}", (1i64 << bits) - 1) } else { v.clone() };
                let (l, r) = if name == "rotate_left" { (format!("({one} % {bits})"), format!("(({bits} - {one} % {bits}) % {bits})")) } else { (format!("(({bits} - {one} % {bits}) % {bits})"), format!("({one} % {bits})")) };
                self.g.wrap(k, &format!("(({mask}) << {l}) | ushr({mask}, {r})"))
            }
            "checked_add" | "checked_sub" | "checked_mul" | "checked_div" | "checked_rem" | "checked_pow" | "saturating_add" | "saturating_sub" | "saturating_mul" => {
                let op = name.split('_').nth(1).unwrap();
                let checked = self.checked_op(k, if op == "pow" { "pow" } else { op });
                if name.starts_with("checked") {
                    format!("{checked}({v}, {one})")
                } else {
                    // Which end it ran off.
                    let up = match op {
                        "add" => format!("{one} > 0"),
                        "sub" => format!("{one} < 0"),
                        _ => format!("({v} < 0) == ({one} < 0)"),
                    };
                    let (lo, hi) = if k == IntTy::U64 || k == IntTy::Usize { ("0".to_string(), "-1".to_string()) } else { (number(k.min() as i64), number(k.max() as i64)) };
                    let out = self.fresh("saturated");
                    let ov = self.fresh("result");
                    self.line(format!("{ov}: int? := {checked}({v}, {one})"));
                    let end = if k.signed() { format!("if {up} {{ {hi} }} else {{ {lo} }}") } else if op == "sub" { lo } else { hi };
                    self.line(format!("{out} := {ov} ?? {end}"));
                    out
                }
            }
            "rem_euclid" | "div_euclid" => {
                let n = self.g.helper(format!("{name}__"), |_, n| {
                    let body = if name == "rem_euclid" {
                        "r := a % b\nif r < 0 {\nif b < 0 {\nr - b\n} else {\nr + b\n}\n} else {\nr\n}"
                    } else {
                        "q := a / b\nif a % b < 0 {\nif b > 0 {\nq - 1\n} else {\nq + 1\n}\n} else {\nq\n}"
                    };
                    format!("fn {n}(a: int, b: int) -> int {{\n{body}\n}}")
                });
                format!("{n}({v}, {one})")
            }
            "signum" => format!("if {v} > 0 {{ 1 }} else if {v} < 0 {{ -1 }} else {{ 0 }}"),
            "is_positive" => format!("{v} > 0"),
            "is_negative" => format!("{v} < 0"),
            "is_power_of_two" => format!("({v} != 0 and ({v} & wsub({v}, 1)) == 0)"),
            "abs_diff" => format!("if {v} > {one} {{ wsub({v}, {one}) }} else {{ wsub({one}, {v}) }}"),
            "count_ones" | "count_zeros" | "leading_zeros" | "trailing_zeros" => {
                let n = self.g.helper(format!("{name}__"), |_, n| {
                    let body = match name {
                        "count_ones" | "count_zeros" => {
                            let tail = if name == "count_ones" { "count" } else { "width - count" };
                            format!("count := 0\nfor i in 0..width {{\ncount += ushr(x, i) & 1\n}}\n{tail}")
                        }
                        "leading_zeros" => "for i in 0..width {\nif (ushr(x, width - 1 - i) & 1) != 0 {\nreturn i\n}\n}\nwidth".to_string(),
                        _ => "for i in 0..width {\nif (ushr(x, i) & 1) != 0 {\nreturn i\n}\n}\nwidth".to_string(),
                    };
                    format!("fn {n}(x: int, width: int) -> int {{\n{body}\n}}")
                });
                format!("{n}({v}, {})", k.bits())
            }
            _ => {
                let _ = t;
                self.unsupported(line, name)
            }
        }
    }

    /// `checked_*`: the result, or `none` when it does not fit.
    fn checked_op(&mut self, k: IntTy, op: &str) -> String {
        let name = format!("checked_{op}_{}__", k.name());
        let wide = k.bits() == 64;
        let (lo, hi) = (k.min().max(i64::MIN as i128) as i64, k.max().min(i64::MAX as i128) as i64);
        let fit = if wide { "r".to_string() } else { format!("if r < {lo} or r > {hi} {{\nreturn none\n}}\nr") };
        let body = match (op, wide, k.signed()) {
            ("add", true, true) => "r := wadd(a, b)\nif ((a ^ r) & (b ^ r)) < 0 {\nreturn none\n}\nr".to_string(),
            ("add", true, false) => "r := wadd(a, b)\nif ult(r, a) {\nreturn none\n}\nr".into(),
            ("sub", true, true) => "r := wsub(a, b)\nif ((a ^ b) & (a ^ r)) < 0 {\nreturn none\n}\nr".into(),
            ("sub", true, false) => "if ult(a, b) {\nreturn none\n}\nwsub(a, b)".into(),
            ("mul", true, true) => "r := wmul(a, b)\nif mulh(a, b) != (r >> 63) {\nreturn none\n}\nr".into(),
            ("mul", _, false) if wide => "if umulh(a, b) != 0 {\nreturn none\n}\nwmul(a, b)".into(),
            ("add", false, _) => format!("r := a + b\n{fit}"),
            ("sub", false, _) => format!("r := a - b\n{fit}"),
            ("mul", false, true) => format!("r := a * b\n{fit}"),
            ("mul", false, false) => format!("if umulh(a, b) != 0 {{\nreturn none\n}}\nr := wmul(a, b)\nif r < 0 or r > {hi} {{\nreturn none\n}}\nr"),
            ("div", _, signed) | ("rem", _, signed) => {
                let sym = if op == "div" { "/" } else { "%" };
                if signed {
                    let min = number(k.min() as i64);
                    format!("if b == 0 or (b == -1 and a == {min}) {{\nreturn none\n}}\na {sym} b")
                } else if wide {
                    format!("if b == 0 {{\nreturn none\n}}\nu{}(a, b)", if op == "div" { "div" } else { "rem" })
                } else {
                    format!("if b == 0 {{\nreturn none\n}}\na {sym} b")
                }
            }
            _ => {
                let mul = self.checked_op(k, "mul");
                format!("r := 1\nfor i in 0..b {{\nmatch {mul}(r, a) {{\nnone => {{\nreturn none\n}}\nnext => {{\nr = next\n}}\n}}\n}}\nr")
            }
        };
        self.g.helper(name, |_, n| format!("fn {n}(a: int, b: int) -> int? {{\n{body}\n}}"))
    }

    fn float_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        let v = self.expr(recv);
        let v = self.bind_temp(v, &Ty::Float, line);
        let a: Vec<String> = self.args(args).into_iter().map(|x| {
            let t = if name == "powi" { Ty::Int(IntTy::I32) } else { Ty::Float };
            self.bind_temp(x, &t, line)
        }).collect();
        let one = a.first().cloned().unwrap_or_default();
        match name {
            "sqrt" | "abs" | "floor" | "ceil" | "round" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "exp" | "log2" | "log10" => format!("{name}({v})"),
            "ln" => format!("log({v})"),
            "log" => format!("(log({v}) / log({one}))"),
            "atan2" => format!("atan2({v}, {one})"),
            "powf" => format!("pow({v}, {one})"),
            "powi" => {
                let n = self.g.helper("powi__".into(), |_, n| {
                    // Square and multiply, as compiled Rust does.
                    format!("fn {n}(x: float, n: int) -> float {{\nbase := x\nk := n\nr := 1.0\nwhile true {{\nif (k & 1) != 0 {{\nr = r * base\n}}\nk = k / 2\nif k == 0 {{\nbreak\n}}\nbase = base * base\n}}\nif n < 0 {{\n1.0 / r\n}} else {{\nr\n}}\n}}")
                });
                format!("{n}({v}, {one})")
            }
            "hypot" => format!("sqrt({v} * {v} + {one} * {one})"),
            "trunc" => format!("if {v} < 0.0 {{ ceil({v}) }} else {{ floor({v}) }}"),
            "fract" => format!("({v} - if {v} < 0.0 {{ ceil({v}) }} else {{ floor({v}) }})"),
            "min" => format!("if {v} != {v} {{ {one} }} else if {one} < {v} {{ {one} }} else {{ {v} }}"),
            "max" => format!("if {v} != {v} {{ {one} }} else if {one} > {v} {{ {one} }} else {{ {v} }}"),
            "clamp" => {
                self.line(format!("assert({} <= {}, \"clamp: min > max\")", a[0], a[1]));
                format!("if {v} < {} {{ {} }} else if {v} > {} {{ {} }} else {{ {v} }}", a[0], a[0], a[1], a[1])
            }
            "signum" => format!("if {v} != {v} {{ {v} }} else if bits({v}) < 0 {{ -1.0 }} else {{ 1.0 }}"),
            "to_degrees" => format!("({v} * {})", float_text(180.0 / std::f64::consts::PI)),
            "to_radians" => format!("({v} * {})", float_text(std::f64::consts::PI / 180.0)),
            "is_nan" => format!("({v} != {v})"),
            "is_infinite" => format!("({v} == 1.0 / 0.0 or {v} == -1.0 / 0.0)"),
            "is_finite" => format!("({v} - {v} == 0.0)"),
            "total_cmp" => {
                let n = self.g.helper("total_cmp__".into(), |_, n| {
                    format!("fn {n}(a: float, b: float) -> int {{\nx := bits(a)\ny := bits(b)\nx = x ^ ushr(x >> 63, 1)\ny = y ^ ushr(y >> 63, 1)\nif x < y {{\n-1\n}} else if x == y {{\n0\n}} else {{\n1\n}}\n}}")
                });
                format!("{n}({v}, {one})")
            }
            "partial_cmp" => {
                let n = self.g.helper("partial_cmp__".into(), |_, n| {
                    format!("fn {n}(a: float, b: float) -> int? {{\nif a < b {{\n-1\n}} else if a == b {{\n0\n}} else if a > b {{\n1\n}} else {{\nnone\n}}\n}}")
                });
                format!("{n}({v}, {one})")
            }
            _ => self.unsupported(line, name),
        }
    }

    fn option_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], x: &Ty) -> String {
        let line = e.line;
        let t = self.ty(e);
        let ot = Ty::Option(Box::new(x.clone()));
        if name == "take" {
            let place = self.place(strip(recv));
            let out = self.declare("taken", &ot, &place, line);
            self.line(format!("{place} = none"));
            return out;
        }
        let v = self.receiver(recv, name);
        let v = if is_atom(&v) { v } else { self.declare("maybe", &ot, &v, line) };
        let never = |f: &mut Self, why: &str| f.never(x, why, line);
        let x = x.clone();
        let payload = |f: &mut Self| {
            let n = f.never(&x, "no value", line);
            format!("({v} ?? {n})")
        };
        match name {
            "is_some" => format!("{v} != none"),
            "is_none" => format!("{v} == none"),
            "unwrap" | "expect" => {
                let why = match args.first().map(|a| &a.kind) {
                    Some(ExprKind::Lit(Lit::Str(s))) => s.clone(),
                    _ => "called `Option::unwrap()` on a `None` value".to_string(),
                };
                if t == Ty::Unit {
                    self.line(format!("assert({v} != none, {})", quote(&why)));
                    return String::new();
                }
                let n = never(self, &why);
                format!("({v} ?? {n})")
            }
            "unwrap_or" => {
                let d = self.args(args);
                let d = self.bind_temp(d[0].clone(), &t, line);
                format!("({v} ?? {d})")
            }
            "unwrap_or_default" => {
                let z = self.g.zero(&t, line);
                format!("({v} ?? {z})")
            }
            "clone" | "cloned" | "copied" => self.g.clone_value(&ot, &v),
            "as_ref" | "as_mut" | "as_deref" => v,
            "unwrap_or_else" | "map" | "and_then" | "filter" | "ok_or" | "ok_or_else" | "map_or" | "or" | "or_else" | "is_some_and" => {
                let out = self.fresh("result");
                let inner = payload(self);
                match name {
                    "unwrap_or_else" => {
                        let body = self.nested(|f| Some(f.apply(&args[0], &[], line)));
                        format!("if {v} == none {body} else {{ {inner} }}")
                    }
                    "map" | "and_then" => {
                        let unit = matches!(&t, Ty::Option(u) if **u == Ty::Unit);
                        if unit {
                            let body = self.nested(|f| {
                                f.apply_temp(&args[0], &[Item::V(inner.clone(), x.clone())], &Ty::Unit, line);
                                None
                            });
                            self.line(format!("if {v} != none {body}"));
                            return "none".into();
                        }
                        let ty = self.g.bt_type(&t, line);
                        self.line(format!("{out}: {ty} := none"));
                        let body = self.nested(|f| {
                            let held = f.fresh("held");
                            f.line(format!("{held} := {inner}"));
                            let r = f.apply(&args[0], &[Item::V(held, x.clone())], line);
                            f.line(format!("{out} = {r}"));
                            None
                        });
                        self.line(format!("if {v} != none {body}"));
                        out
                    }
                    "filter" | "is_some_and" => {
                        if name == "filter" {
                            let ty = self.g.bt_type(&t, line);
                            self.line(format!("{out}: {ty} := none"));
                        } else {
                            self.line(format!("{out} := false"));
                        }
                        let body = self.nested(|f| {
                            let held = f.fresh("held");
                            f.line(format!("{held} := {inner}"));
                            let r = f.apply(&args[0], &[Item::V(held, x.clone())], line);
                            if name == "filter" {
                                f.line(format!("if {r} {{\n{out} = {v}\n}}"));
                            } else {
                                f.line(format!("{out} = {r}"));
                            }
                            None
                        });
                        self.line(format!("if {v} != none {body}"));
                        out
                    }
                    "ok_or" | "ok_or_else" => {
                        let rt = self.g.bt_type(&t, line);
                        let eager = if name == "ok_or" {
                            let a = self.args(args);
                            let et = self.ty(&args[0]);
                            Some(self.bind_temp(a[0].clone(), &et, line))
                        } else {
                            None
                        };
                        let body = self.nested(|f| {
                            let err = match &eager {
                                Some(e) => e.clone(),
                                None => f.apply(&args[0], &[], line),
                            };
                            Some(format!("{rt} {{ ok: false, v: none, e: {err} }}"))
                        });
                        format!("if {v} == none {body} else {{ {rt} {{ ok: true, v: {inner}, e: none }} }}")
                    }
                    "map_or" => {
                        let d = self.args(&args[..1]);
                        let d = self.bind_temp(d[0].clone(), &t, line);
                        let body = self.nested(|f| {
                            let held = f.fresh("held");
                            f.line(format!("{held} := {inner}"));
                            Some(f.apply(&args[1], &[Item::V(held, x.clone())], line))
                        });
                        format!("if {v} == none {{ {d} }} else {body}")
                    }
                    "or" => {
                        let d = self.args(args);
                        let d = self.declare("other", &ot, &d[0], line);
                        format!("if {v} == none {{ {d} }} else {{ {v} }}")
                    }
                    _ => {
                        let body = self.nested(|f| Some(f.apply(&args[0], &[], line)));
                        format!("if {v} == none {body} else {{ {v} }}")
                    }
                }
            }
            _ => self.unsupported(line, name),
        }
    }

    fn result_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], a: &Ty, b: &Ty) -> String {
        let line = e.line;
        let t = self.ty(e);
        let v = self.expr(recv);
        let rt = Ty::Result(Box::new(a.clone()), Box::new(b.clone()));
        let v = self.bind_temp(v, &rt, line);
        let get = |f: &mut Self, field: &str, t: &Ty, why: &str| {
            if *t == Ty::Unit {
                return "0".to_string();
            }
            let n = f.never(t, why, line);
            format!("({v}.{field} ?? {n})")
        };
        match name {
            "is_ok" => format!("{v}.ok"),
            "is_err" => format!("not {v}.ok"),
            "unwrap" | "expect" | "unwrap_err" => {
                let why = match args.first().map(|x| &x.kind) {
                    Some(ExprKind::Lit(Lit::Str(s))) => s.clone(),
                    _ => format!("called `Result::{name}()` on the other variant"),
                };
                let (test, field, ty) = if name == "unwrap_err" { (format!("not {v}.ok"), "e", b) } else { (format!("{v}.ok"), "v", a) };
                self.line(format!("assert({test}, {})", quote(&why)));
                if *ty == Ty::Unit {
                    return String::new();
                }
                get(self, field, ty, &why)
            }
            "unwrap_or" => {
                let d = self.args(args);
                let d = self.bind_temp(d[0].clone(), &t, line);
                format!("({v}.v ?? {d})")
            }
            "unwrap_or_default" => {
                let z = self.g.zero(&t, line);
                format!("({v}.v ?? {z})")
            }
            "unwrap_or_else" => {
                let err = get(self, "e", b, "no error");
                let b = b.clone();
                let body = self.nested(|f| {
                    let held = f.fresh("held");
                    f.line(format!("{held} := {err}"));
                    Some(f.apply(&args[0], &[Item::V(held, b.clone())], line))
                });
                let ok = get(self, "v", a, "no value");
                format!("if {v}.ok {{ {ok} }} else {body}")
            }
            "clone" => self.g.clone_value(&rt, &v),
            "ok" => {
                let ty = self.g.bt_type(&t, line);
                let out = self.fresh("value");
                self.line(format!("{out}: {ty} := {v}.v"));
                out
            }
            "err" => {
                let ty = self.g.bt_type(&t, line);
                let out = self.fresh("error");
                self.line(format!("{out}: {ty} := {v}.e"));
                out
            }
            "map" | "map_err" | "and_then" => {
                let out_bt = self.g.bt_type(&t, line);
                let on_ok = name != "map_err";
                let (field, from) = if on_ok { ("v", a.clone()) } else { ("e", b.clone()) };
                let value = get(self, field, &from, "no value");
                let body = self.nested(|f| {
                    let held = f.fresh("held");
                    f.line(format!("{held} := {value}"));
                    let r = f.apply(&args[0], &[Item::V(held, from.clone())], line);
                    Some(match name {
                        "map" => format!("{out_bt} {{ ok: true, v: {}, e: none }}", if r.is_empty() { "0".to_string() } else { r }),
                        "map_err" => format!("{out_bt} {{ ok: false, v: none, e: {r} }}"),
                        _ => r,
                    })
                });
                let keep = match name {
                    "map_err" => format!("{out_bt} {{ ok: true, v: {v}.v, e: none }}"),
                    _ => format!("{out_bt} {{ ok: false, v: none, e: {v}.e }}"),
                };
                if on_ok {
                    format!("if {v}.ok {body} else {{ {keep} }}")
                } else {
                    format!("if {v}.ok {{ {keep} }} else {body}")
                }
            }
            _ => self.unsupported(line, name),
        }
    }

    fn map_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], k: &Ty, val: &Ty) -> String {
        let line = e.line;
        let t = self.ty(e);
        if matches!(name, "keys" | "values" | "values_mut" | "iter" | "iter_mut" | "into_iter") {
            self.error(line, format!("an iterator kept as a value ({name})"));
            return "0".into();
        }
        let v = self.receiver(recv, name);
        let mt = self.ty(recv);
        match name {
            "len" => format!("len({v})"),
            "is_empty" => format!("len({v}) == 0"),
            "clone" => self.g.clone_value(&mt, &v),
            "entry" => {
                self.error(line, "an entry kept as a value");
                "0".into()
            }
            "clear" => {
                let key = self.fresh("key");
                self.line(format!("for {key} in keys({v}) {{\nunused_{key} := remove({v}, {key})\n}}"));
                String::new()
            }
            "extend" => {
                let target = v.clone();
                let stop = None;
                self.each(&args[0], &stop, &mut |f, it| f.push_into(&target, &mt, &it, line));
                String::new()
            }
            _ => {
                let a = self.args(args);
                let key = self.bind_temp(a[0].clone(), k, line);
                match name {
                    "contains_key" => format!("contains({v}, {key})"),
                    "insert" => {
                        let value = a[1].clone();
                        if self.discard == Some(e.id) {
                            self.line(format!("{v}[{key}] = {value}"));
                            return String::new();
                        }
                        let value = self.bind_temp(value, val, line);
                        let out = self.old_value(&v, &key, &t, line);
                        self.line(format!("{v}[{key}] = {value}"));
                        out
                    }
                    "get" | "get_mut" => self.old_value(&v, &key, &t, line),
                    "remove" => {
                        if self.discard == Some(e.id) {
                            let gone = self.fresh("gone");
                            self.line(format!("unused_{gone} := remove({v}, {key})"));
                            return String::new();
                        }
                        let out = self.old_value(&v, &key, &t, line);
                        let gone = self.fresh("gone");
                        self.line(format!("{gone} := remove({v}, {key})"));
                        out
                    }
                    _ => self.unsupported(line, name),
                }
            }
        }
    }

    /// The value at a key, or `none`.
    fn old_value(&mut self, map: &str, key: &str, t: &Ty, line: u32) -> String {
        let ty = self.g.bt_type(t, line);
        let out = self.fresh("found");
        self.line(format!("{out}: {ty} := none"));
        self.line(format!("if contains({map}, {key}) {{\n{out} = {map}[{key}]\n}}"));
        out
    }

    fn set_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], k: &Ty) -> String {
        let line = e.line;
        if matches!(name, "iter" | "into_iter") {
            self.error(line, format!("an iterator kept as a value ({name})"));
            return "0".into();
        }
        let v = self.receiver(recv, name);
        let st = self.ty(recv);
        match name {
            "len" => format!("len({v})"),
            "is_empty" => format!("len({v}) == 0"),
            "clone" => format!("copy({v})"),
            "clear" => {
                let key = self.fresh("key");
                self.line(format!("for {key} in keys({v}) {{\nunused_{key} := remove({v}, {key})\n}}"));
                String::new()
            }
            "extend" => {
                let target = v.clone();
                let stop = None;
                self.each(&args[0], &stop, &mut |f, it| f.push_into(&target, &st, &it, line));
                String::new()
            }
            _ => {
                let a = self.args(args);
                let key = self.bind_temp(a[0].clone(), k, line);
                match name {
                    "contains" => format!("contains({v}, {key})"),
                    "insert" => {
                        if self.discard == Some(e.id) {
                            self.line(format!("{v}[{key}] = 1"));
                            return String::new();
                        }
                        let out = self.fresh("added");
                        self.line(format!("{out} := not contains({v}, {key})"));
                        self.line(format!("{v}[{key}] = 1"));
                        out
                    }
                    "remove" => format!("remove({v}, {key})"),
                    _ => self.unsupported(line, name),
                }
            }
        }
    }

    /// `map.entry(k).or_insert(v)`: put it there if absent, then the place in the map.
    fn entry_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        let ExprKind::Method { recv: map, name: entry, args: key_args, .. } = &strip(recv).kind else {
            self.error(line, "an entry kept as a value");
            return "0".into();
        };
        if entry != "entry" {
            return self.unsupported(line, name);
        }
        let Ty::Map(k, val, _) = self.ty(map) else { return self.unsupported(line, name) };
        let m = self.place(strip(map));
        let key = self.args(key_args);
        let key = self.bind_temp(key[0].clone(), &k, line);
        let body = self.nested(|f| {
            let value = match name {
                "or_insert" => f.expr(&args[0]),
                "or_insert_with" => f.apply(&args[0], &[], line),
                _ => f.g.zero(&val, line),
            };
            f.line(format!("{m}[{key}] = {value}"));
            None
        });
        self.line(format!("if not contains({m}, {key}) {body}"));
        format!("{m}[{key}]")
    }

    pub fn macro_call(&mut self, e: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        match name {
            "println" | "print" => {
                self.effect = true;
                let text = self.format(args, line);
                let f = if name == "println" { "print!" } else { "show!" };
                self.line(format!("{f}({text})"));
                String::new()
            }
            "eprintln" | "eprint" => {
                self.effect = true;
                let mut text = self.format(args, line);
                if name == "eprintln" {
                    text = format!("{text} + \"\\n\"");
                }
                self.line(format!("write!(stderr, {text})"));
                String::new()
            }
            "format" => self.format(args, line),
            "write" | "writeln" => {
                let (dest, rest) = args.split_first().expect("write! has a destination");
                let mut text = self.format(rest, line);
                if name == "writeln" {
                    text = format!("{text} + \"\\n\"");
                }
                let into_formatter = matches!(self.c.res.get(&strip(dest).id), Some(Resolved::Local(id)) if self.formatter.as_ref().is_some_and(|f| f.0 == *id));
                if into_formatter {
                    let out = self.formatter.as_ref().unwrap().1.clone();
                    self.line(format!("{out} = {out} + {text}"));
                } else if self.ty(dest) == Ty::Str {
                    let out = self.place(strip(dest));
                    self.line(format!("{out} = {out} + {text}"));
                } else {
                    self.error(line, "write! to something other than a String or a Formatter");
                }
                String::new()
            }
            "panic" | "unreachable" | "todo" | "unimplemented" => {
                let why = match name {
                    "panic" if !args.is_empty() => self.format(args, line),
                    "panic" => "\"explicit panic\"".into(),
                    "unreachable" => "\"internal error: entered unreachable code\"".into(),
                    _ => "\"not yet implemented\"".into(),
                };
                self.line(format!("assert(false, \"panicked at line {}: \" + {why})", line % crate::LINES_PER_FILE));
                String::new()
            }
            "assert" => {
                let c = self.expr(&args[0]);
                let body = self.nested(|f| {
                    let why = if args.len() > 1 { f.format(&args[1..], line) } else { "\"assertion failed\"".into() };
                    f.line(format!("assert(false, \"panicked at line {}: \" + {why})", line % crate::LINES_PER_FILE));
                    None
                });
                self.line(format!("if not ({c}) {body}"));
                String::new()
            }
            "assert_eq" | "assert_ne" => {
                let t = self.ty(&args[0]);
                let v = self.operands_unowned(&[&args[0], &args[1]]);
                let eq = self.g.equal(&t, &v[0], &v[1]);
                let c = if name == "assert_eq" { eq } else { format!("not ({eq})") };
                let body = self.nested(|f| {
                    let why = if args.len() > 2 { f.format(&args[2..], line) } else { format!("\"assertion `left {} right` failed\"", if name == "assert_eq" { "==" } else { "!=" }) };
                    f.line(format!("assert(false, \"panicked at line {}: \" + {why})", line % crate::LINES_PER_FILE));
                    None
                });
                self.line(format!("if not ({c}) {body}"));
                String::new()
            }
            "vec" => {
                let values = self.operands(&args.iter().collect::<Vec<_>>());
                format!("[{}]", values.join(", "))
            }
            "vec_repeat" => {
                let t = self.ty(&args[0]);
                let v = self.expr(&args[0]);
                let v = self.bind_temp(v, &t, line);
                let n = self.expr(&args[1]);
                let list = self.declare("list", &Ty::Vec(Box::new(t.clone())), "[]", line);
                let i = self.fresh("i");
                let item = self.g.clone_value(&t, &v);
                self.line(format!("for {i} in 0..{n} {{\n{list}.push({item})\n}}"));
                list
            }
            "dbg" => {
                self.effect = true;
                let t = self.ty(&args[0]);
                let v = self.expr(&args[0]);
                let v = self.bind_temp(v, &t, line);
                let shown = self.debug(&t, &v, line);
                self.line(format!("write!(stderr, {shown} + \"\\n\")"));
                v
            }
            _ => {
                self.error(line, format!("the macro {name}!"));
                String::new()
            }
        }
    }
}
