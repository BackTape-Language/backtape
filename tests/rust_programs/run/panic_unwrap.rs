fn main() {
    let v: Vec<i32> = vec![1];
    println!("{:?}", v.get(0));
    let x = v.get(5).expect("no sixth item");
    println!("{x}");
}
