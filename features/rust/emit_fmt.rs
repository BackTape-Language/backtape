//! `format!` and friends: what `{}` and `{:?}` print for each type, padding, number formats, and
//! the helpers written in BackTape that do it.

use super::data::paren;
use super::*;

/// One `{...}` of a format string.
pub struct Spec {
    pub arg: usize,
    pub fill: char,
    pub align: Option<char>,
    pub plus: bool,
    pub alt: bool,
    pub zero: bool,
    pub width: Option<Count>,
    pub precision: Option<Count>,
    pub kind: String,
}

pub enum Count {
    Num(usize),
    Arg(usize),
}

pub enum Piece {
    Text(String),
    Hole(Spec),
}

/// Splits a template whose holes are already numbered.
pub fn parse_template(t: &str) -> Vec<Piece> {
    let chars: Vec<char> = t.chars().collect();
    let mut out = vec![];
    let mut text = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if (c == '{' || c == '}') && chars.get(i + 1) == Some(&c) {
            text.push(c);
            i += 2;
            continue;
        }
        if c != '{' {
            text.push(c);
            i += 1;
            continue;
        }
        let end = chars[i..].iter().position(|c| *c == '}').map(|p| p + i).unwrap_or(chars.len() - 1);
        let inner: String = chars[i + 1..end].iter().collect();
        if !text.is_empty() {
            out.push(Piece::Text(std::mem::take(&mut text)));
        }
        out.push(Piece::Hole(parse_spec(&inner)));
        i = end + 1;
    }
    if !text.is_empty() {
        out.push(Piece::Text(text));
    }
    out
}

fn parse_spec(inner: &str) -> Spec {
    let (arg, rest) = inner.split_once(':').unwrap_or((inner, ""));
    let mut s = Spec { arg: arg.parse().unwrap_or(0), fill: ' ', align: None, plus: false, alt: false, zero: false, width: None, precision: None, kind: String::new() };
    let c: Vec<char> = rest.chars().collect();
    let mut i = 0;
    if c.len() > 1 && matches!(c[1], '<' | '^' | '>') {
        s.fill = c[0];
        s.align = Some(c[1]);
        i = 2;
    } else if !c.is_empty() && matches!(c[0], '<' | '^' | '>') {
        s.align = Some(c[0]);
        i = 1;
    }
    if c.get(i) == Some(&'+') {
        s.plus = true;
        i += 1;
    }
    if c.get(i) == Some(&'#') {
        s.alt = true;
        i += 1;
    }
    if c.get(i) == Some(&'0') {
        s.zero = true;
        i += 1;
    }
    let count = |i: &mut usize| {
        let start = *i;
        while c.get(*i).is_some_and(|c| c.is_ascii_digit()) {
            *i += 1;
        }
        if *i == start {
            return None;
        }
        let n: usize = c[start..*i].iter().collect::<String>().parse().unwrap_or(0);
        if c.get(*i) == Some(&'$') {
            *i += 1;
            Some(Count::Arg(n))
        } else {
            Some(Count::Num(n))
        }
    };
    s.width = count(&mut i);
    if c.get(i) == Some(&'.') {
        i += 1;
        s.precision = count(&mut i);
    }
    s.kind = c[i.min(c.len())..].iter().collect();
    s
}

impl<'p> Emitter<'p> {
    pub fn codepoint(&mut self) -> String {
        self.helper("ordu__".into(), |_, n| {
            format!("fn {n}(c: str) -> int {{\nb := ord(c)\nif b < 128 {{\nreturn b\n}}\nif b < 224 {{\nreturn ((b & 31) << 6) | (c[1] & 63)\n}}\nif b < 240 {{\nreturn ((b & 15) << 12) | ((c[1] & 63) << 6) | (c[2] & 63)\n}}\n((b & 7) << 18) | ((c[1] & 63) << 12) | ((c[2] & 63) << 6) | (c[3] & 63)\n}}")
        })
    }

    pub fn from_codepoint(&mut self) -> String {
        self.helper("chru__".into(), |_, n| {
            format!("fn {n}(x: int) -> str {{\nif x < 128 {{\nreturn chr(x)\n}}\nif x < 2048 {{\nreturn chr(192 | (x >> 6)) + chr(128 | (x & 63))\n}}\nif x < 65536 {{\nreturn chr(224 | (x >> 12)) + chr(128 | ((x >> 6) & 63)) + chr(128 | (x & 63))\n}}\nchr(240 | (x >> 18)) + chr(128 | ((x >> 12) & 63)) + chr(128 | ((x >> 6) & 63)) + chr(128 | (x & 63))\n}}")
        })
    }

