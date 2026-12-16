//! The types of the standard-library methods, functions and macros the translator knows. Each is a
//! line of the table below: receiver, method, argument types and result, written like Rust.
//! Single capital letters are type variables; `Self` is the receiver's own type.

use super::*;
use crate::parser::parse_type_str;
use std::sync::OnceLock;

const METHODS: &str = r#"
Vec<T>.push(T) -> ()
Vec<T>.pop() -> Option<T>
Vec<T>.len() -> usize
Vec<T>.is_empty() -> bool
Vec<T>.get(usize) -> Option<T>
Vec<T>.get_mut(usize) -> Option<T>
Vec<T>.first() -> Option<T>
Vec<T>.last() -> Option<T>
Vec<T>.iter() -> Iter<T>
Vec<T>.iter_mut() -> Iter<T>
Vec<T>.into_iter() -> Iter<T>
Vec<T>.contains(T) -> bool
Vec<T>.clear() -> ()
Vec<T>.insert(usize; T) -> ()
Vec<T>.remove(usize) -> T
Vec<T>.swap_remove(usize) -> T
Vec<T>.extend(Iter<T>) -> ()
Vec<T>.extend_from_slice(Vec<T>) -> ()
Vec<T>.append(Vec<T>) -> ()
Vec<T>.truncate(usize) -> ()
Vec<T>.resize(usize; T) -> ()
Vec<T>.swap(usize; usize) -> ()
Vec<T>.reverse() -> ()
Vec<T>.sort() -> ()
Vec<T>.sort_unstable() -> ()
Vec<T>.sort_by(fn(T, T) -> Ordering) -> ()
Vec<T>.sort_unstable_by(fn(T, T) -> Ordering) -> ()
Vec<T>.sort_by_key(fn(T) -> K) -> ()
Vec<T>.sort_unstable_by_key(fn(T) -> K) -> ()
Vec<T>.dedup() -> ()
Vec<T>.retain(fn(T) -> bool) -> ()
Vec<T>.clone() -> Vec<T>
Vec<T>.to_vec() -> Vec<T>
Vec<T>.windows(usize) -> Iter<Vec<T>>
Vec<T>.chunks(usize) -> Iter<Vec<T>>
Vec<T>.split_at(usize) -> (Vec<T>, Vec<T>)
Vec<T>.starts_with(Vec<T>) -> bool
Vec<T>.ends_with(Vec<T>) -> bool
Vec<T>.is_sorted() -> bool
Vec<T>.binary_search(T) -> Result<usize, usize>
Vec<String>.join(String) -> String
Vec<String>.concat() -> String
Vec<Vec<T>>.concat() -> Vec<T>
String.len() -> usize
String.is_empty() -> bool
String.push(char) -> ()
String.push_str(String) -> ()
String.chars() -> Iter<char>
String.bytes() -> Iter<u8>
String.as_bytes() -> Vec<u8>
String.into_bytes() -> Vec<u8>
String.split(Pat) -> Iter<String>
String.split_whitespace() -> Iter<String>
String.lines() -> Iter<String>
File.lines() -> Iter<Result<String, String>>
File.split(u8) -> Iter<Result<Vec<u8>, String>>
String.trim() -> String
String.trim_start() -> String
String.trim_end() -> String
String.trim_matches(Pat) -> String
String.to_string() -> String
String.to_owned() -> String
String.clone() -> String
String.into() -> String
String.to_uppercase() -> String
String.to_lowercase() -> String
String.to_ascii_uppercase() -> String
String.to_ascii_lowercase() -> String
String.contains(Pat) -> bool
String.starts_with(Pat) -> bool
String.ends_with(Pat) -> bool
String.find(Pat) -> Option<usize>
String.rfind(Pat) -> Option<usize>
String.replace(Pat; String) -> String
String.as_str() -> String
String.repeat(usize) -> String
String.char_indices() -> Iter<(usize, char)>
String.strip_prefix(Pat) -> Option<String>
String.strip_suffix(Pat) -> Option<String>
String.split_once(Pat) -> Option<(String, String)>
String.rsplit_once(Pat) -> Option<(String, String)>
String.splitn(usize; Pat) -> Iter<String>
String.cmp(String) -> Ordering
String.partial_cmp(String) -> Option<Ordering>
String.eq_ignore_ascii_case(String) -> bool
String.truncate(usize) -> ()
String.clear() -> ()
String.pop() -> Option<char>
String.insert(usize; char) -> ()
String.is_char_boundary(usize) -> bool
char.is_alphabetic() -> bool
char.is_numeric() -> bool
char.is_alphanumeric() -> bool
char.is_ascii_digit() -> bool
char.is_digit(u32) -> bool
char.is_ascii_alphabetic() -> bool
char.is_ascii_alphanumeric() -> bool
char.is_ascii_uppercase() -> bool
char.is_ascii_lowercase() -> bool
char.is_ascii_punctuation() -> bool
char.is_ascii_whitespace() -> bool
char.is_ascii() -> bool
char.is_uppercase() -> bool
char.is_lowercase() -> bool
char.is_whitespace() -> bool
char.to_ascii_uppercase() -> char
char.to_ascii_lowercase() -> char
char.to_digit(u32) -> Option<u32>
char.to_string() -> String
char.clone() -> char
char.cmp(char) -> Ordering
char.len_utf8() -> usize
Int.abs() -> Self
Int.pow(u32) -> Self
Int.min(Self) -> Self
Int.max(Self) -> Self
Int.clamp(Self; Self) -> Self
Int.wrapping_add(Self) -> Self
Int.wrapping_sub(Self) -> Self
Int.wrapping_mul(Self) -> Self
Int.wrapping_neg() -> Self
Int.wrapping_shl(u32) -> Self
Int.wrapping_shr(u32) -> Self
Int.checked_add(Self) -> Option<Self>
Int.checked_sub(Self) -> Option<Self>
Int.checked_mul(Self) -> Option<Self>
Int.checked_div(Self) -> Option<Self>
Int.checked_rem(Self) -> Option<Self>
Int.checked_pow(u32) -> Option<Self>
Int.saturating_add(Self) -> Self
Int.saturating_sub(Self) -> Self
Int.saturating_mul(Self) -> Self
Int.rem_euclid(Self) -> Self
Int.div_euclid(Self) -> Self
Int.signum() -> Self
Int.count_ones() -> u32
Int.count_zeros() -> u32
Int.leading_zeros() -> u32
Int.trailing_zeros() -> u32
Int.is_power_of_two() -> bool
Int.abs_diff(Self) -> Self
Int.unsigned_abs() -> Self
Int.is_positive() -> bool
Int.is_negative() -> bool
Int.rotate_left(u32) -> Self
Int.rotate_right(u32) -> Self
Int.to_string() -> String
Int.clone() -> Self
Int.cmp(Self) -> Ordering
Int.partial_cmp(Self) -> Option<Ordering>
f64.sqrt() -> f64
f64.cbrt() -> f64
f64.abs() -> f64
f64.floor() -> f64
f64.ceil() -> f64
f64.round() -> f64
f64.trunc() -> f64
f64.fract() -> f64
f64.sin() -> f64
f64.cos() -> f64
f64.tan() -> f64
f64.asin() -> f64
f64.acos() -> f64
f64.atan() -> f64
f64.atan2(f64) -> f64
f64.exp() -> f64
f64.ln() -> f64
f64.log10() -> f64
f64.log2() -> f64
f64.log(f64) -> f64
f64.powi(i32) -> f64
f64.powf(f64) -> f64
f64.hypot(f64) -> f64
f64.signum() -> f64
f64.min(f64) -> f64
f64.max(f64) -> f64
f64.clamp(f64; f64) -> f64
f64.to_degrees() -> f64
f64.to_radians() -> f64
f64.is_nan() -> bool
f64.is_infinite() -> bool
f64.is_finite() -> bool
f64.to_string() -> String
f64.clone() -> f64
f64.partial_cmp(f64) -> Option<Ordering>
f64.total_cmp(f64) -> Ordering
bool.then_some(T) -> Option<T>
bool.then(fn() -> T) -> Option<T>
bool.to_string() -> String
bool.clone() -> bool
Option<T>.is_some() -> bool
Option<T>.is_none() -> bool
Option<T>.unwrap() -> T
Option<T>.expect(String) -> T
Option<T>.unwrap_or(T) -> T
Option<T>.unwrap_or_else(fn() -> T) -> T
Option<T>.unwrap_or_default() -> T
Option<T>.map(fn(T) -> U) -> Option<U>
Option<T>.and_then(fn(T) -> Option<U>) -> Option<U>
Option<T>.ok_or(E) -> Result<T, E>
Option<T>.ok_or_else(fn() -> E) -> Result<T, E>
Option<T>.filter(fn(T) -> bool) -> Option<T>
Option<T>.cloned() -> Option<T>
Option<T>.copied() -> Option<T>
Option<T>.as_ref() -> Option<T>
Option<T>.as_mut() -> Option<T>
Option<T>.as_deref() -> Option<T>
Option<T>.take() -> Option<T>
Option<T>.map_or(U; fn(T) -> U) -> U
Option<T>.or(Option<T>) -> Option<T>
Option<T>.or_else(fn() -> Option<T>) -> Option<T>
Option<T>.is_some_and(fn(T) -> bool) -> bool
Option<T>.clone() -> Option<T>
Option<T>.iter() -> Iter<T>
Result<T,E>.is_ok() -> bool
Result<T,E>.is_err() -> bool
Result<T,E>.unwrap() -> T
Result<T,E>.expect(String) -> T
Result<T,E>.unwrap_err() -> E
Result<T,E>.unwrap_or(T) -> T
Result<T,E>.unwrap_or_else(fn(E) -> T) -> T
Result<T,E>.unwrap_or_default() -> T
Result<T,E>.map(fn(T) -> U) -> Result<U, E>
Result<T,E>.map_err(fn(E) -> F) -> Result<T, F>
Result<T,E>.and_then(fn(T) -> Result<U, E>) -> Result<U, E>
Result<T,E>.ok() -> Option<T>
Result<T,E>.err() -> Option<E>
Result<T,E>.clone() -> Result<T, E>
Map<K,V>.insert(K; V) -> Option<V>
Map<K,V>.get(K) -> Option<V>
Map<K,V>.get_mut(K) -> Option<V>
Map<K,V>.contains_key(K) -> bool
Map<K,V>.remove(K) -> Option<V>
Map<K,V>.entry(K) -> Entry<K, V>
Map<K,V>.len() -> usize
Map<K,V>.is_empty() -> bool
Map<K,V>.keys() -> Iter<K>
Map<K,V>.values() -> Iter<V>
Map<K,V>.values_mut() -> Iter<V>
Map<K,V>.iter() -> Iter<(K, V)>
Map<K,V>.iter_mut() -> Iter<(K, V)>
Map<K,V>.into_iter() -> Iter<(K, V)>
Map<K,V>.clear() -> ()
Map<K,V>.clone() -> Map<K, V>
Map<K,V>.extend(Iter<(K, V)>) -> ()
Entry<K,V>.or_insert(V) -> V
Entry<K,V>.or_insert_with(fn() -> V) -> V
Entry<K,V>.or_default() -> V
Set<T>.insert(T) -> bool
Set<T>.contains(T) -> bool
Set<T>.remove(T) -> bool
Set<T>.len() -> usize
Set<T>.is_empty() -> bool
Set<T>.iter() -> Iter<T>
Set<T>.into_iter() -> Iter<T>
Set<T>.clear() -> ()
Set<T>.clone() -> Set<T>
Set<T>.extend(Iter<T>) -> ()
Range<T>.contains(T) -> bool
Range<T>.len() -> usize
Range<T>.is_empty() -> bool
Iter<T>.map(fn(T) -> U) -> Iter<U>
Iter<T>.filter(fn(T) -> bool) -> Iter<T>
Iter<T>.enumerate() -> Iter<(usize, T)>
Iter<T>.zip(Iter<U>) -> Iter<(T, U)>
Iter<T>.rev() -> Iter<T>
Iter<T>.chain(Iter<T>) -> Iter<T>
Iter<T>.take(usize) -> Iter<T>
Iter<T>.skip(usize) -> Iter<T>
Iter<T>.step_by(usize) -> Iter<T>
Iter<T>.take_while(fn(T) -> bool) -> Iter<T>
Iter<T>.skip_while(fn(T) -> bool) -> Iter<T>
Iter<T>.filter_map(fn(T) -> Option<U>) -> Iter<U>
Iter<T>.flat_map(fn(T) -> Iter<U>) -> Iter<U>
Iter<Vec<T>>.flatten() -> Iter<T>
Iter<T>.cloned() -> Iter<T>
Iter<T>.copied() -> Iter<T>
Iter<T>.into_iter() -> Iter<T>
Iter<T>.inspect(fn(T) -> ()) -> Iter<T>
Iter<T>.sum() -> T
Iter<T>.product() -> T
Iter<T>.count() -> usize
Iter<T>.min() -> Option<T>
Iter<T>.max() -> Option<T>
Iter<T>.min_by_key(fn(T) -> K) -> Option<T>
Iter<T>.max_by_key(fn(T) -> K) -> Option<T>
Iter<T>.min_by(fn(T, T) -> Ordering) -> Option<T>
Iter<T>.max_by(fn(T, T) -> Ordering) -> Option<T>
Iter<T>.any(fn(T) -> bool) -> bool
Iter<T>.all(fn(T) -> bool) -> bool
Iter<T>.find(fn(T) -> bool) -> Option<T>
Iter<T>.position(fn(T) -> bool) -> Option<usize>
Iter<T>.fold(U; fn(U, T) -> U) -> U
Iter<T>.for_each(fn(T) -> ()) -> ()
Iter<T>.last() -> Option<T>
Iter<T>.nth(usize) -> Option<T>
Ordering.reverse() -> Ordering
Ordering.then(Ordering) -> Ordering
Ordering.then_with(fn() -> Ordering) -> Ordering
Ordering.is_lt() -> bool
Ordering.is_gt() -> bool
Ordering.is_eq() -> bool
"#;

