trait Shape {
    const SIDES: u32;
    fn area(&self) -> f64;
    fn describe(&self) -> String {
        format!("{} sides, area {:.2}", Self::SIDES, self.area())
    }
}

struct Sq(f64);
struct Tri(f64, f64);

impl Shape for Sq {
    const SIDES: u32 = 4;
    fn area(&self) -> f64 {
        self.0 * self.0
    }
}

impl Shape for Tri {
    const SIDES: u32 = 3;
    fn area(&self) -> f64 {
        0.5 * self.0 * self.1
    }
}

fn total<S: Shape>(xs: &[S]) -> f64 {
    xs.iter().map(|s| s.area()).sum()
}

#[derive(Debug, Clone)]
struct Counter {
    n: u64,
    seen: Vec<char>,
}

impl Counter {
    fn feed(&mut self, c: char) -> &mut Self {
        self.n += 1;
        self.seen.push(c);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct V(i32, i32);

impl std::ops::Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1)
    }
}

impl std::ops::Mul<i32> for V {
    type Output = V;
    fn mul(self, k: i32) -> V {
        V(self.0 * k, self.1 * k)
    }
}

impl std::ops::AddAssign for V {
    fn add_assign(&mut self, o: V) {
        self.0 += o.0;
        self.1 += o.1;
    }
}

struct Fib {
    a: u64,
    b: u64,
}

impl Fib {
    fn step(&mut self) -> Option<u64> {
        let v = self.a;
        let next = self.a.checked_add(self.b)?;
        self.a = self.b;
        self.b = next;
        Some(v)
    }
}

fn main() {
    println!("{}", Sq(2.0).describe());
    println!("{}", Tri(3.0, 4.0).describe());
    println!("{:.1} {}", total(&[Sq(1.0), Sq(3.0)]), Sq::SIDES + Tri::SIDES);
    let mut c = Counter { n: 0, seen: Vec::new() };
    c.feed('a').feed('b');
    println!("{:?}", c);
    let mut p = V(1, 2) + V(3, 4) * 2;
    p += V(1, 1);
    println!("{:?} {}", p, p == V(8, 11));
    let mut f = Fib { a: 0, b: 1 };
    let mut last = 0;
    while let Some(v) = f.step() {
        last = v;
    }
    println!("{last}");
}
