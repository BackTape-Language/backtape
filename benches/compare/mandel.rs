fn main() {
    let mut total: i64 = 0;
    for py in 0..800 {
        for px in 0..800 {
            let cx = px as f64 / 400.0 - 1.5;
            let cy = py as f64 / 400.0 - 1.0;
            let (mut x, mut y, mut i) = (0.0f64, 0.0f64, 0i64);
            while i < 200 && x * x + y * y <= 4.0 {
                let t = x * x - y * y + cx;
                y = 2.0 * x * y + cy;
                x = t;
                i += 1;
            }
            total += i;
        }
    }
    println!("{}", total);
}