/// Functions named by a path, and the constants.
const PATHS: &str = r#"
Vec::new() -> Vec<T>
Vec::with_capacity(usize) -> Vec<T>
String::new() -> String
String::from(String) -> String
String::with_capacity(usize) -> String
HashMap::new() -> Map<K, V>
HashMap::with_capacity(usize) -> Map<K, V>
BTreeMap::new() -> Map<K, V>
HashSet::new() -> Set<T>
BTreeSet::new() -> Set<T>
Some(T) -> Option<T>
Ok(T) -> Result<T, E>
Err(E) -> Result<T, E>
max(T; T) -> T
min(T; T) -> T
Box::new(T) -> T
char::from_u32(u32) -> Option<char>
char::from_digit(u32; u32) -> Option<char>
char::from(u8) -> char
String::from_utf8(Vec<u8>) -> Result<String, String>
String::from_utf8_lossy(Vec<u8>) -> String
File::open(String) -> Result<File, String>
BufReader::new(File) -> File
read_to_string(String) -> Result<String, String>
"#;

pub struct Sig {
    pub head: String,
    pub recv: Option<Type>,
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Type,
}

fn split_top(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![];
    let (mut depth, mut cur) = (0i32, String::new());
    for c in s.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == sep && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn parse_sigs(table: &str, methods: bool) -> Vec<Sig> {
    let mut out = vec![];
    for line in table.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (left, ret) = line.rsplit_once(" -> ").expect("a signature has ->");
        let open = left.find("(").unwrap();
        // The parameter list is the last parenthesis group; fn types inside use `fn(...)` too.
        let (front, params) = {
            let mut depth = 0;
            let mut start = 0;
            for (i, c) in left.char_indices() {
                if c == '<' {
                    depth += 1;
                } else if c == '>' {
                    depth -= 1;
                } else if c == '(' && depth == 0 {
                    start = i;
                    break;
                }
            }
            let _ = open;
            (&left[..start], &left[start + 1..left.len() - 1])
        };
        let params: Vec<Type> = split_top(params, ';').iter().map(|p| parse_type_str(p.trim()).unwrap_or_else(|| panic!("bad type {p} in {line}"))).collect();
        let ret = parse_type_str(ret.trim()).unwrap_or_else(|| panic!("bad type {ret} in {line}"));
        if methods {
            let dot = {
                let mut depth = 0;
                let mut at = 0;
                for (i, c) in front.char_indices() {
                    match c {
                        '<' => depth += 1,
                        '>' => depth -= 1,
                        '.' if depth == 0 => {
                            at = i;
                            break;
                        }
                        _ => {}
                    }
                }
                at
            };
            let (recv, name) = (&front[..dot], &front[dot + 1..]);
            let head = recv.split('<').next().unwrap().to_string();
            let recv_ty = if head == "Int" { None } else { parse_type_str(recv) };
            out.push(Sig { head, recv: recv_ty, name: name.to_string(), params, ret });
        } else {
            out.push(Sig { head: String::new(), recv: None, name: front.to_string(), params, ret });
        }
    }
    out
}