    /// The number of characters in a text, which is what a width counts.
    fn char_count(&mut self) -> String {
        self.helper("count_chars__".into(), |_, n| format!("fn {n}(s: str) -> int {{\ncount := 0\nfor c in s {{\ncount += 1\n}}\ncount\n}}"))
    }

    fn padding(&mut self) -> String {
        let count = self.char_count();
        self.helper("pad__".into(), |_, n| {
            // align: 0 left, 1 right, 2 centre
            format!("fn {n}(s: str, width: int, align: int, fill: str) -> str {{\nspace := width - {count}(s)\nif space <= 0 {{\nreturn s\n}}\nif align == 0 {{\ns + repeat(fill, space)\n}} else if align == 1 {{\nrepeat(fill, space) + s\n}} else {{\nrepeat(fill, space / 2) + s + repeat(fill, space - space / 2)\n}}\n}}")
        })
    }

    /// Zeros between the sign or prefix and the digits.
    fn zero_padding(&mut self) -> String {
        self.helper("zeros__".into(), |_, n| {
            format!("fn {n}(s: str, width: int, prefix: int) -> str {{\nhead := prefix\nif len(s) > 0 and (s[0] == 45 or s[0] == 43) {{\nhead += 1\n}}\nif len(s) >= width {{\nreturn s\n}}\nslice(s, 0, head) + repeat(\"0\", width - len(s)) + slice(s, head, len(s))\n}}")
        })
    }

    fn unsigned_decimal(&mut self) -> String {
        self.helper("u64_text__".into(), |_, n| {
            format!("fn {n}(x: int) -> str {{\nif x >= 0 {{\nreturn str(x)\n}}\nstr(udiv(x, 10)) + str(urem(x, 10))\n}}")
        })
    }

    fn radix(&mut self) -> String {
        self.helper("radix__".into(), |_, n| {
            format!("fn {n}(x: int, bits: int, upper: bool) -> str {{\ndigits := \"0123456789abcdef\"\nif upper {{\ndigits = \"0123456789ABCDEF\"\n}}\nv := x\nout := \"\"\nwhile true {{\nd := v & ((1 << bits) - 1)\nout = slice(digits, d, d + 1) + out\nv = ushr(v, bits)\nif v == 0 {{\nbreak\n}}\n}}\nout\n}}")
        })
    }

