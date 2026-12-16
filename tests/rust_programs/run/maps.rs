use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn main() {
    let mut m: HashMap<String, u32> = HashMap::new();
    for w in "a b c b a b".split(' ') {
        *m.entry(w.to_string()).or_insert(0) += 1;
    }
    let mut keys: Vec<&String> = m.keys().collect();
    keys.sort();
    for k in keys {
        println!("{k} {}", m[k]);
    }
    println!("{:?} {:?} {}", m.get("a"), m.get("z"), m.contains_key("c"));
    println!("{:?}", m.insert("a".into(), 10));
    println!("{:?} {}", m.remove("a"), m.len());
    let mut b = BTreeMap::new();
    b.insert(3, "c");
    b.insert(1, "a");
    b.insert(2, "b");
    for (k, v) in &b {
        println!("{k}={v}");
    }
    println!("{:?}", b);
    let mut s = HashSet::new();
    println!("{} {}", s.insert(1), s.insert(1));
    s.insert(2);
    println!("{} {}", s.contains(&2), s.len());
    let t: BTreeSet<i32> = [5, 1, 5, 3].into_iter().collect();
    println!("{:?}", t);
    let mut groups: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for w in ["aa", "b", "cc", "d", "eee"] {
        groups.entry(w.len()).or_default().push(w);
    }
    println!("{:?}", groups);
}
