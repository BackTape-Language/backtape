#[derive(Debug)]
enum Tree {
    Leaf,
    Node(Box<Tree>, i64, Box<Tree>),
}

fn insert(t: Tree, v: i64) -> Tree {
    match t {
        Tree::Leaf => Tree::Node(Box::new(Tree::Leaf), v, Box::new(Tree::Leaf)),
        Tree::Node(l, x, r) => {
            if v < x {
                Tree::Node(Box::new(insert(*l, v)), x, r)
            } else {
                Tree::Node(l, x, Box::new(insert(*r, v)))
            }
        }
    }
}

fn walk(t: &Tree, out: &mut Vec<i64>) {
    if let Tree::Node(l, x, r) = t {
        walk(l, out);
        out.push(*x);
        walk(r, out);
    }
}

fn height(t: &Tree) -> usize {
    match t {
        Tree::Leaf => 0,
        Tree::Node(l, _, r) => 1 + height(l).max(height(r)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Job {
    pri: u8,
    name: String,
}

#[derive(Debug)]
enum Expr {
    Num(i64),
    Add(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
}

fn eval(e: &Expr) -> i64 {
    use Expr::*;
    match e {
        Num(n) => *n,
        Add(a, b) => eval(a) + eval(b),
        Mul(a, b) => eval(a) * eval(b),
        Neg(a) => -eval(a),
    }
}

fn main() {
    let mut t = Tree::Leaf;
    for v in [5, 3, 8, 1, 4, 9, 2] {
        t = insert(t, v);
    }
    let mut out = vec![];
    walk(&t, &mut out);
    println!("{:?} {}", out, height(&t));
    println!("{:?}", insert(Tree::Leaf, 1));
    let mut jobs = vec![
        Job { pri: 2, name: "b".into() },
        Job { pri: 1, name: "z".into() },
        Job { pri: 2, name: "a".into() },
    ];
    jobs.sort();
    println!("{:?}", jobs);
    println!("{:?} {}", jobs.iter().max(), jobs[0] < jobs[1]);
    let mut pairs = vec![(2, "x"), (1, "y"), (2, "a")];
    pairs.sort();
    println!("{:?} {}", pairs, (1, 2) < (1, 3));
    let e = Expr::Add(Box::new(Expr::Num(2)), Box::new(Expr::Mul(Box::new(Expr::Neg(Box::new(Expr::Num(3)))), Box::new(Expr::Num(4)))));
    println!("{} {:?}", eval(&e), e);
    let caesar: String = "hello world"
        .chars()
        .map(|c| if c.is_ascii_lowercase() { ((c as u8 - b'a' + 3) % 26 + b'a') as char } else { c })
        .collect();
    println!("{caesar}");
    println!("{} {} {}", 'a' as u32 + 1, (b'A' + 2) as char, char::from_u32(9731).unwrap());
    println!("{} {}", "é€".len(), "é€".chars().count());
    for (i, c) in "aé€b".char_indices() {
        print!("{i}{c} ");
    }
    println!();
    let x = 5;
    let x = x * 2;
    {
        let x = "shadow";
        println!("{x}");
    }
    println!("{x}");
}
