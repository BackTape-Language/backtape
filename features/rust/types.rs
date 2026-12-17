//! Types and their unification. References and `Box` are erased: a `&mut Vec<T>` is a `Vec<T>`,
//! because BackTape shares lists, maps and records by reference already.

// The tree and the types keep more than the translator reads so far.
#![allow(dead_code)]

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntTy {
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
}

impl IntTy {
    pub fn from_name(n: &str) -> Option<IntTy> {
        Some(match n {
            "i8" => IntTy::I8,
            "i16" => IntTy::I16,
            "i32" => IntTy::I32,
            "i64" => IntTy::I64,
            "isize" => IntTy::Isize,
            "u8" => IntTy::U8,
            "u16" => IntTy::U16,
            "u32" => IntTy::U32,
            "u64" => IntTy::U64,
            "usize" => IntTy::Usize,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            IntTy::I8 => "i8",
            IntTy::I16 => "i16",
            IntTy::I32 => "i32",
            IntTy::I64 => "i64",
            IntTy::Isize => "isize",
            IntTy::U8 => "u8",
            IntTy::U16 => "u16",
            IntTy::U32 => "u32",
            IntTy::U64 => "u64",
            IntTy::Usize => "usize",
        }
    }
    pub fn signed(self) -> bool {
        matches!(self, IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::I64 | IntTy::Isize)
    }
    pub fn bits(self) -> u32 {
        match self {
            IntTy::I8 | IntTy::U8 => 8,
            IntTy::I16 | IntTy::U16 => 16,
            IntTy::I32 | IntTy::U32 => 32,
            _ => 64,
        }
    }
    pub fn min(self) -> i128 {
        if self.signed() { -(1i128 << (self.bits() - 1)) } else { 0 }
    }
    pub fn max(self) -> i128 {
        if self.signed() { (1i128 << (self.bits() - 1)) - 1 } else { (1i128 << self.bits()) - 1 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Var(u32),
    Int(IntTy),
    Float,
    Bool,
    Char,
    Str,
    /// A file opened for reading, or a `BufReader` over one. BackTape's files cannot be stored,
    /// so the value is the path, and the file is opened again where it is read.
    File,
    Unit,
    Never,
    /// `std::cmp::Ordering`: -1, 0 or 1.
    Ordering,
    Tuple(Vec<Ty>),
    Vec(Box<Ty>),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    /// Key, value, and whether iteration is in key order (`BTreeMap`).
    Map(Box<Ty>, Box<Ty>, bool),
    Set(Box<Ty>, bool),
    Adt(usize, Vec<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Range(Box<Ty>),
    /// A lazy sequence of items; it only exists inside one expression.
    Iter(Box<Ty>),
    /// A `HashMap` entry: key and value.
    Entry(Box<Ty>, Box<Ty>),
    /// A generic parameter, only in declarations; instantiation replaces it.
    Param(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Any,
    Int,
    Float,
}

enum Slot {
    Free(Kind),
    Link(Ty),
}

#[derive(Default)]
pub struct Infer {
    slots: Vec<Slot>,
    /// Every binding made, so a failed attempt can be undone.
    trail: Vec<(usize, Option<Kind>)>,
}

impl Infer {
    pub fn fresh(&mut self) -> Ty {
        self.slots.push(Slot::Free(Kind::Any));
        Ty::Var(self.slots.len() as u32 - 1)
    }

    pub fn fresh_int(&mut self) -> Ty {
        self.slots.push(Slot::Free(Kind::Int));
        Ty::Var(self.slots.len() as u32 - 1)
    }

    pub fn fresh_float(&mut self) -> Ty {
        self.slots.push(Slot::Free(Kind::Float));
        Ty::Var(self.slots.len() as u32 - 1)
    }

    pub fn snapshot(&self) -> usize {
        self.trail.len()
    }

    /// Undoes every binding made since `snapshot`.
    pub fn restore(&mut self, mark: usize) {
        while self.trail.len() > mark {
            let (i, kind) = self.trail.pop().unwrap();
            self.slots[i] = Slot::Free(kind.unwrap_or(Kind::Any));
        }
    }

    fn bind(&mut self, i: usize, to: Ty) {
        let kind = match &self.slots[i] {
            Slot::Free(k) => Some(*k),
            Slot::Link(_) => None,
        };
        self.trail.push((i, kind));
        self.slots[i] = Slot::Link(to);
    }

    pub fn kind(&self, v: u32) -> Option<Kind> {
        match &self.slots[v as usize] {
            Slot::Free(k) => Some(*k),
            Slot::Link(_) => None,
        }
    }

    /// Follows links at the top only.
    pub fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.slots[v as usize] {
                Slot::Link(next) => t = next.clone(),
                Slot::Free(_) => break,
            }
        }
        t
    }

    /// Everything known so far, all the way down.
    pub fn resolve(&self, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.resolve(t)).collect()),
            Ty::Vec(t) => Ty::Vec(Box::new(self.resolve(&t))),
            Ty::Option(t) => Ty::Option(Box::new(self.resolve(&t))),
            Ty::Result(a, b) => Ty::Result(Box::new(self.resolve(&a)), Box::new(self.resolve(&b))),
            Ty::Map(k, v, s) => Ty::Map(Box::new(self.resolve(&k)), Box::new(self.resolve(&v)), s),
            Ty::Set(t, s) => Ty::Set(Box::new(self.resolve(&t)), s),
            Ty::Adt(id, args) => Ty::Adt(id, args.iter().map(|t| self.resolve(t)).collect()),
            Ty::Fn(args, r) => Ty::Fn(args.iter().map(|t| self.resolve(t)).collect(), Box::new(self.resolve(&r))),
            Ty::Range(t) => Ty::Range(Box::new(self.resolve(&t))),
            Ty::Iter(t) => Ty::Iter(Box::new(self.resolve(&t))),
            Ty::Entry(k, v) => Ty::Entry(Box::new(self.resolve(&k)), Box::new(self.resolve(&v))),
            other => other,
        }
    }

