fn main() {
    assert!(1 + 1 == 2);
    assert_eq!(2 * 2, 4, "math {}", 1);
    println!("ok");
    assert_eq!("a", "b", "letters differ");
    println!("unreached");
}
