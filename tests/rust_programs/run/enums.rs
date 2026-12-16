#[derive(Debug, Clone, Copy, PartialEq)]
enum Color {
    Red,
    Green = 5,
    Blue,
}

#[derive(Debug)]
enum Shape {
    Circle(f64),
    Rect { w: f64, h: f64 },
    Empty,
}

impl Shape {
    fn area(&self) -> f64 {
        match self {
            Shape::Circle(r) => 3.14159 * r * r,
            Shape::Rect { w, h } => w * h,
            Shape::Empty => 0.0,
        }
    }
}

fn name(c: Color) -> &'static str {
    match c {
        Color::Red => "r",
        Color::Green | Color::Blue => "gb",
    }
}

fn main() {
    let cs = [Color::Red, Color::Green, Color::Blue];
    for c in cs {
        println!("{:?} {} {}", c, c as i32, name(c));
    }
    println!("{}", Color::Red == Color::Blue);
    let shapes = vec![Shape::Circle(1.0), Shape::Rect { w: 2.0, h: 3.5 }, Shape::Empty];
    for s in &shapes {
        println!("{:.3}", s.area());
    }
    if let Shape::Rect { w, .. } = shapes[1] {
        println!("w {:.1}", w);
    }
    let n = match &shapes[0] {
        Shape::Circle(r) if *r > 0.5 => 1,
        Shape::Circle(_) => 2,
        _ => 3,
    };
    println!("{n}");
}