pub fn method_sigs() -> &'static Vec<Sig> {
    static S: OnceLock<Vec<Sig>> = OnceLock::new();
    S.get_or_init(|| parse_sigs(METHODS, true))
}

pub fn path_sigs() -> &'static Vec<Sig> {
    static S: OnceLock<Vec<Sig>> = OnceLock::new();
    S.get_or_init(|| parse_sigs(PATHS, false))
}

/// Which table section a receiver type is looked up in.
pub fn head_of(t: &Ty) -> &'static str {
    match t {
        Ty::Vec(_) => "Vec",
        Ty::Str => "String",
        Ty::File => "File",
        Ty::Char => "char",
        Ty::Int(_) => "Int",
        Ty::Float => "f64",
        Ty::Bool => "bool",
        Ty::Option(_) => "Option",
        Ty::Result(..) => "Result",
        Ty::Map(..) => "Map",
        Ty::Set(..) => "Set",
        Ty::Range(_) => "Range",
        Ty::Iter(_) => "Iter",
        Ty::Entry(..) => "Entry",
        Ty::Ordering => "Ordering",
        _ => "",
    }
}

fn type_vars(t: &Type, out: &mut Vec<String>) {
    match t {
        Type::Path(p) => {
            if p.segs.len() == 1 && p.segs[0].name.len() == 1 && p.segs[0].name.chars().all(|c| c.is_ascii_uppercase()) && !out.contains(&p.segs[0].name) {
                out.push(p.segs[0].name.clone());
            }
            for s in &p.segs {
                for a in &s.args {
                    type_vars(a, out);
                }
            }
        }
        Type::Ref(t, _) | Type::Slice(t) | Type::Array(t, _) => type_vars(t, out),
        Type::Tuple(ts) => ts.iter().for_each(|t| type_vars(t, out)),
        Type::Fn(a, r) | Type::ImplFn(a, r) => {
            a.iter().for_each(|t| type_vars(t, out));
            type_vars(r, out);
        }
        _ => {}
    }
}

