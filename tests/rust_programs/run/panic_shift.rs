// A shift by the width of the type or more panics, whatever it would leave behind.
fn same<T>(x: T) -> T {
    x
}

fn main() {
    let a: u32 = same(5);
    let n: u32 = same(31);
    let wide: u64 = same(1);
    println!("{} {} {}", a << 3, a << n, a >> n);
    println!("{} {}", wide << same(63u32) >> 60, -8i32 >> same(1));
    let mut c: i32 = same(1);
    c <<= n;
    println!("{c}");
    let width: u32 = same(32);
    println!("start");
    c >>= width;
    println!("{c}");
}
