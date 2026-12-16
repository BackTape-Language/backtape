use std::collections::HashMap;
fn main() {
    let words = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"];
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut seed: i64 = 12345;
    for _ in 0..400000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        let w = format!("{}{}", words[(seed % 8) as usize], seed % 50);
        *counts.entry(w).or_insert(0) += 1;
    }
    let (mut top, mut top_w, mut total) = (0i64, String::new(), 0i64);
    for (w, &c) in &counts {
        total += c;
        if c > top || (c == top && *w < top_w) { top = c; top_w = w.clone(); }
    }
    println!("{} {} {} {}", counts.len(), total, top_w, top);
}
