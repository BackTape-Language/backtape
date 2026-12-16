fn main() {
    let xs = [0.0, -0.0, 1.0, 1.5, 0.1 + 0.2, 1.0 / 3.0, 100.0, 1e21, 1e-7, 123456789.125, f64::MAX, f64::MIN_POSITIVE, 5e-324, -2.5e300];
    for x in xs {
        println!("{x} {x:?}");
    }
    println!("{} {} {}", f64::INFINITY, -f64::INFINITY, f64::NAN);
    println!("{} {}", (2.0f64).sqrt(), (10.0f64).ln());
    println!("{} {} {}", 7.5f64.floor(), -7.5f64.round(), 7 as f64 / 2.0);
    println!("{} {} {}", 3.99f64 as i32, -3.99f64 as i32, 2.0f64.powi(10));
    println!("{} {}", 1.0f64.max(f64::NAN), 3.0f64.min(2.0));
}
