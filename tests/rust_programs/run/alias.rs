#[derive(Clone, Copy, Debug)]
struct P {
    x: i32,
}

#[derive(Clone, Debug)]
struct Acc {
    hist: Vec<i32>,
    total: i32,
}

#[derive(Debug, Clone)]
struct World {
    ps: Vec<P>,
    accs: Vec<Acc>,
}

fn add(v: &mut Vec<i32>, x: i32) {
    v.push(x);
}

fn touch(a: &mut Acc) {
    a.total += 1;
    a.hist.push(a.total);
}

fn take(mut v: Vec<i32>) -> Vec<i32> {
    v.push(100);
    v
}

fn peek(a: &Acc) -> Acc {
    a.clone()
}

fn main() {
    let mut w = World { ps: vec![P { x: 1 }], accs: vec![Acc { hist: vec![], total: 0 }] };
    let p = w.ps[0];
    w.ps[0].x = 50;
    println!("{:?} {:?}", p, w.ps);
    let mut q = w.ps[0];
    q.x += 1;
    println!("{:?} {:?}", q, w.ps);
    touch(&mut w.accs[0]);
    add(&mut w.accs[0].hist, 9);
    println!("{:?}", w.accs);
    let snap = w.accs[0].clone();
    let copy = peek(&w.accs[0]);
    touch(&mut w.accs[0]);
    println!("{:?} {:?} {:?}", snap, copy, w.accs[0]);
    for a in &mut w.accs {
        a.total *= 10;
    }
    for p in w.ps.iter_mut() {
        p.x += 1;
    }
    println!("{:?}", w);
    let v = vec![1];
    let v2 = take(v.clone());
    println!("{:?} {:?}", v, v2);
    let a = [[0; 2]; 3];
    let mut b = a;
    b[1][1] = 7;
    println!("{:?} {:?}", a, b);
    let mut row = vec![0];
    let mut rows = Vec::new();
    for i in 0..3 {
        row[0] = i;
        rows.push(row.clone());
    }
    println!("{:?}", rows);
    let mut cur = vec![1, 1];
    let mut all = vec![];
    for _ in 0..3 {
        let next = vec![cur[1], cur[0] + cur[1]];
        all.push(cur);
        cur = next;
    }
    println!("{:?} {:?}", all, cur);
    let first = all[0].clone();
    all[0].push(5);
    println!("{:?} {:?}", first, all);
    let mut o = Some(P { x: 3 });
    let copy_o = o;
    if let Some(p) = &mut o {
        p.x = 99;
    }
    println!("{:?} {:?}", o, copy_o);
    let mut tup = (vec![1], P { x: 2 });
    let (mut list, mut pt) = tup.clone();
    list.push(2);
    pt.x = 8;
    tup.0.push(3);
    println!("{:?} {:?} {:?}", tup, list, pt);
    let mut st = P { x: 5 };
    let held = vec![st, st];
    st.x = 6;
    println!("{:?} {:?}", held, st);
    let mut g = vec![vec![1], vec![2]];
    holder(&mut g);
    println!("{:?}", g);
}

fn push_to(row: &mut Vec<i32>) {
    row.push(7);
}

fn holder(grid: &mut Vec<Vec<i32>>) {
    let row = &mut grid[0];
    push_to(row);
    for r in grid.iter_mut() {
        push_to(r);
    }
    for r in grid {
        push_to(r);
    }
}
