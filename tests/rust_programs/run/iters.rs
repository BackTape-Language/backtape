fn main() {
    let v = vec![3, 1, 4, 1, 5, 9, 2, 6];
    println!("{} {}", v.iter().sum::<i32>(), v.iter().product::<i32>());
    println!("{:?} {:?}", v.iter().min(), v.iter().max());
    println!("{:?} {:?}", v.iter().position(|&x| x == 4), v.iter().find(|&&x| x > 4));
    println!("{} {}", v.iter().any(|&x| x > 8), v.iter().all(|&x| x > 0));
    println!("{}", v.iter().filter(|&&x| x % 2 == 1).count());
    println!("{}", v.iter().fold(0, |a, &x| a * 2 + x));
    println!("{:?}", v.iter().skip(2).step_by(2).collect::<Vec<_>>());
    println!("{:?}", v.iter().take_while(|&&x| x < 5).collect::<Vec<_>>());
    println!("{:?}", v.iter().skip_while(|&&x| x < 5).copied().collect::<Vec<i32>>());
    println!("{:?}", (0..5).rev().map(|i| i * i).collect::<Vec<u32>>());
    println!("{:?}", v.iter().zip(1..).map(|(a, b)| a * b).collect::<Vec<i32>>());
    println!("{:?}", v.iter().chain(v.iter().rev()).count());
    println!("{:?}", v.iter().enumerate().max_by_key(|(_, x)| **x));
    println!("{:?}", v.iter().enumerate().min_by_key(|(_, x)| **x));
    println!("{:?}", (1..4).flat_map(|i| (0..i).map(move |j| (i, j))).collect::<Vec<_>>());
    println!("{:?}", v.windows(3).map(|w| w.iter().sum::<i32>()).collect::<Vec<_>>());
    println!("{:?}", v.chunks(3).map(|c| c.to_vec()).collect::<Vec<_>>());
    println!("{:?}", v.iter().filter_map(|&x| if x > 3 { Some(x * 100) } else { None }).collect::<Vec<_>>());
    let mut s = v.clone();
    s.sort();
    s.dedup();
    println!("{:?} {:?}", s, v);
    s.sort_by(|a, b| b.cmp(a));
    println!("{:?}", s);
    s.sort_by_key(|x| x % 4);
    println!("{:?}", s);
    s.reverse();
    s.retain(|&x| x != 4);
    println!("{:?} {:?} {:?}", s, s.first(), s.last());
    println!("{:?} {:?}", s.binary_search(&100), v.contains(&9));
    let mut grid = vec![vec![0u8; 4]; 3];
    for (r, row) in grid.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = (r * c) as u8;
        }
    }
    println!("{:?}", grid);
    let mut w = v.clone();
    for x in w.iter_mut() {
        *x *= 10;
    }
    w.insert(1, 7);
    w.remove(0);
    w.swap(0, 2);
    let last = w.pop();
    println!("{:?} {:?}", w, last);
}