/// Makes the pattern's map ordering the actual one's.
fn same_flags(pattern: Ty, actual: &Ty) -> Ty {
    match (pattern, actual) {
        (Ty::Map(k, v, _), Ty::Map(_, _, f)) => Ty::Map(k, v, *f),
        (Ty::Set(t, _), Ty::Set(_, f)) => Ty::Set(t, *f),
        (p, _) => p,
    }
}

impl<'p> Cx<'p> {
    pub(super) fn lower_in(&mut self, t: &Type, env: &HashMap<String, Ty>, self_ty: Option<&Ty>) -> Ty {
        match lower_type(self.prog, &mut self.inf, self.module, env, self_ty, None, t) {
            Ok(t) => t,
            Err((l, w)) => {
                self.error(l, w);
                Ty::Unit
            }
        }
    }

    /// The parameter and result types of a standard method on this receiver.
    pub(super) fn std_method_sig(&mut self, recv: &Ty, name: &str) -> Option<(Vec<Ty>, Ty)> {
        let head = head_of(recv);
        if head.is_empty() {
            return None;
        }
        for sig in method_sigs() {
            if sig.head != head || sig.name != name {
                continue;
            }
            let mut vars = vec![];
            if let Some(r) = &sig.recv {
                type_vars(r, &mut vars);
            }
            sig.params.iter().for_each(|t| type_vars(t, &mut vars));
            type_vars(&sig.ret, &mut vars);
            let env: HashMap<String, Ty> = vars.into_iter().map(|v| (v, self.inf.fresh())).collect();
            let mark = self.inf.snapshot();
            if let Some(r) = &sig.recv {
                let pat = self.lower_in(r, &env, Some(recv));
                let pat = same_flags(pat, recv);
                if !self.inf.unify(&pat, recv) {
                    self.inf.restore(mark);
                    continue;
                }
            }
            let params = sig.params.iter().map(|t| self.lower_in(t, &env, Some(recv))).collect();
            let ret = self.lower_in(&sig.ret, &env, Some(recv));
            return Some((params, ret));
        }
        None
    }

