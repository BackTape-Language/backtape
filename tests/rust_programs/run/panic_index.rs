fn main() {
    let v = vec![1, 2, 3];
    println!("start");
    let i = v.iter().sum::<i32>() as usize;
    println!("{}", v[i]);
}