    /// The text of a float as Rust prints it: the fewest digits that read back as the same number.
    /// `debug` adds `.0` to whole numbers and uses an exponent for very large and small ones.
    pub fn float_display(&mut self) -> String {
        self.helper("big_mul__".into(), |_, n| {
            format!("fn {n}(a: [int], m: int) {{\ncarry := 0\nfor i in 0..len(a) {{\nv := a[i] * m + carry\na[i] = v % 1000000000\ncarry = v / 1000000000\n}}\nwhile carry > 0 {{\na.push(carry % 1000000000)\ncarry = carry / 1000000000\n}}\n}}")
        });
        self.helper("big_add__".into(), |_, n| {
            format!("fn {n}(a: [int], b: [int]) -> [int] {{\nout: [int] := []\ncarry := 0\ni := 0\nwhile i < len(a) or i < len(b) or carry > 0 {{\nv := carry\nif i < len(a) {{\nv += a[i]\n}}\nif i < len(b) {{\nv += b[i]\n}}\nout.push(v % 1000000000)\ncarry = v / 1000000000\ni += 1\n}}\nout\n}}")
        });
        self.helper("big_sub__".into(), |_, n| {
            format!("fn {n}(a: [int], b: [int]) {{\nborrow := 0\nfor i in 0..len(a) {{\nv := a[i] - borrow\nif i < len(b) {{\nv -= b[i]\n}}\nif v < 0 {{\nv += 1000000000\nborrow = 1\n}} else {{\nborrow = 0\n}}\na[i] = v\n}}\nwhile len(a) > 1 and a[len(a) - 1] == 0 {{\nunused := pop(a)\n}}\n}}")
        });
        self.helper("big_cmp__".into(), |_, n| {
            format!("fn {n}(a: [int], b: [int]) -> int {{\nif len(a) != len(b) {{\nif len(a) < len(b) {{\nreturn -1\n}}\nreturn 1\n}}\nfor k in 0..len(a) {{\ni := len(a) - 1 - k\nif a[i] != b[i] {{\nif a[i] < b[i] {{\nreturn -1\n}}\nreturn 1\n}}\n}}\n0\n}}")
        });
        self.helper("float_digits__".into(), |_, n| {
            // Burger and Dybvig's shortest-digits algorithm on exact big integers. Returns the digits;
            // the value is 0.DIGITS times ten to the power put in out[0].
            format!("fn {n}(mant: int, e: int, bottom: bool, out: [int]) -> str {{\neven := mant % 2 == 0\nr: [int] := [mant % 1000000000, mant / 1000000000]\nif r[1] == 0 {{\nunused := pop(r)\n}}\ns: [int] := [1]\nup: [int] := [1]\ndown: [int] := [1]\nif e >= 0 {{\nfor i in 0..e {{\nbig_mul__(r, 2)\nbig_mul__(up, 2)\nbig_mul__(down, 2)\n}}\nbig_mul__(r, 2)\nbig_mul__(s, 2)\n}} else {{\nbig_mul__(r, 2)\nfor i in 0..1 - e {{\nbig_mul__(s, 2)\n}}\n}}\nif bottom {{\nbig_mul__(r, 2)\nbig_mul__(s, 2)\nbig_mul__(up, 2)\n}}\nk := 0\nwhile true {{\nc := big_cmp__(big_add__(r, up), s)\nif c < 0 or (c == 0 and not even) {{\nbreak\n}}\nbig_mul__(s, 10)\nk += 1\n}}\nwhile true {{\nhigh := big_add__(r, up)\nbig_mul__(high, 10)\nc := big_cmp__(high, s)\nif c > 0 or (c == 0 and even) {{\nbreak\n}}\nbig_mul__(r, 10)\nbig_mul__(up, 10)\nbig_mul__(down, 10)\nk -= 1\n}}\nout.push(k)\ndigits := \"\"\nwhile true {{\nbig_mul__(r, 10)\nbig_mul__(up, 10)\nbig_mul__(down, 10)\nd := 0\nwhile big_cmp__(r, s) >= 0 {{\nbig_sub__(r, s)\nd += 1\n}}\nlow := big_cmp__(r, down)\nhigh := big_cmp__(big_add__(r, up), s)\nstop_low := low < 0 or (low == 0 and even)\nstop_high := high > 0 or (high == 0 and even)\nif not stop_low and not stop_high {{\ndigits = digits + str(d)\ncontinue\n}}\nif stop_high and not stop_low {{\nd += 1\n}} else if stop_high and stop_low {{\nif big_cmp__(big_add__(r, r), s) >= 0 {{\nd += 1\n}}\n}}\ndigits = digits + str(d)\nbreak\n}}\ndigits\n}}")
        });
        self.helper("float_text__".into(), |_, n| {
            format!("fn {n}(x: float, debug: bool) -> str {{\nraw := bits(x)\nsign := \"\"\nif raw < 0 {{\nsign = \"-\"\n}}\nexp := ushr(raw, 52) & 2047\nfrac := raw & 4503599627370495\nif exp == 2047 {{\nif frac != 0 {{\nreturn \"NaN\"\n}}\nreturn sign + \"inf\"\n}}\nif exp == 0 and frac == 0 {{\nif debug {{\nreturn sign + \"0.0\"\n}}\nreturn sign + \"0\"\n}}\nmant := frac\ne := -1074\nif exp != 0 {{\nmant = frac | 4503599627370496\ne = exp - 1075\n}}\nout: [int] := []\ndigits := float_digits__(mant, e, frac == 0 and exp > 1, out)\nk := out[0]\nn := len(digits)\nif debug and (k > 17 or k < -4) {{\nhead := slice(digits, 0, 1)\nif n > 1 {{\nhead = head + \".\" + slice(digits, 1, n)\n}}\nreturn sign + head + \"e\" + str(k - 1)\n}}\nif k <= 0 {{\nreturn sign + \"0.\" + repeat(\"0\", 0 - k) + digits\n}}\nif k >= n {{\nwhole := sign + digits + repeat(\"0\", k - n)\nif debug {{\nreturn whole + \".0\"\n}}\nreturn whole\n}}\nsign + slice(digits, 0, k) + \".\" + slice(digits, k, n)\n}}")
        })
    }

