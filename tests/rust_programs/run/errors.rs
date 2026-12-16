use std::num::ParseIntError;

#[derive(Debug)]
enum Bad {
    Parse(String),
    Negative(i64),
}

fn parse(s: &str) -> Result<i64, Bad> {
    let n: i64 = match s.parse() {
        Ok(n) => n,
        Err(e) => return Err(Bad::Parse(format!("{s}: {e}"))),
    };
    if n < 0 {
        return Err(Bad::Negative(n));
    }
    Ok(n)
}

fn total(xs: &[&str]) -> Result<i64, Bad> {
    let mut t = 0;
    for x in xs {
        t += parse(x)?;
    }
    Ok(t)
}

fn first_even(xs: &[i32]) -> Option<i32> {
    let x = xs.iter().find(|x| *x % 2 == 0)?;
    Some(x * 10)
}

fn num(s: &str) -> Result<i32, ParseIntError> {
    let x: i32 = s.trim().parse()?;
    Ok(x)
}

fn main() {
    println!("{:?}", total(&["1", "2", "39"]));
    println!("{:?}", total(&["1", "x"]));
    println!("{:?}", total(&["1", "-3"]));
    println!("{:?}", total(&[""]));
    println!("{:?} {:?}", first_even(&[1, 3, 4]), first_even(&[1, 3]));
    println!("{:?}", num(" 42 "));
    println!("{}", num("4 2").is_err());
    println!("{:?}", "99999999999999999999".parse::<i64>());
    println!("{:?}", "-129".parse::<i8>());
    println!("{:?}", "300".parse::<u8>());
    println!("{:?}", "+7".parse::<u32>());
    println!("{:?}", "-7".parse::<u32>());
    println!("{}", num("abc").unwrap_or(-1));
    let r: Result<Vec<i32>, ParseIntError> = "1,2,3".split(',').map(|p| p.parse::<i32>()).collect();
    println!("{:?}", r);
}
