fn main() {
    let parts: Vec<String> = (0..300000).map(|i| format!("item {}", i)).collect();
    let text = parts.join(",");
    println!("{}", text.len());
    println!("{}", text.split(',').count());
}