    /// Text in quotes with the escapes `{:?}` writes.
    fn quoted(&mut self, delimiter: char) -> String {
        let (name, q) = if delimiter == '"' { ("quote_str__", 34) } else { ("quote_char__", 39) };
        self.helper(name.into(), |_, n| {
            let d = quote(&delimiter.to_string());
            format!("fn {n}(s: str) -> str {{\nout := {d}\nfor c in s {{\nb := ord(c)\nif b == {q} or b == 92 {{\nout = out + \"\\\\\" + c\n}} else if b == 10 {{\nout = out + \"\\\\n\"\n}} else if b == 13 {{\nout = out + \"\\\\r\"\n}} else if b == 9 {{\nout = out + \"\\\\t\"\n}} else if b == 0 {{\nout = out + \"\\\\0\"\n}} else {{\nout = out + c\n}}\n}}\nout + {d}\n}}")
        })
    }

    fn display_impl(&mut self, adt: usize, trait_name: &str) -> Option<usize> {
        let prog = self.prog;
        for im in &prog.impls {
            let Some(tp) = &im.trait_path else { continue };
            if tp.last() != trait_name {
                continue;
            }
            if let Found::Item(Res::Adt(a)) = prog.resolve(im.module, match &im.target {
                Type::Path(p) => p,
                _ => continue,
            }, false)
                && a == adt
            {
                return im.fns.get("fmt").copied();
            }
        }
        None
    }

    fn derives(&self, adt: usize, what: &str) -> bool {
        self.prog.adts[adt].derives.iter().any(|d| d == what)
    }
}

impl<'e, 'p> F<'e, 'p> {
    /// What `{}` prints.
    pub fn display(&mut self, t: &Ty, v: &str, line: u32) -> String {
        match t {
            Ty::Str | Ty::Char => v.to_string(),
            Ty::Int(IntTy::U64) => {
                let n = self.g.unsigned_decimal();
                format!("{n}({v})")
            }
            Ty::Int(_) | Ty::Bool => format!("str({v})"),
            Ty::Float => {
                let n = self.g.float_display();
                format!("{n}({v}, false)")
            }
            Ty::Adt(id, args) => match self.g.display_impl(*id, "Display") {
                Some(def) => {
                    let i = self.g.instance(def, args.clone(), Some(t.clone()));
                    self.calls.push(i);
                    format!("{MARK}{i}{MARK}({v})")
                }
                None => {
                    self.error(line, "printing with {} a type without its own Display");
                    "\"\"".into()
                }
            },
            _ => {
                self.error(line, "printing this type with {}");
                "\"\"".into()
            }
        }
    }

    /// What `{:?}` prints.
    pub fn debug(&mut self, t: &Ty, v: &str, line: u32) -> String {
        match t {
            Ty::Int(_) | Ty::Bool => self.display(t, v, line),
            Ty::Float => {
                let n = self.g.float_display();
                format!("{n}({v}, true)")
            }
            Ty::Str => {
                let n = self.g.quoted('"');
                format!("{n}({v})")
            }
            Ty::Char => {
                let n = self.g.quoted('\'');
                format!("{n}({v})")
            }
            Ty::Unit => "\"()\"".into(),
            _ => {
                // A helper per type, written by a function context of its own.
                let name = format!("debug_{}__", self.g.mangle(t));
                if !self.g.helpers.contains_key(&name) {
                    self.g.helpers.insert(name.clone(), String::new());
                    let ty = self.g.bt_type(t, line);
                    let body = self.debug_body(t, line);
                    let text = format!("fn {name}(x: {ty}) -> str {{\n{body}\n}}");
                    self.g.helpers.insert(name.clone(), text);
                }
                format!("{name}({v})")
            }
        }
    }