    /// Checks an argument against a parameter, letting anything that can be looped over stand for an iterator.
    fn check_arg(&mut self, a: &Expr, param: &Ty) {
        let at = self.expr(a, Some(param));
        let p = self.inf.shallow(param);
        if let Ty::Iter(item) = &p {
            let item = (**item).clone();
            let aty = self.inf.shallow(&at);
            let lifted = match aty {
                Ty::Vec(t) | Ty::Range(t) | Ty::Iter(t) | Ty::Set(t, _) | Ty::Option(t) => Some(*t),
                Ty::Map(k, v, _) => Some(Ty::Tuple(vec![*k, *v])),
                _ => None,
            };
            if let Some(t) = lifted {
                self.unify_at(a.line, &t, &item, "an argument");
                return;
            }
        }
        self.unify_at(a.line, &at, param, "an argument");
    }

    pub(super) fn method(&mut self, e: &Expr, recv: &Expr, name: &str, turbofish: &[Type], args: &[Expr], expected: Option<&Ty>) -> Ty {
        let line = e.line;
        let mut rt = self.expr(recv, None);
        if matches!(self.inf.shallow(&rt), Ty::Var(_)) {
            self.flush(false);
            rt = self.inf.shallow(&rt);
        }
        // Methods the program defines come first.
        if !matches!(self.inf.shallow(&rt), Ty::Var(_))
            && let Some(hit) = self.find_method(&rt, name, line)
        {
            return match hit {
                MethodHit::Fn { def, env, self_ty } => {
                    let names = generic_names(self.prog, def);
                    let mut env = env;
                    let explicit: Vec<Type> = turbofish.to_vec();
                    let own = self.prog.fns[def].decl.generics.params.len();
                    let nimpl = names.len() - own;
                    let mut targs = Vec::new();
                    for (i, n) in names.iter().enumerate() {
                        let t = if i >= nimpl && i - nimpl < explicit.len() {
                            self.lower(&explicit[i - nimpl]).unwrap_or_else(|(l, w)| {
                                self.error(l, w);
                                Ty::Unit
                            })
                        } else {
                            env.get(n).cloned().unwrap_or_else(|| self.inf.fresh())
                        };
                        env.insert(n.clone(), t.clone());
                        targs.push(t);
                    }
                    let (params, ret) = self.signature(def, &env, Some(&self_ty));
                    let has_self = self.prog.fns[def].decl.receiver.is_some();
                    if !has_self {
                        self.error(line, format!("{name} is not a method"));
                        return ret;
                    }
                    if params.len() != args.len() + 1 {
                        self.error(line, format!("a call of {name} with {} arguments where {} are wanted", args.len(), params.len() - 1));
                        return ret;
                    }
                    if let Some(x) = expected {
                        let mark = self.inf.snapshot();
                        if !self.inf.unify(&ret, x) {
                            self.inf.restore(mark);
                        }
                    }
                    for (a, p) in args.iter().zip(&params[1..]) {
                        self.check_arg(a, p);
                    }
                    self.out.res.insert(e.id, Resolved::Fn { def, targs, self_ty: Some(self_ty) });
                    ret
                }
                MethodHit::Const(_) => {
                    self.error(line, format!("{name} is a constant, not a method"));
                    Ty::Unit
                }
            };
        }
        let rs = self.inf.shallow(&rt);
        // A type without the method of its own: generic things every type with the derive has.
        if matches!(name, "clone" | "to_owned" | "borrow" | "as_ref" | "as_mut" | "into" | "to_vec") && args.is_empty()
            && (!matches!(rs, Ty::Vec(_) | Ty::Str | Ty::Option(_)) || name == "as_ref" && matches!(rs, Ty::Str))
        {
            self.out.res.insert(e.id, Resolved::StdMethod(name.into()));
            return rt;
        }
        if matches!(name, "eq" | "ne" | "lt" | "le" | "gt" | "ge") && args.len() == 1 {
            let at = self.expr(&args[0], Some(&rt));
            self.unify_at(line, &at, &rt, "a comparison");
            self.out.res.insert(e.id, Resolved::StdMethod(name.into()));
            return Ty::Bool;
        }
        if matches!(name, "cmp" | "partial_cmp") && args.len() == 1 && !matches!(rs, Ty::Int(_) | Ty::Str | Ty::Char | Ty::Float) {
            let at = self.expr(&args[0], Some(&rt));
            self.unify_at(line, &at, &rt, "a comparison");
            self.out.res.insert(e.id, Resolved::StdMethod(name.into()));
            return if name == "cmp" { Ty::Ordering } else { Ty::Option(Box::new(Ty::Ordering)) };
        }
        if name == "to_string" && args.is_empty() {
            self.out.res.insert(e.id, Resolved::StdMethod(name.into()));
            return Ty::Str;
        }
        // The iterator methods work on a range as they do on an iterator.
        let lookup = match &rs {
            Ty::Range(t) if name != "contains" && name != "len" && name != "is_empty" => Ty::Iter(t.clone()),
            other => other.clone(),
        };
        match name {
            "collect" => {
                let item = match &lookup {
                    Ty::Iter(t) => (**t).clone(),
                    _ => {
                        self.error(line, "collect() on something that is not an iterator");
                        return Ty::Unit;
                    }
                };
                let target = match turbofish.first() {
                    Some(t) => self.lower(t).unwrap_or_else(|(l, w)| {
                        self.error(l, w);
                        Ty::Unit
                    }),
                    None => match expected {
                        Some(x) => x.clone(),
                        None => self.inf.fresh(),
                    },
                };
                self.out.res.insert(e.id, Resolved::StdMethod("collect".into()));
                if !self.collect_into(&target, &item, line, false) {
                    self.pending.push((target.clone(), item, line));
                }
                return target;
            }
            "parse" if matches!(rs, Ty::Str) => {
                let t = match turbofish.first() {
                    Some(t) => self.lower(t).unwrap_or_else(|(l, w)| {
                        self.error(l, w);
                        Ty::Unit
                    }),
                    None => self.inf.fresh(),
                };
                self.out.res.insert(e.id, Resolved::StdMethod("parse".into()));
                let error = self.inf.fresh();
                self.parses.push((t.clone(), error.clone(), line));
                self.flush(false);
                return Ty::Result(Box::new(t), Box::new(error));
            }
            "sum" | "product" if matches!(lookup, Ty::Iter(_)) => {
                if let (Ty::Iter(item), Some(t)) = (&lookup, turbofish.first()) {
                    let t = self.lower(t).unwrap_or(Ty::Unit);
                    self.unify_at(line, item, &t, "sum");
                }
            }
            "peekable" | "next" | "by_ref" | "windows_mut" => {
                self.error(line, format!("the iterator method {name} (an iterator kept in a variable)"));
                return Ty::Unit;
            }
            _ => {}
        }
        match self.std_method_sig(&lookup, name) {
            Some((params, ret)) => {
                if params.len() != args.len() {
                    self.error(line, format!("{name} takes {} arguments, not {}", params.len(), args.len()));
                    return ret;
                }
                for (a, p) in args.iter().zip(&params) {
                    self.check_arg(a, p);
                }
                self.out.res.insert(e.id, Resolved::StdMethod(name.into()));
                ret
            }
            None => {
                let shown = show(&self.prog_names(), &self.inf.resolve(&rt));
                if matches!(rs, Ty::Var(_)) {
                    self.error(line, format!("the type before .{name}() is not known here"));
                } else {
                    self.error(line, format!("the method {name} on {shown} is not supported"));
                }
                for a in args {
                    self.expr(a, None);
                }
                Ty::Unit
            }
        }
    }

