fn main() {
    let (mut best, mut best_n) = (0i64, 0i64);
    for n in 1..1000000i64 {
        let (mut x, mut steps) = (n, 0i64);
        while x != 1 {
            x = if x % 2 == 0 { x / 2 } else { 3 * x + 1 };
            steps += 1;
        }
        if steps > best { best = steps; best_n = n; }
    }
    println!("{} {}", best_n, best);
}