    fn debug_body(&mut self, t: &Ty, line: u32) -> String {
        match t {
            Ty::Vec(x) => {
                let item = self.debug(x, "item", line);
                format!("out := \"[\"\nsep := \"\"\nfor item in x {{\nout = out + sep + {item}\nsep = \", \"\n}}\nout + \"]\"")
            }
            Ty::Set(x, sorted) => {
                let item = self.debug(x, "item", line);
                let over = if *sorted { "ks := keys(x)\nsort(ks)\n" } else { "ks := keys(x)\n" };
                format!("{over}out := \"\\{{\"\nsep := \"\"\nfor item in ks {{\nout = out + sep + {item}\nsep = \", \"\n}}\nout + \"\\}}\"")
            }
            Ty::Map(k, val, sorted) => {
                let key = self.debug(k, "key", line);
                let value = self.debug(val, "x[key]", line);
                let over = if *sorted { "ks := keys(x)\nsort(ks)\n" } else { "ks := keys(x)\n" };
                format!("{over}out := \"\\{{\"\nsep := \"\"\nfor key in ks {{\nout = out + sep + {key} + \": \" + {value}\nsep = \", \"\n}}\nout + \"\\}}\"")
            }
            Ty::Option(x) => {
                let inner = self.debug(x, "p", line);
                format!("match x {{\nnone => \"None\"\np => \"Some(\" + {inner} + \")\"\n}}")
            }
            Ty::Result(a, b) => {
                let ok = if **a == Ty::Unit { "\"()\"".to_string() } else {
                    let never = self.never(a, "no value", line);
                    self.debug(a, &format!("(x.v ?? {never})"), line)
                };
                let err = if **b == Ty::Unit { "\"()\"".to_string() } else {
                    let never = self.never(b, "no value", line);
                    self.debug(b, &format!("(x.e ?? {never})"), line)
                };
                format!("if x.ok {{\n\"Ok(\" + {ok} + \")\"\n}} else {{\n\"Err(\" + {err} + \")\"\n}}")
            }
            Ty::Tuple(ts) => {
                let parts: Vec<String> = ts.iter().enumerate().map(|(i, t)| self.debug(t, &format!("x.f{i}"), line)).collect();
                let close = if ts.len() == 1 { ",)" } else { ")" };
                format!("\"(\" + {} + \"{close}\"", parts.join(" + \", \" + "))
            }
            Ty::Adt(id, args) => {
                let id = *id;
                if let Some(def) = self.g.display_impl(id, "Debug") {
                    let i = self.g.instance(def, args.clone(), Some(t.clone()));
                    return format!("{MARK}{i}{MARK}(x)");
                }
                if !self.g.derives(id, "Debug") {
                    self.error(line, "printing with {:?} a type without Debug");
                }
                let prog = self.g.prog;
                let adt = &prog.adts[id];
                match &adt.body {
                    AdtBody::Struct(fields) => {
                        let fs = self.g.fields_of(id, None, args);
                        let values: Vec<String> = fs.iter().map(|(n, t)| self.debug(t, &format!("x.{n}"), line)).collect();
                        debug_shape(&adt.name, fields, &values)
                    }
                    AdtBody::Enum(vs) => {
                        let fieldless = self.g.fieldless(id);
                        let mut out = String::new();
                        for (i, variant) in vs.iter().enumerate() {
                            let values: Vec<String> = self
                                .g
                                .fields_of(id, Some(i), args)
                                .iter()
                                .map(|(n, t)| {
                                    let never = self.never(t, "no value", line);
                                    self.debug(t, &format!("(x.v{i}_{n} ?? {never})"), line)
                                })
                                .collect();
                            let shape = debug_shape(&variant.name, &variant.fields, &values);
                            let test = if fieldless { format!("x == {i}") } else { format!("x.tag == {i}") };
                            out.push_str(&format!("if {test} {{\nreturn {shape}\n}}\n"));
                        }
                        out + "\"\""
                    }
                }
            }
            _ => {
                self.error(line, "printing this type with {:?}");
                "\"\"".into()
            }
        }
    }

    fn count_value(&mut self, c: &Count, args: &[(String, Ty)]) -> String {
        match c {
            Count::Num(n) => n.to_string(),
            Count::Arg(i) => args.get(*i).map(|a| a.0.clone()).unwrap_or_else(|| "0".into()),
        }
    }

