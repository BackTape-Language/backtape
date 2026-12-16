// A file read a line at a time, as text and as bytes, and whole.
use std::io::{BufRead, BufReader};

fn longest(path: &str) -> usize {
    let mut best = 0usize;
    for line in BufReader::new(std::fs::File::open(path).unwrap()).lines() {
        best = best.max(line.unwrap().len());
    }
    best
}

fn main() {
    let f = BufReader::new(std::fs::File::open("data.txt").unwrap());
    for (i, line) in f.lines().enumerate() {
        let line = line.unwrap();
        if i == 3 {
            break;
        }
        println!("{i} {} [{line}]", line.len());
    }
    let f = BufReader::new(std::fs::File::open("data.txt").expect("no data"));
    let mut bytes = 0;
    for line in f.split(b'\n') {
        let line = line.unwrap();
        bytes += line.len();
        if line.windows(2).any(|w| w == b"ta") {
            println!("ta");
        }
    }
    println!("{bytes} {}", longest("data.txt"));
    let mut seen = 0;
    for line in BufReader::new(std::fs::File::open("data.txt").unwrap()).split(b'\n') {
        if line.unwrap().is_empty() {
            break;
        }
        seen += 1;
    }
    println!("stopped after {seen}");
    let text = std::fs::read_to_string("data.txt").unwrap();
    println!("{} {}", text.len(), text.lines().count());
    println!("{}", std::fs::File::open("missing.txt").is_err());
    let gone = std::fs::File::open("missing.txt").unwrap();
    println!("not reached");
    let _ = gone;
}
