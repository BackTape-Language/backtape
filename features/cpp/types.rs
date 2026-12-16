//! Clang writes types as C++ source text. This reads the ones with a BackTape equivalent.

#[derive(Clone, PartialEq, Debug)]
pub enum Ty {
    Void,
    Bool,
    /// Width in bits and whether it is signed.
    Int(u32, bool),
    Float,
    Str,
    List(Box<Ty>),
    /// A list whose length the type gives: `int[4]`, `std::array<int, 4>`.
    Array(Box<Ty>, usize),
    Map(Box<Ty>, Box<Ty>),
    Record(String),
    /// `T *`: an array, or one record.
    Pointer(Box<Ty>),
    Stream,
    Unknown(String),
}

pub const INT: Ty = Ty::Int(32, true);

impl Ty {
    /// Copied by value in C and C++, shared by name in BackTape.
    pub fn aggregate(&self) -> bool {
        matches!(self, Ty::List(_) | Ty::Array(..) | Ty::Map(..) | Ty::Record(_))
    }

    /// The element of anything indexed.
    pub fn element(&self) -> Option<&Ty> {
        match self {
            Ty::List(t) | Ty::Array(t, _) | Ty::Pointer(t) | Ty::Map(_, t) => Some(t),
            _ => None,
        }
    }

    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Int(..))
    }
}

/// Splits `a, b<c, d>` at the outer commas.
pub fn arguments(text: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, 0);
    for (i, c) in text.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

/// `record` resolves a name the program declares.
pub fn parse(text: &str, record: &dyn Fn(&str) -> Option<Ty>) -> Ty {
    let mut t = text.trim();
    let unknown = || Ty::Unknown(text.to_string());
    // Split off before any `const` is stripped: in `const char *[8]` it is about the characters.
    if t.ends_with(']') {
        // `int[3][4]` is three lists of four.
        let Some(open) = t.find('[') else { return unknown() };
        let (element, dims) = t.split_at(open);
        let mut ty = parse(element, record);
        for dim in dims.split(['[', ']']).filter(|d| !d.is_empty()).rev() {
            let Ok(n) = dim.parse() else { return unknown() };
            ty = Ty::Array(Box::new(ty), n);
        }
        return ty;
    }
    // `const char *` is a string; the `const` is about the characters.
    let characters = t.strip_suffix("const").unwrap_or(t).trim_end();
    if matches!(characters, "const char *" | "const char*") {
        return Ty::Str;
    }
    loop {
        let before = t;
        for prefix in ["const ", "volatile ", "struct ", "class ", "enum ", "std::__1::", "std::"] {
            t = t.strip_prefix(prefix).unwrap_or(t);
        }
        for suffix in [" const", "*const", " restrict", "&", "&&", " _Nonnull", " _Nullable"] {
            if let Some(s) = t.strip_suffix(suffix) {
                t = if suffix == "*const" { &t[..s.len() + 1] } else { s };
            }
        }
        t = t.trim();
        if t == before {
            break;
        }
    }
    if let Some(found) = record(t) {
        return found;
    }
    if let Some(to) = t.strip_suffix('*') {
        let inner = parse(to, record);
        return match inner {
            Ty::Int(8, true) if to.trim_start().starts_with("const ") => Ty::Str,
            inner => Ty::Pointer(Box::new(inner)),
        };
    }
    if let Some((name, rest)) = t.split_once('<') {
        let Some(rest) = rest.strip_suffix('>') else { return unknown() };
        let args = arguments(rest);
        let of = |i: usize| Box::new(args.get(i).map_or_else(unknown, |a| parse(a, record)));
        return match name {
            "vector" | "initializer_list" => Ty::List(of(0)),
            "array" => args.get(1).and_then(|n| n.parse().ok()).map_or_else(unknown, |n| Ty::Array(of(0), n)),
            "map" | "unordered_map" if args.len() == 2 || args[2].starts_with("std::less") || args[2].starts_with("std::hash") => Ty::Map(of(0), of(1)),
            "basic_string" if args.first() == Some(&"char") => Ty::Str,
            "basic_ostream" => Ty::Stream,
            _ => unknown(),
        };
    }
    match t {
        "void" => Ty::Void,
        "bool" | "_Bool" => Ty::Bool,
        "char" | "signed char" => Ty::Int(8, true),
        "unsigned char" => Ty::Int(8, false),
        "short" => Ty::Int(16, true),
        "unsigned short" => Ty::Int(16, false),
        "int" => INT,
        "unsigned int" | "unsigned" => Ty::Int(32, false),
        "long" => Ty::Int(if cfg!(windows) { 32 } else { 64 }, true),
        "unsigned long" => Ty::Int(if cfg!(windows) { 32 } else { 64 }, false),
        "long long" => Ty::Int(64, true),
        "unsigned long long" => Ty::Int(64, false),
        "size_t" => Ty::Int(64, false),
        "ssize_t" | "__ssize_t" => Ty::Int(64, true),
        "double" => Ty::Float,
        "string" => Ty::Str,
        "ostream" => Ty::Stream,
        _ => unknown(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_types_clang_writes() {
        let none = |_: &str| None;
        assert_eq!(parse("const std::vector<std::string> &", &none), Ty::List(Box::new(Ty::Str)));
        assert_eq!(parse("int[3][4]", &none), Ty::Array(Box::new(Ty::Array(Box::new(INT), 4)), 3));
        assert_eq!(parse("const char *", &none), Ty::Str);
        assert_eq!(parse("const char *[8]", &none), Ty::Array(Box::new(Ty::Str), 8));
        assert_eq!(parse("char *", &none), Ty::Pointer(Box::new(Ty::Int(8, true))));
        assert_eq!(parse("std::map<std::string, int>", &none), Ty::Map(Box::new(Ty::Str), Box::new(INT)));
        assert_eq!(parse("float", &none), Ty::Unknown("float".into()));
    }
}
