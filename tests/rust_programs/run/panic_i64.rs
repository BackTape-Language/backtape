fn main() {
    let mut x: i64 = 1;
    for i in 0..80 {
        println!("{i} {x}");
        x *= 3;
    }
}
