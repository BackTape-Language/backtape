fn main() {
    let s = "Hello, World";
    println!("{} {}", s.len(), s.to_uppercase());
    println!("{}", s.to_lowercase().replace("o", "0"));
    println!("{:?}", s.split(", ").collect::<Vec<_>>());
    println!("{:?} {:?}", s.find("World"), s.find('z'));
    println!("{} {}", s.starts_with("Hell"), s.ends_with('d'));
    println!("{:?}", s.split_once(", "));
    let rev: String = s.chars().rev().collect();
    println!("{rev}");
    let caps: String = s.chars().filter(|c| c.is_uppercase()).collect();
    println!("{caps}");
    for (i, c) in s.chars().enumerate().filter(|(_, c)| c.is_alphabetic()).take(3) {
        print!("{i}:{c} ");
    }
    println!();
    let mut t = String::new();
    t.push('a');
    t.push_str("bc");
    t += "def";
    println!("{t} {}", &t[1..3]);
    println!("{:?}", t.chars().nth(2));
    println!("{}", "ab".repeat(3));
    println!("{:?}", "  pad  ".trim());
    println!("[{:>8}] [{:<8}] [{:^8}] [{:*^9}]", "hi", "hi", "hi", "mid");
    println!("[{:>6}] [{:<6}] [{:06}] [{:+}] [{:+06}]", 42, 42, -42, 7, 7);
    println!("{:x} {:X} {:o} {:b} {:#x} {:#010b}", 255u32, 255u32, 8u32, 5u32, 255u8, 5u8);
    println!("{:x} {:b}", -1i8, -2i16);
    println!("{:8.3}| {:<8.2}| {:08.2}|", 3.14159, -2.5, -1.5);
    println!("{:?} {:?}", 'x', "q\"uo\\te\n");
    let w = 7;
    println!("{:>w$}|{:>1$}|{:>width$}", 1, 5, 2, width = w);
    println!("{{}} {0} {1} {0}", "a", "b");
    let words: Vec<&str> = "the quick  brown fox".split_whitespace().collect();
    println!("{}", words.join("-"));
}