    /// A resolved type with leftover variables given the defaults Rust uses: `i32` and `f64`.
    /// Variables with no hint at all become `()`.
    pub fn finish(&self, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::Var(v) => match self.kind(v) {
                Some(Kind::Int) => Ty::Int(IntTy::I32),
                Some(Kind::Float) => Ty::Float,
                _ => Ty::Unit,
            },
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.finish(t)).collect()),
            Ty::Vec(t) => Ty::Vec(Box::new(self.finish(&t))),
            Ty::Option(t) => Ty::Option(Box::new(self.finish(&t))),
            Ty::Result(a, b) => Ty::Result(Box::new(self.finish(&a)), Box::new(self.finish(&b))),
            Ty::Map(k, v, s) => Ty::Map(Box::new(self.finish(&k)), Box::new(self.finish(&v)), s),
            Ty::Set(t, s) => Ty::Set(Box::new(self.finish(&t)), s),
            Ty::Adt(id, args) => Ty::Adt(id, args.iter().map(|t| self.finish(t)).collect()),
            Ty::Fn(args, r) => Ty::Fn(args.iter().map(|t| self.finish(t)).collect(), Box::new(self.finish(&r))),
            Ty::Range(t) => Ty::Range(Box::new(self.finish(&t))),
            Ty::Iter(t) => Ty::Iter(Box::new(self.finish(&t))),
            Ty::Entry(k, v) => Ty::Entry(Box::new(self.finish(&k)), Box::new(self.finish(&v))),
            other => other,
        }
    }

    fn occurs(&self, v: u32, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(w) => v == w,
            Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(|t| self.occurs(v, t)),
            Ty::Vec(t) | Ty::Option(t) | Ty::Set(t, _) | Ty::Range(t) | Ty::Iter(t) => self.occurs(v, &t),
            Ty::Result(a, b) | Ty::Map(a, b, _) | Ty::Entry(a, b) => self.occurs(v, &a) || self.occurs(v, &b),
            Ty::Fn(args, r) => args.iter().any(|t| self.occurs(v, t)) || self.occurs(v, &r),
            _ => false,
        }
    }

    /// Makes the two types the same, or says they cannot be.
    pub fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.shallow(a), self.shallow(b));
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), Ty::Var(y)) => {
                let (kx, ky) = (self.kind(*x).unwrap(), self.kind(*y).unwrap());
                // The more specific kind survives.
                let (from, to) = match (kx, ky) {
                    (Kind::Any, _) => (*x, b.clone()),
                    (_, Kind::Any) => (*y, a.clone()),
                    (Kind::Int, Kind::Int) | (Kind::Float, Kind::Float) => (*x, b.clone()),
                    _ => return false,
                };
                self.bind(from as usize, to);
                true
            }
            (Ty::Var(x), other) | (other, Ty::Var(x)) => {
                let kind = self.kind(*x).unwrap();
                let ok = match kind {
                    Kind::Any => true,
                    Kind::Int => matches!(other, Ty::Int(_)),
                    Kind::Float => matches!(other, Ty::Float),
                };
                if !ok || self.occurs(*x, other) {
                    return false;
                }
                self.bind(*x as usize, other.clone());
                true
            }
            (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Int(x), Ty::Int(y)) => x == y,
            (Ty::Ordering, Ty::Ordering) | (Ty::Float, Ty::Float) | (Ty::Bool, Ty::Bool) | (Ty::Char, Ty::Char) | (Ty::Str, Ty::Str) | (Ty::File, Ty::File) | (Ty::Unit, Ty::Unit) => true,
            (Ty::Tuple(x), Ty::Tuple(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| self.unify(p, q)),
            (Ty::Vec(x), Ty::Vec(y)) | (Ty::Option(x), Ty::Option(y)) | (Ty::Range(x), Ty::Range(y)) | (Ty::Iter(x), Ty::Iter(y)) => self.unify(x, y),
            (Ty::Set(x, s), Ty::Set(y, t)) => s == t && self.unify(x, y),
            (Ty::Result(a1, b1), Ty::Result(a2, b2)) | (Ty::Entry(a1, b1), Ty::Entry(a2, b2)) => self.unify(a1, a2) && self.unify(b1, b2),
            (Ty::Map(k1, v1, s), Ty::Map(k2, v2, t)) => s == t && self.unify(k1, k2) && self.unify(v1, v2),
            (Ty::Adt(i, x), Ty::Adt(j, y)) => i == j && x.len() == y.len() && x.iter().zip(y).all(|(p, q)| self.unify(p, q)),
            (Ty::Fn(x, r), Ty::Fn(y, s)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| self.unify(p, q)) && self.unify(r, s),
            (Ty::Param(x), Ty::Param(y)) => x == y,
            _ => false,
        }
    }
}

