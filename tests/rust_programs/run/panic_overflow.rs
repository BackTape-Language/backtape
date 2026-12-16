fn main() {
    let mut x: i32 = 2;
    for i in 0..40 {
        println!("{i} {x}");
        x *= 2;
    }
}
