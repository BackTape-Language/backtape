use std::io::{BufRead, BufReader};
fn main() {
    let f = BufReader::new(std::fs::File::open("big.txt").unwrap());
    let (mut n, mut bytes, mut longest, mut hits) = (0u64, 0u64, 0usize, 0u64);
    for line in f.split(b'\n') {
        let line = line.unwrap();
        n += 1; bytes += line.len() as u64 + 1;
        if line.len() > longest { longest = line.len(); }
        if line.windows(3).any(|w| w == b"the") { hits += 1; }
    }
    println!("{} {} {} {}", n, bytes, longest, hits);
}
