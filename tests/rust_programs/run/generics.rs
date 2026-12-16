use std::fmt;

trait Speak {
    fn name(&self) -> String;
    fn speak(&self) -> String {
        format!("{} says hi", self.name())
    }
}

struct Dog;
struct Cat {
    lives: u8,
}

impl Speak for Dog {
    fn name(&self) -> String {
        String::from("Dog")
    }
}

impl Speak for Cat {
    fn name(&self) -> String {
        "Cat".to_string()
    }
    fn speak(&self) -> String {
        format!("meow x{}", self.lives)
    }
}

struct Stack<T> {
    items: Vec<T>,
}

impl<T: Clone> Stack<T> {
    fn new() -> Self {
        Stack { items: Vec::new() }
    }
    fn push(&mut self, x: T) {
        self.items.push(x);
    }
    fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }
    fn peek(&self) -> Option<&T> {
        self.items.last()
    }
}

fn announce<S: Speak>(s: &S) {
    println!("{}", s.speak());
}

fn largest<T: PartialOrd + Copy>(xs: &[T]) -> T {
    let mut best = xs[0];
    for &x in xs {
        if x > best {
            best = x;
        }
    }
    best
}

struct Money(i64);

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${}.{:02}", self.0 / 100, self.0 % 100)
    }
}

fn main() {
    announce(&Dog);
    announce(&Cat { lives: 9 });
    let mut s: Stack<i32> = Stack::new();
    s.push(1);
    s.push(2);
    println!("{:?}", s.peek());
    while let Some(x) = s.pop() {
        println!("{x}");
    }
    let mut t = Stack::new();
    t.push(String::from("a"));
    t.push(String::from("b"));
    println!("{:?} {:?}", t.pop(), t.peek());
    println!("{} {:.1} {}", largest(&[3, 9, 2]), largest(&[1.5, 0.5]), largest(&['a', 'z', 'q']));
    println!("{}", Money(12345));
    println!("[{:>10}]", format!("{}", Money(5)));
}
