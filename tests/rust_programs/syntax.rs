// Every form the parser reads. It is not meant to run.
#![allow(dead_code)]
use std::collections::{HashMap, HashSet as Set};
use std::fmt::{self, Display};

pub const LIMIT: usize = 1_000;
static NAME: &str = "tape";
type Pair<T> = (T, T);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point { pub x: f64, pub y: f64 }
struct Wrapper(i32, String);
struct Unit;

#[derive(Debug)]
enum Shape<T> { Circle(T), Rect { w: T, h: T }, Empty = 3 }

trait Area {
    const SIDES: u32;
    type Out;
    fn area(&self) -> f64;
    fn double(&self) -> f64 { self.area() * 2.0 }
}

impl Area for Point {
    const SIDES: u32 = 0;
    type Out = f64;
    fn area(&self) -> f64 { 0.0 }
}

impl<T: Copy + Into<f64>> Shape<T> where T: PartialOrd {
    fn new(v: T) -> Self { Shape::Circle(v) }
    fn size(&self) -> usize { match self { Shape::Circle(_) => 1, Shape::Rect { .. } => 2, Shape::Empty => 0 } }
}

mod inner {
    pub fn helper<'a>(s: &'a str) -> &'a str { s }
    pub(crate) mod deeper { pub fn f() {} }
}

macro_rules! square {
    ($x:expr) => { $x * $x };
}

macro_rules! maxm {
    ($x:expr) => ($x);
    ($x:expr, $($rest:expr),+) => {{ let a = $x; let b = maxm!($($rest),+); if a > b { a } else { b } }};
}

fn generic<T, U>(a: T, f: impl Fn(T) -> U) -> U where T: Clone { f(a.clone()) }

fn expressions(n: i32, v: &mut Vec<i32>, s: &str) -> Option<i32> {
    let mut total = 0i64;
    let (a, b): (i32, i32) = (1, 2);
    let [first, .., last] = [1, 2, 3, 4];
    let Point { x, y: _ } = Point { x: 1.0, y: 2.0 };
    let t = (1, (2, 3));
    let inner = t.1.0 + t.1 .1;
    let arr = [0u8; 16];
    let sq = square!(n + 1);
    let m = maxm!(1, 2, 3);
    if let Some(k) = v.first() && *k > 0 { total += 1; }
    let r = if n > 0 { 1 } else if n < 0 { -1 } else { 0 };
    while let Some(top) = v.pop() { total += top as i64; }
    'outer: for i in 0..n {
        for j in (0..=i).rev() {
            if j == 2 { continue 'outer; }
            if i > 5 { break 'outer; }
        }
    }
    let found = loop { break 7; };
    let c = |x: i32, y| -> i32 { x + y };
    let d = move || n;
    let e = match n { 0 => "zero", 1 | 2 => "few", 3..=9 => "some", x if x < 0 => "neg", _ => "many" };
    let w = match s.len() { 0 => None, k @ 1..=3 => Some(k as i32), _ => Some(0) };
    let ch = 'x';
    let bytes = b'a';
    let raw = r#"a"b"#;
    let f = 1.5e3f64 + 2.0;
    let u = &mut *v;
    let neg = -n.abs();
    let sh = (n << 2) >> 1 & 0xff | 0b101 ^ 0o7;
    let range = ..5;
    let cast = n as u64 as f64;
    let q: Vec<i32> = v.iter().map(|x| x * 2).filter(|x| x % 3 == 0).collect::<Vec<_>>();
    println!("{} {n} {:>8.3} {0:?} {name}", a, f, name = "x");
    assert!(a < b, "ordering {}", a);
    assert_eq!(a + 1, b);
    let ok: Result<i32, String> = Ok(1);
    let y2 = ok.clone()?;
    return Some(y2);
}

fn main() {
    let v = vec![1, 2, 3];
    let z = vec![0; 4];
    let ms = matches!(v.len(), 1..=3);
    let _ = (generic(1, |x| x), ms, z);
}