    /// `Vec::new`, `Some`, `i32::MAX` and other items that come from the standard library.
    pub(super) fn std_path(&mut self, e: &Expr, p: &Path, segs: &[String], _expected: Option<&Ty>) -> Ty {
        let line = e.line;
        let n = segs.len();
        let last = segs[n - 1].as_str();
        let prev = if n >= 2 { segs[n - 2].as_str() } else { "" };
        if last == "None" {
            self.out.res.insert(e.id, Resolved::Std("None".into()));
            return Ty::Option(Box::new(self.inf.fresh()));
        }
        // Constants.
        if let Some(k) = IntTy::from_name(prev) {
            match last {
                "MAX" | "MIN" => {
                    self.out.res.insert(e.id, Resolved::Std(format!("{prev}::{last}")));
                    return Ty::Int(k);
                }
                "BITS" => {
                    self.out.res.insert(e.id, Resolved::Std(format!("{prev}::BITS")));
                    return Ty::Int(IntTy::U32);
                }
                "from" | "try_from" => {
                    let arg = self.inf.fresh();
                    let r = if last == "from" { Ty::Int(k) } else { Ty::Result(Box::new(Ty::Int(k)), Box::new(Ty::Str)) };
                    self.out.res.insert(e.id, Resolved::Std(format!("{prev}::{last}")));
                    return Ty::Fn(vec![arg], Box::new(r));
                }
                "from_str_radix" => {
                    self.out.res.insert(e.id, Resolved::Std(format!("{prev}::from_str_radix")));
                    return Ty::Fn(vec![Ty::Str, Ty::Int(IntTy::U32)], Box::new(Ty::Result(Box::new(Ty::Int(k)), Box::new(Ty::Str))));
                }
                _ => {}
            }
        }
        if prev == "f64" || prev == "consts" || prev == "" {
            let float_consts = ["MAX", "MIN", "INFINITY", "NEG_INFINITY", "NAN", "EPSILON", "MIN_POSITIVE", "PI", "E", "TAU", "SQRT_2", "LN_2", "LN_10", "FRAC_PI_2", "FRAC_PI_4", "FRAC_1_SQRT_2"];
            if float_consts.contains(&last) && (prev != "" || last.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())) && !matches!(last, "MAX" | "MIN") || (prev == "f64" && matches!(last, "MAX" | "MIN")) {
                self.out.res.insert(e.id, Resolved::Std(format!("f64::{last}")));
                return Ty::Float;
            }
        }
        if prev == "f64" && last == "from" {
            let arg = self.inf.fresh();
            self.out.res.insert(e.id, Resolved::Std("f64::from".into()));
            return Ty::Fn(vec![arg], Box::new(Ty::Float));
        }
        if prev == "Ordering" && matches!(last, "Less" | "Equal" | "Greater") {
            self.out.res.insert(e.id, Resolved::Std(format!("Ordering::{last}")));
            return Ty::Ordering;
        }
        // Functions from the path table.
        let key = if n >= 2 && prev.chars().next().is_some_and(|c| c.is_uppercase() || c == 'c' || c == 's') && matches!(prev, "Vec" | "String" | "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet" | "Box" | "char" | "File" | "BufReader") {
            format!("{prev}::{last}")
        } else {
            last.to_string()
        };
        if let Some(sig) = path_sigs().iter().find(|s| s.name == key) {
            let mut vars = vec![];
            sig.params.iter().for_each(|t| type_vars(t, &mut vars));
            type_vars(&sig.ret, &mut vars);
            let env: HashMap<String, Ty> = vars.into_iter().map(|v| (v, self.inf.fresh())).collect();
            let params: Vec<Ty> = sig.params.iter().map(|t| self.lower_in(t, &env, None)).collect();
            let mut ret = self.lower_in(&sig.ret, &env, None);
            if key == "BTreeMap::new" {
                if let Ty::Map(k, v, _) = ret {
                    ret = Ty::Map(k, v, true);
                }
            }
            if key == "BTreeSet::new" {
                if let Ty::Set(t, _) = ret {
                    ret = Ty::Set(t, true);
                }
            }
            // `Vec::<i32>::new()` and `HashMap::<K, V>::new()` name their types.
            if let Some(seg) = p.segs.get(n.saturating_sub(2))
                && !seg.args.is_empty()
            {
                let args: Vec<Ty> = seg.args.iter().map(|t| self.lower(t).unwrap_or(Ty::Unit)).collect();
                let want = match (prev, args.len()) {
                    ("Vec", 1) => Some(Ty::Vec(Box::new(args[0].clone()))),
                    ("HashMap" | "BTreeMap", 2) => Some(Ty::Map(Box::new(args[0].clone()), Box::new(args[1].clone()), prev == "BTreeMap")),
                    ("HashSet" | "BTreeSet", 1) => Some(Ty::Set(Box::new(args[0].clone()), prev == "BTreeSet")),
                    _ => None,
                };
                if let Some(w) = want {
                    self.unify_at(line, &ret, &w, "a type argument");
                }
            }
            self.out.res.insert(e.id, Resolved::Std(key));
            return Ty::Fn(params, Box::new(ret));
        }
        // A method named by its type, used as a function: `String::len`, `char::is_alphabetic`, `i32::abs`.
        let kind_ty = match prev {
            "String" | "str" => Some(Ty::Str),
            "char" => Some(Ty::Char),
            "f64" => Some(Ty::Float),
            "bool" => Some(Ty::Bool),
            p if IntTy::from_name(p).is_some() => Some(Ty::Int(IntTy::from_name(p).unwrap())),
            _ => None,
        };
        if let Some(kt) = kind_ty
            && let Some((params, ret)) = self.std_method_sig(&kt, last)
        {
            let mut all = vec![kt];
            all.extend(params);
            self.out.res.insert(e.id, Resolved::Std(format!("method:{}", last)));
            return Ty::Fn(all, Box::new(ret));
        }
        if prev == "ToString" && last == "to_string" {
            let a = self.inf.fresh();
            self.out.res.insert(e.id, Resolved::Std("method:to_string".into()));
            return Ty::Fn(vec![a], Box::new(Ty::Str));
        }
        self.error(line, format!("{} is not supported", p.text()));
        Ty::Unit
    }

    pub(super) fn macro_call(&mut self, e: &Expr, name: &str, args: &[Expr], _expected: Option<&Ty>) -> Ty {
        let line = e.line;
        // Arguments after the format string: any type that prints.
        let check_all = |this: &mut Self, xs: &[Expr]| {
            for x in xs {
                this.expr(x, None);
            }
        };
        match name {
            "println" | "print" | "eprintln" | "eprint" => {
                check_all(self, args);
                Ty::Unit
            }
            "format" => {
                check_all(self, args);
                Ty::Str
            }
            "panic" | "unreachable" | "todo" | "unimplemented" => {
                check_all(self, args);
                Ty::Never
            }
            "write" | "writeln" => {
                check_all(self, args);
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str))
            }
            "assert" => {
                if let Some(c) = args.first() {
                    let t = self.expr(c, Some(&Ty::Bool));
                    self.unify_at(line, &t, &Ty::Bool, "assert!");
                }
                check_all(self, &args[1.min(args.len())..]);
                Ty::Unit
            }
            "assert_eq" | "assert_ne" => {
                if args.len() >= 2 {
                    let a = self.expr(&args[0], None);
                    let b = self.expr(&args[1], Some(&a));
                    self.unify_at(line, &a, &b, "assert_eq!");
                    check_all(self, &args[2..]);
                }
                Ty::Unit
            }
            "vec" => {
                let item = match _expected.map(|t| self.inf.shallow(t)) {
                    Some(Ty::Vec(t)) => *t,
                    _ => self.inf.fresh(),
                };
                for x in args {
                    let t = self.expr(x, Some(&item));
                    self.unify_at(x.line, &t, &item, "a vec!");
                }
                Ty::Vec(Box::new(item))
            }
            "vec_repeat" => {
                let item = match _expected.map(|t| self.inf.shallow(t)) {
                    Some(Ty::Vec(t)) => *t,
                    _ => self.inf.fresh(),
                };
                let t = self.expr(&args[0], Some(&item));
                self.unify_at(line, &t, &item, "a vec!");
                let n = self.expr(&args[1], Some(&Ty::Int(IntTy::Usize)));
                self.unify_at(line, &n, &Ty::Int(IntTy::Usize), "a vec! length");
                Ty::Vec(Box::new(item))
            }
            "dbg" => self.expr(&args[0], None),
            other => {
                self.error(line, format!("the macro {other}!"));
                Ty::Unit
            }
        }
    }
}