    /// The text a format string and its arguments make, as one BackTape expression.
    pub fn format(&mut self, args: &[Expr], line: u32) -> String {
        let Some(first) = args.first() else { return "\"\"".into() };
        let ExprKind::Lit(Lit::Str(template)) = &first.kind else {
            self.error(line, "a format string that is not written in place");
            return "\"\"".into();
        };
        let rest: Vec<&Expr> = args[1..].iter().collect();
        let values = self.operands_unowned(&rest);
        let typed: Vec<(String, Ty)> = values.into_iter().zip(rest.iter().map(|e| self.ty(e))).collect();
        let mut parts = Vec::new();
        for piece in parse_template(template) {
            match piece {
                Piece::Text(t) => parts.push(quote(&t)),
                Piece::Hole(s) => parts.push(self.hole(&s, &typed, line)),
            }
        }
        if parts.is_empty() { "\"\"".into() } else { parts.join(" + ") }
    }

    fn hole(&mut self, s: &Spec, args: &[(String, Ty)], line: u32) -> String {
        let Some((v, t)) = args.get(s.arg).cloned() else {
            self.error(line, "a format string with too few arguments");
            return "\"\"".into();
        };
        let precision = s.precision.as_ref().map(|c| self.count_value(c, args));
        let numeric = matches!(t, Ty::Int(_) | Ty::Float);
        let mut prefix_len = 0;
        let mut text = match s.kind.as_str() {
            "" | "?" => match (&t, &precision) {
                (Ty::Float, Some(p)) => {
                    let n = self.fresh("digits");
                    self.line(format!("{n} := {v}"));
                    match p.parse::<usize>() {
                        Ok(p) => format!("\"{{{n}:.{p}}}\""),
                        Err(_) => {
                            self.error(line, "a float precision that is not written in place");
                            "\"\"".into()
                        }
                    }
                }
                (Ty::Str, Some(p)) => {
                    let base = if s.kind == "?" { self.debug(&t, &v, line) } else { v.clone() };
                    format!("slice({base}, 0, min(len({base}), {p}))")
                }
                _ if s.kind == "?" => {
                    if s.alt {
                        self.error(line, "the pretty format {:#?}");
                    }
                    self.debug(&t, &v, line)
                }
                _ => self.display(&t, &v, line),
            },
            "x" | "X" | "o" | "b" => {
                let Ty::Int(k) = t else {
                    self.error(line, "a number format on something that is not a whole number");
                    return "\"\"".into();
                };
                let bits = match s.kind.as_str() {
                    "o" => 3,
                    "b" => 1,
                    _ => 4,
                };
                let low = if k.bits() == 64 { v.clone() } else { format!("{} & {}", paren(&v), (1i64 << k.bits()) - 1) };
                let n = self.g.radix();
                let digits = format!("{n}({low}, {bits}, {})", s.kind == "X");
                if s.alt {
                    prefix_len = 2;
                    format!("\"0{}\" + {digits}", if s.kind == "X" { "x" } else { &s.kind })
                } else {
                    digits
                }
            }
            other => {
                self.error(line, format!("the format {{:{other}}}"));
                "\"\"".into()
            }
        };
        if s.plus && numeric {
            let n = self.g.helper("plus__".into(), |_, n| format!("fn {n}(s: str) -> str {{\nif len(s) > 0 and s[0] == 45 {{\ns\n}} else {{\n\"+\" + s\n}}\n}}"));
            text = format!("{n}({text})");
        }
        if let Some(w) = &s.width {
            let w = self.count_value(w, args);
            if s.zero && numeric {
                let n = self.g.zero_padding();
                text = format!("{n}({text}, {w}, {prefix_len})");
            } else {
                let align = match s.align {
                    Some('<') => 0,
                    Some('>') => 1,
                    Some('^') => 2,
                    _ if numeric => 1,
                    _ => 0,
                };
                let n = self.g.padding();
                text = format!("{n}({text}, {w}, {align}, {})", quote(&s.fill.to_string()));
            }
        }
        text
    }
}

fn debug_shape(name: &str, fields: &Fields, values: &[String]) -> String {
    match fields {
        Fields::Unit => quote(name),
        Fields::Tuple(_) => format!("{} + {} + \")\"", quote(&format!("{name}(")), values.join(" + \", \" + ")),
        Fields::Named(fs) if fs.is_empty() => quote(name),
        Fields::Named(fs) => {
            let parts: Vec<String> = fs.iter().zip(values).map(|((n, _), v)| format!("{} + {v}", quote(&format!("{n}: ")))).collect();
            format!("{} + {} + \" \\}}\"", quote(&format!("{name} {{ ")), parts.join(" + \", \" + "))
        }
    }
}
