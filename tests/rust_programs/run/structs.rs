#[derive(Debug, Clone, PartialEq)]
struct Point {
    x: i64,
    y: i64,
}

impl Point {
    fn new(x: i64, y: i64) -> Self {
        Point { x, y }
    }
    fn shift(&mut self, dx: i64, dy: i64) {
        self.x += dx;
        self.y += dy;
    }
    fn manhattan(&self) -> i64 {
        self.x.abs() + self.y.abs()
    }
}

struct Path {
    points: Vec<Point>,
}

fn main() {
    let mut a = Point::new(1, -2);
    let b = a.clone();
    a.shift(3, 4);
    println!("{:?} {:?} {}", a, b, a == b);
    println!("{}", a.manhattan());
    let mut p = Path { points: vec![a.clone(), b] };
    p.points[0].shift(10, 10);
    p.points.push(Point::new(0, 0));
    for q in &p.points {
        println!("{} {}", q.x, q.y);
    }
    let mut c = a;
    c.x = 99;
    println!("{:?} len={}", c, p.points.len());
    let total: i64 = p.points.iter().map(|q| q.manhattan()).sum();
    println!("total {total}");
}
