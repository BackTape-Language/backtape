fn apply<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 {
    f(x)
}

fn compose(x: i32, fs: &[fn(i32) -> i32]) -> i32 {
    let mut v = x;
    for f in fs {
        v = f(v);
    }
    v
}

fn inc(x: i32) -> i32 {
    x + 1
}

fn dbl(x: i32) -> i32 {
    x * 2
}

fn main() {
    let k = 10;
    println!("{}", apply(|x| x + k, 5));
    println!("{}", apply(inc, 5));
    println!("{}", compose(3, &[inc, dbl, dbl]));
    let mut count = 0;
    let v = vec![1, 2, 3, 4, 5, 6];
    v.iter().for_each(|&x| {
        if x % 2 == 0 {
            count += x;
        }
    });
    println!("{count}");
    let sq = |x: i32| -> i32 { x * x };
    let out: Vec<i32> = v.iter().map(|&x| sq(x)).filter(|x| x % 3 != 0).collect();
    println!("{:?}", out);
}