/// Replaces generic parameters by the types they stand for.
pub fn subst(t: &Ty, map: &HashMap<String, Ty>) -> Ty {
    let go = |t: &Ty| subst(t, map);
    match t {
        Ty::Param(n) => map.get(n).cloned().unwrap_or_else(|| t.clone()),
        Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(go).collect()),
        Ty::Vec(t) => Ty::Vec(Box::new(go(t))),
        Ty::Option(t) => Ty::Option(Box::new(go(t))),
        Ty::Result(a, b) => Ty::Result(Box::new(go(a)), Box::new(go(b))),
        Ty::Map(k, v, s) => Ty::Map(Box::new(go(k)), Box::new(go(v)), *s),
        Ty::Set(t, s) => Ty::Set(Box::new(go(t)), *s),
        Ty::Adt(id, args) => Ty::Adt(*id, args.iter().map(go).collect()),
        Ty::Fn(args, r) => Ty::Fn(args.iter().map(go).collect(), Box::new(go(r))),
        Ty::Range(t) => Ty::Range(Box::new(go(t))),
        Ty::Iter(t) => Ty::Iter(Box::new(go(t))),
        Ty::Entry(k, v) => Ty::Entry(Box::new(go(k)), Box::new(go(v))),
        other => other.clone(),
    }
}

impl Ty {
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Int(_))
    }
    /// Values BackTape copies when assigned: numbers, booleans and text. Records, lists and maps are
    /// shared, so a Rust copy of one needs an explicit `copy`.
    pub fn is_scalar(&self) -> bool {
        matches!(self, Ty::Int(_) | Ty::Float | Ty::Bool | Ty::Char | Ty::Str | Ty::Unit | Ty::Never | Ty::Ordering | Ty::Option(_))
    }
}
