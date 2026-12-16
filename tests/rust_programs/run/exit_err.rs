fn step(x: i32) -> Result<(), String> {
    if x > 2 {
        return Err(format!("too big: {x}"));
    }
    println!("step {x}");
    Ok(())
}

fn main() -> Result<(), String> {
    for i in 0..10 {
        step(i)?;
    }
    Ok(())
}
