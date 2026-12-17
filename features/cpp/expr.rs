//! Expressions. C and C++ copy records, vectors and maps where BackTape would share them; Clang
//! marks each of those places in its tree, so the copies go exactly there.

use crate::emit::{bare, peel, Node, Var, F, INDEXED};
use crate::json::Value;
use crate::types::{Ty, INT};

/// A BackTape string literal.
pub fn literal(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\" + chr({}) + \"", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The bytes of a C string literal, as Clang quotes it.
pub fn c_string(quoted: &str) -> Option<String> {
    let inner = quoted.strip_prefix('"')?.strip_suffix('"')?.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < inner.len() {
        if inner[i] != b'\\' {
            out.push(inner[i]);
            i += 1;
            continue;
        }
        i += 1;
        let c = *inner.get(i)?;
        i += 1;
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'0'..=b'7' => {
                let mut n = u32::from(c - b'0');
                for _ in 0..2 {
                    let Some(d @ b'0'..=b'7') = inner.get(i) else { break };
                    n = n * 8 + u32::from(d - b'0');
                    i += 1;
                }
                out.push(n as u8);
            }
            other => out.push(other),
        }
    }
    String::from_utf8(out).ok()
}

/// Whether evaluating this changes anything, so that it may only be done once.
fn has_effects(node: &Value) -> bool {
    match node.kind() {
        "CallExpr" | "CXXMemberCallExpr" | "CXXOperatorCallExpr" | "CompoundAssignOperator" => true,
        "UnaryOperator" if matches!(node.op(), "++" | "--") => true,
        "BinaryOperator" if node.op() == "=" => true,
        _ => node.children().iter().any(|c| has_effects(c)),
    }
}

fn mask(bits: u32) -> i64 {
    (1i64 << bits) - 1
}

