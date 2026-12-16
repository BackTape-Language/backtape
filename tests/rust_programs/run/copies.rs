#[derive(Clone, Copy, Debug)]
struct P {
    x: i32,
}

#[derive(Clone, Debug)]
struct Bag {
    items: Vec<i32>,
    tag: P,
}

fn bump(mut p: P) -> P {
    p.x += 1;
    p
}

fn main() {
    let mut a = [P { x: 1 }, P { x: 2 }];
    let mut first = a[0];
    first.x = 100;
    a[1] = first;
    first.x = 200;
    println!("{:?} {:?}", a, first);
    let b = bump(a[0]);
    println!("{:?} {:?}", a[0], b);
    let mut bag = Bag { items: vec![1], tag: P { x: 7 } };
    let other = bag.clone();
    bag.items.push(2);
    bag.tag.x = 8;
    println!("{:?} {:?}", bag, other);
    let mut grid = vec![vec![0; 2]; 2];
    let row = grid[0].clone();
    grid[0][0] = 5;
    println!("{:?} {:?}", grid, row);
    let mut arr = [1, 2, 3];
    let snapshot = arr;
    arr[0] = 9;
    println!("{:?} {:?}", arr, snapshot);
    let mut u = P { x: 0 };
    let mut hist = Vec::new();
    for i in 0..3 {
        u.x = i;
        hist.push(u);
    }
    println!("{:?}", hist);
}
