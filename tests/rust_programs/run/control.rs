fn find(g: &[[u8; 3]; 3], x: u8) -> Option<(usize, usize)> {
    for i in 0..3 {
        for j in 0..3 {
            if g[i][j] == x {
                return Some((i, j));
            }
        }
    }
    None
}

fn main() {
    let g = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
    println!("{:?} {:?}", find(&g, 5), find(&g, 0));
    let mut n = 0;
    'outer: for i in 0..10 {
        for j in 0..10 {
            if j > i {
                continue 'outer;
            }
            if i == 5 {
                break 'outer;
            }
            n += j;
        }
    }
    println!("{n}");
    let mut k = 0;
    let found = loop {
        k += 7;
        if k % 5 == 0 {
            break k;
        }
    };
    println!("{found}");
    let mut x = 27u64;
    let mut steps = 0;
    while x != 1 {
        x = if x % 2 == 0 { x / 2 } else { 3 * x + 1 };
        steps += 1;
    }
    println!("{steps}");
    let (a, b) = (1, "two");
    let [p, q] = [3, 4];
    println!("{a} {b} {p} {q}");
    let t = (5, -5);
    match t {
        (x, y) if x + y == 0 => println!("opposites {x}"),
        (x, _) if x % 2 == 1 => println!("odd {x}"),
        _ => println!("other"),
    }
    for v in [0, 1, 7, 42, 100] {
        let what = match v {
            0 => "zero",
            1..=9 => "small",
            42 => "answer",
            _ => "big",
        };
        println!("{v} {what}");
    }
}