impl F<'_> {
    /// An expression used only for what it does.
    pub fn discard(&mut self, node: &Value) {
        self.at_node(node);
        match node.kind() {
            "ExprWithCleanups" | "ParenExpr" | "CXXBindTemporaryExpr" => self.discard(node.child(0)),
            "CStyleCastExpr" | "CXXStaticCastExpr" | "CXXFunctionalCastExpr" if node.get("castKind").str() == "ToVoid" => self.discard(node.child(0)),
            "BinaryOperator" if node.op() == "=" => {
                self.assign(node.child(0), node.child(1));
            }
            // MSVC spells `assert(e)` as `e || (_wassert(..), 0)`.
            "BinaryOperator" if node.op() == "||" && stops(peel(node.child(1)).child(0)) => {
                let v = self.condition(node.child(0));
                self.line(format!("assert({})", bare(&v)));
            }
            "BinaryOperator" if node.op() == "," => {
                self.discard(node.child(0));
                self.discard(node.child(1));
            }
            "CompoundAssignOperator" => {
                self.compound(node);
            }
            "UnaryOperator" if matches!(node.op(), "++" | "--") => {
                let target = self.place(node.child(0));
                self.step(node, &target);
            }
            "CallExpr" | "CXXMemberCallExpr" | "CXXOperatorCallExpr" => {
                let ty = self.ty(node);
                let v = self.call(node, true);
                if !v.is_empty() {
                    // BackTape wants a result used.
                    let looks_like_a_call = v.ends_with(')') && v.chars().next().is_some_and(|c| c.is_alphabetic() || c == crate::emit::MARK);
                    if looks_like_a_call && ty == Ty::Void {
                        self.line(v);
                    } else {
                        let unused = self.fresh("unused");
                        self.line(format!("{unused} := {}", bare(&v)));
                    }
                }
            }
            "ConditionalOperator" => {
                if !self.assertion(node) {
                    let cond = self.condition(node.child(0));
                    let yes = self.apart(|f| f.discard(node.child(1))).0.join("\n");
                    let no = self.apart(|f| f.discard(node.child(2))).0.join("\n");
                    self.line(format!("if {cond} {{\n{yes}\n}} else {{\n{no}\n}}"));
                }
            }
            "IntegerLiteral" | "DeclRefExpr" => {}
            _ => {
                let v = self.value(node);
                let unused = self.fresh("unused");
                self.line(format!("{unused} := {}", bare(&v)));
            }
        }
    }

    /// `assert`, which the headers spell as a conditional that calls a function to stop.
    fn assertion(&mut self, node: &Value) -> bool {
        let (yes, no) = (stops(node.child(1)), stops(node.child(2)));
        if !yes && !no {
            return false;
        }
        let mut cond = peel(node.child(0));
        let mut wanted = no;
        // macOS asks `__builtin_expect(!(e), 0)`.
        if cond.kind() == "CallExpr" && peel(cond.child(0)).get("referencedDecl").name() == "__builtin_expect" {
            cond = cond.child(1);
            while cond.kind() == "ImplicitCastExpr" {
                cond = cond.child(0);
            }
            if cond.kind() == "UnaryOperator" && cond.op() == "!" {
                cond = cond.child(0);
                wanted = true;
            }
        }
        let v = self.condition(cond);
        let v = if wanted { v } else { format!("not ({})", bare(&v)) };
        self.line(format!("assert({})", bare(&v)));
        true
    }

    /// An expression as BackTape's `bool`: C asks `if (x)` of numbers, and calls `a < b` a number.
    pub fn condition(&mut self, node: &Value) -> String {
        self.at_node(node);
        if let Some(found) = self.pointer_test(node) {
            return found;
        }
        match node.kind() {
            "ParenExpr" | "ExprWithCleanups" | "ConstantExpr" => self.condition(node.child(0)),
            "ImplicitCastExpr" if matches!(node.get("castKind").str(), "IntegralToBoolean" | "FloatingToBoolean") => self.condition(node.child(0)),
            "UnaryOperator" if node.op() == "!" => {
                let v = self.condition(node.child(0));
                format!("(not {v})")
            }
            "BinaryOperator" if matches!(node.op(), "==" | "!=" | "<" | ">" | "<=" | ">=") => self.comparison_of(node),
            "BinaryOperator" if matches!(node.op(), "&&" | "||") => self.logical(node),
            _ => {
                let v = self.value(node);
                match self.ty(node) {
                    Ty::Bool => v,
                    Ty::Int(..) => format!("({v} != 0)"),
                    Ty::Float => format!("({v} != 0.0)"),
                    _ => self.error("testing whether something other than a number is true"),
                }
            }
        }
    }

    /// A truth value where the program wants it: itself in C++, 0 or 1 in C.
    fn truth(&mut self, node: &Value, v: String) -> String {
        if self.ty(node).is_int() { format!("(if {} {{ 1 }} else {{ 0 }})", bare(&v)) } else { v }
    }

    fn logical(&mut self, node: &Value) -> String {
        let a = self.condition(node.child(0));
        let (before, b) = self.apart(|f| f.condition(node.child(1)));
        let word = if node.op() == "&&" { "and" } else { "or" };
        if before.is_empty() {
            return format!("({a} {word} {b})");
        }
        // The right side does something, and only when the left does not settle it.
        let name = self.fresh("test");
        self.line(format!("{name} := {}", bare(&a)));
        let unsettled = if word == "and" { name.clone() } else { format!("not {name}") };
        self.line(format!("if {unsettled} {{\n{}\n{name} = {}\n}}", before.join("\n"), bare(&b)));
        name
    }

    fn comparison_of(&mut self, node: &Value) -> String {
        let (left, right, op) = (node.child(0), node.child(1), node.op());
        let operands = self.ty(left);
        if matches!(operands, Ty::Pointer(_) | Ty::Array(..)) {
            return self.error("arithmetic or comparison on pointers");
        }
        let a = self.value(left);
        let b = self.value(right);
        match (op, operands) {
            ("<", Ty::Int(64, false)) => format!("ult({a}, {b})"),
            (">", Ty::Int(64, false)) => format!("ult({b}, {a})"),
            ("<=", Ty::Int(64, false)) => format!("ule({a}, {b})"),
            (">=", Ty::Int(64, false)) => format!("ule({b}, {a})"),
            _ => format!("({a} {op} {b})"),
        }
    }

    /// The value of an expression. Anything it has to do first is written before it.
    pub fn value(&mut self, node: &Value) -> String {
        self.at_node(node);
        match node.kind() {
            "ImplicitCastExpr" | "CStyleCastExpr" | "CXXStaticCastExpr" | "CXXFunctionalCastExpr" => self.cast(node),
            "ParenExpr" | "ConstantExpr" | "ExprWithCleanups" | "MaterializeTemporaryExpr" | "CXXBindTemporaryExpr" | "SubstNonTypeTemplateParmExpr" | "CXXStdInitializerListExpr" => {
                self.value(node.child(0))
            }
            "IntegerLiteral" => match node.get("value").str().parse::<u64>() {
                Ok(n) if n == 1 << 63 => "wsub(-9223372036854775807, 1)".into(),
                Ok(n) if n > 1 << 63 => format!("{}", n as i64),
                _ => node.get("value").str().to_string(),
            },
            "CharacterLiteral" => format!("{}", node.get("value").num() as i64),
            "FloatingLiteral" => {
                let x: f64 = node.get("value").str().parse().unwrap_or(f64::NAN);
                if !x.is_finite() {
                    return self.error("an infinite or undefined number written in the source");
                }
                let text = format!("{x:?}");
                match text.split_once('e') {
                    Some((m, e)) if !m.contains('.') => format!("{m}.0e{e}"),
                    _ => text,
                }
            }
            "StringLiteral" => match c_string(node.get("value").str()) {
                Some(s) => literal(&s),
                None => self.error("a string literal that is not text"),
            },
            "CXXBoolLiteralExpr" => (if node.flag("value") { "true" } else { "false" }).into(),
            "DeclRefExpr" => {
                let decl = node.get("referencedDecl");
                self.state |= self.g.state_ids.contains(decl.id());
                if let Some(v) = self.vars.get(decl.id()).or_else(|| self.g.globals.get(decl.id())) {
                    return v.text.clone();
                }
                // `std::string::npos`, the largest unsigned number.
                if decl.name() == "npos" {
                    return "-1".into();
                }
                let what = format!("the name {}", decl.name());
                self.error(what)
            }
            "MemberExpr" => self.member(node),
            "ArraySubscriptExpr" => {
                let text = self.ty(node.child(0)) == Ty::Str;
                let (base, index) = self.subscript(node);
                // A string ends in a zero, and a `char` is signed.
                if text { self.helper("char_at__", &[&base, &index]) } else { format!("{base}[{}]", bare(&index)) }
            }
            "UnaryOperator" => {
                let walked = (node.op() == "*").then(|| peel(node.child(0)).get("referencedDecl").id()).and_then(|id| self.vars.get(id));
                match walked.and_then(|v| v.text.strip_prefix(INDEXED)) {
                    Some(text) => text.to_string(),
                    None => self.unary(node),
                }
            }
            "BinaryOperator" => self.binary(node),
            "CompoundAssignOperator" => self.compound(node),
            "ConditionalOperator" => self.conditional(node),
            "CallExpr" | "CXXMemberCallExpr" | "CXXOperatorCallExpr" => {
                let v = self.call(node, false);
                if v.is_empty() {
                    return self.error("using the result of something that has none here");
                }
                v
            }
            "CXXConstructExpr" | "CXXTemporaryObjectExpr" => self.construct(node),
            "InitListExpr" => self.init_list(node),
            "ImplicitValueInitExpr" | "CXXScalarValueInitExpr" => {
                let ty = self.ty(node);
                self.zero(&ty)
            }
            "CXXThisExpr" => self.this.clone().unwrap_or_else(|| "self__".into()),
            "LambdaExpr" => self.closure(node),
            "UnaryExprOrTypeTraitExpr" if node.name() == "sizeof" => {
                let of = match node.get("argType").get("qualType").str() {
                    "" => {
                        // The array itself, not the string it may be here.
                        let inner = peel(node.child(0));
                        self.g.resolve(inner.get("type").get("qualType").str())
                    }
                    t => self.g.resolve(t),
                };
                match size_of(&of) {
                    Some(n) => n.to_string(),
                    None => self.error("sizeof something other than numbers and arrays of them"),
                }
            }
            "CXXThrowExpr" => self.error("exceptions"),
            "CXXNewExpr" | "CXXDeleteExpr" => self.error("new and delete"),
            "CXXDynamicCastExpr" | "CXXTypeidExpr" => self.error("run time type information"),
            "CXXReinterpretCastExpr" => self.error("reinterpret_cast"),
            "CXXDefaultArgExpr" => self.error("a default argument here"),
            "GNUNullExpr" | "CXXNullPtrLiteralExpr" => self.error("a null pointer"),
            other => {
                let what = format!("a {other}");
                self.error(what)
            }
        }
    }

    fn cast(&mut self, node: &Value) -> String {
        let child = node.child(0);
        let to = self.ty(node);
        match node.get("castKind").str() {
            "LValueToRValue" => {
                let v = self.value(child);
                if to.aggregate() { self.copy_of(&to, &v) } else { v }
            }
            "NoOp" | "FunctionToPointerDecay" | "ArrayToPointerDecay" | "ConstructorConversion" | "ToVoid" => self.value(child),
            "IntegralCast" => {
                let from = self.ty(child);
                let v = self.value(child);
                self.convert(v, &from, &to)
            }
            "IntegralToBoolean" | "FloatingToBoolean" => self.condition(node),
            "IntegralToFloating" => {
                let from = self.ty(child);
                let v = self.value(child);
                match from {
                    Ty::Bool => format!("float((if {v} {{ 1 }} else {{ 0 }}))"),
                    Ty::Int(64, false) => self.error("an unsigned 64-bit number turned into a double"),
                    _ => format!("float({})", bare(&v)),
                }
            }
            "FloatingToIntegral" => {
                let v = self.value(child);
                let v = format!("int({})", bare(&v));
                match to {
                    Ty::Int(64, true) => v,
                    Ty::Int(64, false) => self.error("a double turned into an unsigned 64-bit number"),
                    // Out of range is undefined in C, so stopping is allowed.
                    Ty::Int(bits, signed) => self.fit(v, bits, signed),
                    _ => self.error("this conversion from a floating point number"),
                }
            }
            "FloatingCast" => {
                if to != Ty::Float || self.ty(child) != Ty::Float {
                    return self.error("float or long double arithmetic");
                }
                self.value(child)
            }
            "NullToPointer" => self.error("a null pointer"),
            "BitCast" if is_allocation(child) => self.allocation(child, &to),
            other => {
                let what = format!("a {other} conversion");
                self.error(what)
            }
        }
    }

    fn fit(&mut self, v: String, bits: u32, signed: bool) -> String {
        let name = match (bits, signed) {
            (32, true) => "fit_i32__",
            (16, true) => "fit_i16__",
            (8, true) => "fit_i8__",
            (32, false) => "fit_u32__",
            (16, false) => "fit_u16__",
            _ => "fit_u8__",
        };
        self.g.helpers.insert(name);
        format!("{name}({})", bare(&v))
    }

    /// A whole number of one type as another.
    pub fn convert(&mut self, v: String, from: &Ty, to: &Ty) -> String {
        let v = if *from == Ty::Bool { format!("(if {v} {{ 1 }} else {{ 0 }})") } else { v };
        let Ty::Int(bits, signed) = *to else { return v };
        let (from_bits, from_signed) = match from {
            Ty::Int(b, s) => (*b, *s),
            Ty::Bool => return v,
            _ => return v,
        };
        let fits = (from_signed == signed && from_bits <= bits) || (!from_signed && signed && from_bits < bits);
        let literal_fits = v.parse::<i64>().is_ok_and(|n| {
            let low = if signed { -(1i128 << (bits - 1)) } else { 0 };
            let high = (1i128 << (bits - u32::from(signed))) - 1;
            (low..=high).contains(&i128::from(n))
        });
        // The same 64 bits either way.
        if fits || literal_fits || bits == 64 {
            v
        } else if !signed {
            format!("({v} & {})", mask(bits))
        } else {
            let name = match bits {
                8 => "wrap_i8__",
                16 => "wrap_i16__",
                _ => "wrap_i32__",
            };
            self.g.helpers.insert(name);
            format!("{name}({})", bare(&v))
        }
    }

    fn member(&mut self, node: &Value) -> String {
        let base = node.child(0);
        let inner = peel(base);
        if inner.kind() == "DeclRefExpr" {
            if let Some((first, second)) = self.pairs.get(inner.get("referencedDecl").id()) {
                return match node.name() {
                    "first" => first.text.clone(),
                    "second" => second.text.clone(),
                    _ => self.error("a member of a map entry other than first and second"),
                };
            }
        }
        let record = match self.ty(base) {
            Ty::Record(r) => r,
            Ty::Pointer(t) => match *t {
                Ty::Record(r) => r,
                _ => return self.error("a member of something that is not a record"),
            },
            _ => return self.error("a member of something that is not a record"),
        };
        let name = node.name();
        let field = self.g.records.get(&record).and_then(|r| r.fields.iter().find(|f| f.c_name == name)).map(|f| f.name.clone());
        let Some(field) = field else { return self.error(format!("the member {name}")) };
        let base = self.value(base);
        format!("{base}.{field}")
    }

    /// The array and the index of `a[i]`.
    fn subscript(&mut self, node: &Value) -> (String, String) {
        let base = node.child(0);
        let base = if base.get("castKind").str() == "LValueToRValue" { base.child(0) } else { base };
        let base = self.value(base);
        let index = self.value(node.child(1));
        (base, index)
    }

    /// `v[i]` and `m[k]` of the standard containers. A map entry comes to exist by being named.
    pub fn indexed(&mut self, object: &Value, index: &Value) -> String {
        let ty = self.ty(object);
        let base = self.value(object);
        let mut key = self.value(index);
        if let Ty::Map(_, value) = &ty {
            if has_effects(index) {
                let name = self.fresh("key");
                self.line(format!("{name} := {}", bare(&key)));
                key = name;
            }
            let value = (**value).clone();
            let start = self.zero(&value);
            self.line(format!("if not contains({base}, {}) {{\n{base}[{}] = {start}\n}}", bare(&key), bare(&key)));
        }
        format!("{base}[{}]", bare(&key))
    }

    /// Something that can be assigned to. Parts that have effects are worked out once, first.
    pub fn place(&mut self, node: &Value) -> String {
        self.at_node(node);
        match node.kind() {
            "ParenExpr" | "ImplicitCastExpr" | "ExprWithCleanups" | "MaterializeTemporaryExpr" => self.place(node.child(0)),
            "ArraySubscriptExpr" => {
                if self.ty(node.child(0)) == Ty::Str {
                    return self.error("changing one character of a string this way");
                }
                let (base, mut index) = self.subscript(node);
                if has_effects(node.child(1)) {
                    let name = self.fresh("i");
                    self.line(format!("{name} := {}", bare(&index)));
                    index = name;
                }
                format!("{base}[{}]", bare(&index))
            }
            "CXXOperatorCallExpr" if peel(node.child(0)).get("referencedDecl").name() == "operator[]" => {
                let (object, index) = (node.child(1), node.child(2));
                if self.ty(object) == Ty::Str {
                    return self.error("assigning to a character of a string this way");
                }
                if has_effects(index) && !matches!(self.ty(object), Ty::Map(..)) {
                    let at = self.value(index);
                    let base = self.value(object);
                    let name = self.fresh("i");
                    self.line(format!("{name} := {}", bare(&at)));
                    return format!("{base}[{name}]");
                }
                self.indexed(object, index)
            }
            "UnaryOperator" if matches!(node.op(), "++" | "--") => self.error("assigning to the result of ++ or --"),
            _ => self.value(node),
        }
    }

    /// `a = b`, returning the place written.
    pub fn assign(&mut self, target: &Value, from: &Value) -> String {
        // A `std::string` takes a copy; a pointer would not.
        if target.type_text().contains('*') {
            let global = self.g.state_ids.contains(peel(target).get("referencedDecl").id());
            self.keeps_pointer(from, global);
        }
        let ty = self.ty(target);
        let element = peel(target);
        if element.kind() == "ArraySubscriptExpr" && self.ty(element.child(0)) == Ty::Str {
            // Strings cannot be changed in place, so build a new one; a zero ends it.
            let (_, index) = (element.child(0), element.child(1));
            let at = self.value(index);
            let c = self.value(from);
            let s = self.place(peel(element.child(0)));
            let set = self.helper("set_c_char__", &[&s, &at, &c]);
            self.line(format!("{s} = {set}"));
            return c;
        }
        // A character of a string: strings cannot be changed in place, so build a new one.
        if let Some((string, index)) = self.string_character(target) {
            let at = self.value(index);
            let c = self.value(from);
            let s = self.place(string);
            let i = self.fresh("i");
            self.line(format!("{i} := {}", bare(&at)));
            self.g.helpers.insert("set_char__");
            self.line(format!("{s} = set_char__({s}, {i}, {})", bare(&c)));
            return format!("{s}[{i}]");
        }
        let value = self.value(from);
        let value = if ty.aggregate() && from.get("valueCategory").str() == "lvalue" { self.copy_of(&ty, &value) } else { value };
        let target = self.place(target);
        self.put(&target, &value, &ty);
        target
    }

    /// Writes `value` into `target`, keeping the object if there is one.
    pub fn put(&mut self, target: &str, value: &str, ty: &Ty) {
        if ty.aggregate() {
            let at = self.at.clone();
            let set = self.g.assigner(ty, &at);
            self.line(format!("{set}({target}, {})", bare(value)));
        } else {
            self.line(format!("{target} = {}", bare(value)));
        }
    }

    fn string_character<'v>(&mut self, node: &'v Value) -> Option<(&'v Value, &'v Value)> {
        let node = peel(node);
        if node.kind() != "CXXOperatorCallExpr" || peel(node.child(0)).get("referencedDecl").name() != "operator[]" {
            return None;
        }
        let (object, index) = (node.children().get(1).copied()?, node.children().get(2).copied()?);
        (self.ty(object) == Ty::Str).then_some((object, index))
    }

    /// `++` and `--` of `target`.
    fn step(&mut self, node: &Value, target: &str) {
        let ty = self.ty(node);
        let op = if node.op() == "++" { "+" } else { "-" };
        let v = match ty {
            Ty::Float => format!("{target} {op} 1.0"),
            // Narrower than `int`, the sum is worked out as an `int` and cut down.
            Ty::Int(bits, signed) if bits < 32 => {
                let sum = format!("{target} {op} 1");
                self.convert(sum, &INT, &Ty::Int(bits, signed))
            }
            Ty::Int(..) => self.arithmetic(op, target.to_string(), "1".into(), &ty),
            _ => self.error("++ or -- on something that is not a number"),
        };
        self.line(format!("{target} = {}", bare(&v)));
    }

    fn unary(&mut self, node: &Value) -> String {
        let ty = self.ty(node);
        let child = node.child(0);
        match node.op() {
            "++" | "--" => {
                let target = self.place(child);
                if node.flag("isPostfix") {
                    let old = self.fresh("old");
                    self.line(format!("{old} := {target}"));
                    self.step(node, &target);
                    old
                } else {
                    self.step(node, &target);
                    target
                }
            }
            "+" | "__extension__" => self.value(child),
            "-" => {
                let v = self.value(child);
                match ty {
                    Ty::Int(32, true) | Ty::Int(16, true) | Ty::Int(8, true) if !v.bytes().all(|b| b.is_ascii_digit()) => self.fit(format!("-{v}"), 32, true),
                    Ty::Int(64, false) => format!("wsub(0, {})", bare(&v)),
                    Ty::Int(bits, false) => format!("(wsub(0, {}) & {})", bare(&v), mask(bits)),
                    _ => format!("-{v}"),
                }
            }
            "!" => {
                let v = self.condition(node);
                self.truth(node, v)
            }
            "~" => {
                let v = self.value(child);
                match ty {
                    Ty::Int(bits, false) if bits < 64 => format!("({v} ^ {})", mask(bits)),
                    _ => format!("wsub(-1, {})", bare(&v)),
                }
            }
            "&" => match self.ty(child) {
                // A record is already passed by name.
                Ty::Record(_) => self.value(child),
                _ => self.error("taking the address of something that is not a record"),
            },
            "*" => match ty {
                Ty::Record(_) => self.value(child),
                _ => self.error("following a pointer to a single number"),
            },
            other => {
                let what = format!("the operator {other}");
                self.error(what)
            }
        }
    }

    fn binary(&mut self, node: &Value) -> String {
        let (left, right) = (node.child(0), node.child(1));
        match node.op() {
            "=" => self.assign(left, right),
            "," => {
                self.discard(left);
                self.value(right)
            }
            "&&" | "||" => {
                let v = self.logical(node);
                self.truth(node, v)
            }
            "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                let v = self.comparison_of(node);
                self.truth(node, v)
            }
            op => {
                if matches!(self.ty(left), Ty::Pointer(_) | Ty::Array(..)) {
                    return self.error("arithmetic or comparison on pointers");
                }
                let a = self.value(left);
                let b = self.value(right);
                let ty = self.ty(node);
                self.arithmetic(op, a, b, &ty)
            }
        }
    }

    /// `a op b` with the result type's range and signedness.
    pub fn arithmetic(&mut self, op: &str, a: String, b: String, ty: &Ty) -> String {
        match *ty {
            Ty::Float if matches!(op, "+" | "-" | "*" | "/") => format!("({a} {op} {b})"),
            Ty::Int(64, true) => format!("({a} {op} {b})"),
            Ty::Int(64, false) => match op {
                "+" => format!("wadd({a}, {b})"),
                "-" => format!("wsub({a}, {b})"),
                "*" => format!("wmul({a}, {b})"),
                "/" => format!("udiv({a}, {b})"),
                "%" => format!("urem({a}, {b})"),
                ">>" => format!("ushr({a}, {b})"),
                _ => format!("({a} {op} {b})"),
            },
            Ty::Int(bits, true) => {
                let plain = format!("({a} {op} {b})");
                match op {
                    // The exact answer fits in 64 bits; C's `int` must also hold it.
                    "+" | "-" | "*" | "/" | "<<" => self.fit(plain, bits, true),
                    _ => plain,
                }
            }
            Ty::Int(bits, false) => match op {
                "+" | "-" | "<<" => format!("(({a} {op} {b}) & {})", mask(bits)),
                "*" => format!("(wmul({a}, {b}) & {})", mask(bits)),
                _ => format!("({a} {op} {b})"),
            },
            Ty::Bool if matches!(op, "&" | "|" | "^") => match op {
                "&" => format!("({a} and {b})"),
                "|" => format!("({a} or {b})"),
                _ => format!("({a} != {b})"),
            },
            _ => self.error(format!("the operator {op} on these types")),
        }
    }

    fn compound(&mut self, node: &Value) -> String {
        let op = node.op().trim_end_matches('=').to_string();
        let target = node.child(0);
        let ty = self.ty(target);
        let as_type = |f: &mut Self, key: &str| {
            let t = node.get(key);
            let text = match t.get("desugaredQualType").str() {
                "" => t.get("qualType").str(),
                d => d,
            };
            f.g.resolve(text)
        };
        let left = as_type(self, "computeLHSType");
        let result = as_type(self, "computeResultType");
        let t = self.place(target);
        let b = self.value(node.child(1));
        // C converts, computes, and converts back.
        let a = match (&ty, &left) {
            (Ty::Int(..) | Ty::Bool, Ty::Float) => format!("float({t})"),
            _ => self.convert(t.clone(), &ty, &left),
        };
        let out = self.arithmetic(&op, a, b, &result);
        let out = match (&result, &ty) {
            (Ty::Float, Ty::Int(bits, signed)) if *bits < 64 => {
                let whole = format!("int({})", bare(&out));
                self.fit(whole, *bits, *signed)
            }
            (Ty::Float, Ty::Int(..)) => format!("int({})", bare(&out)),
            _ => self.convert(out, &result, &ty),
        };
        self.line(format!("{t} = {}", bare(&out)));
        t
    }

    fn conditional(&mut self, node: &Value) -> String {
        let cond = self.condition(node.child(0));
        let (yes_first, yes) = self.apart(|f| f.value(node.child(1)));
        let (no_first, no) = self.apart(|f| f.value(node.child(2)));
        if yes_first.is_empty() && no_first.is_empty() {
            return format!("(if {cond} {{ {} }} else {{ {} }})", bare(&yes), bare(&no));
        }
        let ty = self.ty(node);
        let kind = self.bt(&ty);
        let start = self.zero(&ty);
        let name = self.fresh("chosen");
        self.line(format!("{name}: {kind} := {start}"));
        self.line(format!(
            "if {cond} {{\n{}\n{name} = {}\n}} else {{\n{}\n{name} = {}\n}}",
            yes_first.join("\n"),
            bare(&yes),
            no_first.join("\n"),
            bare(&no)
        ));
        name
    }

    /// Elements of a braced list.
    fn init_list(&mut self, node: &Value) -> String {
        let ty = self.ty(node);
        // A partly written array names its filler first, then the elements.
        let filled = node.get("array_filler").list();
        let elements: Vec<&Value> = if filled.is_empty() { node.children() } else { filled.iter().skip(1).collect() };
        match ty {
            Ty::Array(element, size) => {
                // `std::array` wraps the braces in one more pair.
                if let [only] = elements[..] {
                    if only.kind() == "InitListExpr" && self.ty(only) == Ty::Array(element.clone(), size) {
                        return self.init_list(only);
                    }
                }
                if matches!(*element, Ty::Int(8, _)) && elements.iter().any(|e| e.kind() == "StringLiteral") {
                    return self.error("a char array holding a string");
                }
                let mut parts: Vec<String> = Vec::new();
                for e in &elements {
                    let v = self.element(e);
                    parts.push(bare(&v).to_string());
                }
                if parts.len() < size {
                    if parts.iter().all(|p| p == "0") || parts.is_empty() {
                        return self.zero(&Ty::Array(element, size));
                    }
                    if size - parts.len() > 1000 {
                        return self.error("a large array that is partly written out");
                    }
                    while parts.len() < size {
                        let z = self.zero(&element);
                        parts.push(z);
                    }
                }
                format!("[{}]", parts.join(", "))
            }
            Ty::List(_) => {
                let parts: Vec<String> = elements.iter().map(|e| self.element(e)).collect();
                format!("[{}]", parts.iter().map(|p| bare(p)).collect::<Vec<_>>().join(", "))
            }
            Ty::Record(name) => {
                let fields = self.g.records.get(&name).map(|r| r.fields.clone()).unwrap_or_default();
                let mut parts = Vec::new();
                for (i, field) in fields.iter().enumerate() {
                    let v = match elements.get(i) {
                        Some(e) if e.kind() != "CXXDefaultInitExpr" => self.element(e),
                        _ => match &field.default {
                            Some(d) => self.value(d),
                            None => self.zero(&field.ty),
                        },
                    };
                    parts.push(format!("{}: {}", field.name, bare(&v)));
                }
                if parts.is_empty() {
                    parts.push("unused__: 0".into());
                }
                format!("{name} {{ {} }}", parts.join(", "))
            }
            Ty::Map(..) => self.error("a map written out in braces"),
            other => match elements[..] {
                [] => self.zero(&other),
                [only] => self.value(only),
                _ => self.error("a braced list for a single value"),
            },
        }
    }

    /// One element of a list being built: an object of its own.
    fn element(&mut self, node: &Value) -> String {
        self.keeps_pointer(node, false);
        let v = self.value(node);
        let ty = self.ty(node);
        if ty.aggregate() && node.get("valueCategory").str() == "lvalue" { self.copy_of(&ty, &v) } else { v }
    }

    pub fn closure(&mut self, node: &Value) -> String {
        let children = node.children();
        let Some(class) = children.first().filter(|c| c.kind() == "CXXRecordDecl") else {
            return self.error("a lambda of an unexpected shape");
        };
        let method = class.children().into_iter().find(|c| c.kind() == "CXXMethodDecl" && c.name() == "operator()");
        let Some(method) = method else { return self.error("a lambda with auto parameters") };
        let signature = method.get("type").get("qualType").str();
        if !signature.ends_with("const") && !signature.contains(") const") {
            return self.error("a lambda marked mutable");
        }
        // Captures: the class's fields, and after the class, what each one is given.
        let fields: Vec<&Value> = class.children().into_iter().filter(|c| c.kind() == "FieldDecl").collect();
        let mut restore: Vec<(String, Option<Var>)> = Vec::new();
        for (field, given) in fields.iter().zip(children.iter().skip(1)) {
            let mut source = *given;
            while source.kind() != "DeclRefExpr" && source.children().len() == 1 {
                source = source.child(0);
            }
            if source.kind() != "DeclRefExpr" {
                return self.error("a lambda capture that is not a variable");
            }
            let id = source.get("referencedDecl").id().to_string();
            let by_reference = field.type_text().ends_with('&');
            let ty = self.ty(source);
            if !ty.aggregate() && self.mutated.contains(&id) {
                return self.error("a lambda capturing a variable that changes (BackTape closures keep a copy)");
            }
            if !by_reference && ty.aggregate() {
                let Some(old) = self.vars.get(&id).cloned() else { continue };
                let copied = self.copy_of(&ty, &old.text);
                let name = self.fresh("captured");
                self.line(format!("{name} := {copied}"));
                restore.push((id.clone(), Some(old)));
                self.vars.insert(id, Var { text: name, ty });
            }
        }
        let ret = self.g.resolve(signature.split_once('(').map_or("void", |s| s.0));
        let mut head = Vec::new();
        for p in method.children().into_iter().filter(|c| c.kind() == "ParmVarDecl") {
            let ty = self.ty(p);
            let name = self.fresh(if p.name().is_empty() { "unused" } else { p.name() });
            let kind = self.bt(&ty);
            head.push(format!("{name}: {kind}"));
            self.vars.insert(p.id().to_string(), Var { text: name, ty });
        }
        let body = method.children().into_iter().find(|c| c.kind() == "CompoundStmt").unwrap_or(&Value::Null);
        let outer = (std::mem::replace(&mut self.ret, ret.clone()), std::mem::take(&mut self.loops), std::mem::take(&mut self.effect), self.calls.len());
        let (lines, ()) = self.apart(|f| f.stmt(body));
        self.ret = outer.0;
        self.loops = outer.1;
        if self.effect || self.calls.len() != outer.3 {
            self.error("a lambda that prints or calls other functions");
        }
        self.effect = outer.2;
        self.calls.truncate(outer.3);
        for (id, old) in restore {
            if let Some(old) = old {
                self.vars.insert(id, old);
            }
        }
        let suffix = if ret == Ty::Void { String::new() } else { format!(" -> {}", self.bt(&ret)) };
        format!("fn({}){suffix} {{\n{}\n}}", head.join(", "), lines.join("\n"))
    }
}

/// A call to what an `assert` that failed calls.
fn stops(node: &Value) -> bool {
    let call = peel(node);
    call.kind() == "CallExpr" && matches!(peel(call.child(0)).get("referencedDecl").name(), "__assert_rtn" | "__assert_fail" | "_wassert" | "__assert")
}

fn is_allocation(node: &Value) -> bool {
    let call = peel(node);
    call.kind() == "CallExpr" && matches!(peel(call.child(0)).get("referencedDecl").name(), "malloc" | "calloc" | "realloc")
}

fn size_of(t: &Ty) -> Option<u64> {
    match t {
        Ty::Bool => Some(1),
        Ty::Int(bits, _) => Some(u64::from(bits / 8)),
        Ty::Float => Some(8),
        Ty::Array(e, n) => Some(size_of(e)? * *n as u64),
        _ => None,
    }
}
