// `impl Trait` parameters and byte strings, which real crates use a lot.
const DIGITS: &[u8; 16] = b"0123456789abcdef";

fn length(a: impl AsRef<str>, b: &impl AsRef<str>) -> usize {
    a.as_ref().len() + b.as_ref().len()
}

fn longest(values: &[impl AsRef<str>]) -> usize {
    values.iter().map(|v| v.as_ref().len()).max().unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

fn main() {
    let owned = String::from("abc");
    println!("{} {}", length("hello", &owned), length(owned.clone(), &"x"));
    println!("{}", longest(&["a", "abcd", "ab"]));
    println!("{} {}", hex(b"Az9\n"), hex(&[255, 0]));
    let array = *b"QS";
    println!("{} {}", array.len(), array[1]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn never_translated() {
        assert_eq!(super::hex(b"a"), "61");
    }
}
