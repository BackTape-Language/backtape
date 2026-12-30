//! Hyper-O, part 1: an `if` whose way a processor cannot guess, done without a jump. It works out both arms and
//! picks one of the results.
//!
//! A right guess costs nothing and a pick always waits for the condition, so a pick everywhere makes programs
//! slower: a binary search for similar keys took up to 2.7 times as long. Only two shapes are changed:
//!
//! - counters, which an arm leaves alone or changes by a constant, if the condition does not depend on them;
//! - `x % 2` tests that change `x` itself, where half the guesses are wrong.
//!
//! The arms may hold overflow checks. A counter gets one check of its own, after the pick. For the other numbers a
//! test in front asks whether they are so small that every check in the arms passes. If one of these fails, nothing
//! has changed yet: the `if` runs as it was, with its jumps, and stops where it did.

use crate::ir::*;
use crate::opt3::{dominators, natural_loops};
use std::collections::HashMap;

/// The numbers that a fast copy takes are from -2^56 to 2^56 - 1.
const BITS: u32 = 56;
/// What a checked number may be: up to 100 of these numbers and 2^60, which is less than 2^63.
const MOST_TIMES: i128 = 100;
const MOST_MORE: i128 = 1 << 60;
/// How many instructions both arms may need, how many results they may have, and how many numbers may be tested.
const INSTS: usize = 8;
const RESULTS: usize = 3;
const TESTED: usize = 3;

/// `one_more`: whether the processor can pick between a number and another one plus 1. Gives the last block of
/// each `if` in its new form.
pub fn run(f: &mut Func, one_more: bool) -> Vec<usize> {
    let (order, idom, preds) = dominators(f);
    // The smallest loops come first.
    let loops = natural_loops(f, &order, &idom, &preds);
    if loops.is_empty() {
        return Vec::new();
    }
    let live = crate::native::live_in(f);
    let mut uses = vec![0u32; f.nvregs as usize];
    for block in &mut f.blocks {
        let mut count = |op: &mut Op| {
            if let Op::V(v) = op {
                uses[*v as usize] += 1;
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut count));
        block.term.each_use(&mut count);
    }
    let mut changed = Vec::new();
    for b in 0..preds.len() {
        let Some((_, body)) = loops.iter().find(|l| l.1[b]) else { continue };
        if let Some(plan) = plan(f, b, body, &preds, &live, one_more) {
            changed.push(change(f, b, plan, &uses));
        }
    }
    changed
}

/// One way through an `if`, without its checks. Every register it writes is a new one.
struct Arm {
    insts: Vec<Inst>,
    /// What the registers of the function hold at the end, where that is something else than before.
    out: HashMap<V, Op>,
    /// What has to be true for this way to get to its end.
    checks: Vec<Op>,
    end: usize,
}

struct Plan {
    /// How many instructions at the end of the block make only the condition.
    tail: usize,
    insts: Vec<Inst>,
    results: Vec<(V, Op)>,
    /// A counter, by how much it changes, and whether that has to be checked.
    counters: Vec<(V, V, bool)>,
    tested: Vec<V>,
    end: usize,
}

fn arm(f: &mut Func, from: usize, start: usize, preds: &[Vec<usize>]) -> Option<Arm> {
    let mut arm = Arm { insts: Vec::new(), out: HashMap::new(), checks: Vec::new(), end: start };
    let mut seen = 0;
    while preds[arm.end].len() == 1 && arm.end != from {
        let block = f.blocks[arm.end].clone();
        seen += block.insts.len();
        if seen > 4 * INSTS {
            return None;
        }
        let now = |out: &HashMap<V, Op>, op: &mut Op| {
            if let Op::V(v) = op
                && let Some(new) = out.get(v)
            {
                *op = *new;
            }
        };
        for mut i in block.insts {
            i.each_use(&mut |op| now(&arm.out, op));
            let d = i.def()?;
            match i {
                Inst::Mov(_, op) => {
                    arm.out.insert(d, op);
                }
                Inst::Bin(..) if i.is_pure() => {
                    i.set_def(f.nvregs);
                    arm.out.insert(d, Op::V(f.nvregs));
                    f.nvregs += 1;
                    arm.insts.push(i);
                }
                _ => return None,
            }
        }
        match block.term {
            Term::Jmp(t) => arm.end = t,
            Term::Br(mut c, yes, no) if matches!(f.blocks[no].term, Term::Trap) => {
                now(&arm.out, &mut c);
                arm.checks.push(c);
                arm.end = yes;
            }
            _ => return None,
        }
    }
    Some(arm)
}

/// `times * root + more`, exactly, for every root that passes the test in front.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Line {
    root: Option<V>,
    times: i128,
    more: i128,
}

fn made(insts: &[Inst], op: Op) -> Option<&Inst> {
    insts.iter().find(|i| i.def().map(Op::V) == Some(op))
}

/// The line of every register an arm writes, each worked out once, from those before it.
type Lines = HashMap<V, Option<Line>>;

fn lines(insts: &[Inst]) -> Lines {
    let mut all = Lines::new();
    for i in insts {
        if let Inst::Bin(k, d, a, b) = i {
            let made = sum(&all, *k, *a, *b);
            all.insert(*d, made);
        }
    }
    all
}

fn sum(all: &Lines, k: BinK, a: Op, b: Op) -> Option<Line> {
    let x = line(all, a)?;
    let scaled = |by: i128| fits(Line { times: x.times * by, more: x.more * by, ..x });
    match (k, b) {
        (BinK::Add | BinK::Sub, _) => {
            let sign = if k == BinK::Add { 1 } else { -1 };
            let y = line(all, b)?;
            if x.root.is_some() && y.root.is_some() && x.root != y.root {
                return None;
            }
            fits(Line { root: x.root.or(y.root), times: x.times + sign * y.times, more: x.more + sign * y.more })
        }
        (BinK::Mul, Op::C(c)) => scaled(c as i128),
        (BinK::Shl, Op::C(by @ 0..7)) => scaled(1 << by),
        _ => None,
    }
}

fn line(all: &Lines, op: Op) -> Option<Line> {
    match op {
        Op::C(c) => fits(Line { root: None, times: 0, more: c as i128 }),
        Op::V(v) => all.get(&v).copied().unwrap_or(Some(Line { root: Some(v), times: 1, more: 0 })),
    }
}

fn fits(l: Line) -> Option<Line> {
    (l.times.abs() <= MOST_TIMES && l.more.abs() <= MOST_MORE).then_some(l)
}

/// If a check passes for every number that passes the test in front: which number that is, and `c` if the check asks
/// no more than whether this number plus `c` fits.
fn passes(insts: &[Inst], all: &Lines, check: Op) -> Option<(Option<V>, Option<i128>)> {
    match *made(insts, check)? {
        Inst::Bin(k @ (BinK::Le | BinK::Lt), _, a, b) => {
            let (a, b) = (line(all, a)?, line(all, b)?);
            let less = if k == BinK::Le { a.more <= b.more } else { a.more < b.more };
            let by = match (a.more, b.more) {
                _ if a.times != 1 || k == BinK::Lt => None,
                (0, by) | (by, 0) => Some(by),
                _ => None,
            };
            ((a.root, a.times) == (b.root, b.times) && less).then_some((a.root, by))
        }
        // The high half of a product against the sign of the low half.
        Inst::Bin(BinK::Eq, _, high, sign) => {
            let (Inst::Bin(BinK::MulH, _, x, Op::C(c)), Inst::Bin(BinK::Sar, _, low, Op::C(63))) = (made(insts, high)?, made(insts, sign)?) else { return None };
            let (x, low) = (line(all, *x)?, line(all, *low)?);
            let by = *c as i128;
            (x.times.checked_mul(by) == Some(low.times) && x.more.checked_mul(by) == Some(low.more) && x.root == low.root).then_some((low.root, None))
        }
        _ => None,
    }
}

/// How the `if` at the end of block `b` is done without a jump, if it is one that gains from it.
fn plan(f: &mut Func, b: usize, body: &[bool], preds: &[Vec<usize>], live: &[Vec<u64>], one_more: bool) -> Option<Plan> {
    let Term::Br(c, yes, no) = f.blocks[b].term else { return None };
    let (cond, tail, turned) = condition(&f.blocks[b].insts, c);
    let (yes, no) = if turned { (no, yes) } else { (yes, no) };
    let arms = [arm(f, b, yes, preds)?, arm(f, b, no, preds)?];
    let end = arms[0].end;
    if end != arms[1].end {
        return None;
    }
    let is_live = |v: V| live[end].get(v as usize / 64).is_some_and(|w| w >> (v % 64) & 1 != 0);
    let mut changed: Vec<V> = arms.iter().flat_map(|a| a.out.keys().copied()).filter(|v| is_live(*v)).collect();
    changed.sort_unstable();
    changed.dedup();
    let changed: Vec<(V, [Op; 2])> = changed
        .into_iter()
        .map(|v| (v, [0, 1].map(|n: usize| arms[n].out.get(&v).copied().unwrap_or(Op::V(v)))))
        .filter(|(v, o)| *o != [Op::V(*v); 2])
        .collect();
    if changed.is_empty() || changed.len() > RESULTS {
        return None;
    }
    let mut checks = Vec::new();
    for (n, a) in arms.iter().enumerate() {
        let all = lines(&a.insts);
        for c in &a.checks {
            let (root, by) = passes(&a.insts, &all, *c)?;
            checks.push((n, root, by));
        }
    }

    let behind = depends_on(f, body, cond);
    let mut insts = Vec::new();
    let (mut results, mut counters) = (Vec::new(), Vec::new());
    for (v, outs) in changed {
        // By how much a counter changes in each arm.
        let step = |n: usize| match (outs[n], made(&arms[n].insts, outs[n])) {
            (op, _) if op == Op::V(v) => Some(0),
            (_, Some(Inst::Bin(BinK::Add, _, Op::V(a), Op::C(c)))) if *a == v => Some(*c),
            (_, Some(Inst::Bin(BinK::Sub, _, Op::V(a), Op::C(c)))) if *a == v => Some(c.wrapping_neg()),
            _ => None,
        };
        let new = f.nvregs;
        f.nvregs += 1;
        if let (Some(yes), Some(no), false) = (step(0), step(1), behind[v as usize]) {
            // The counter itself waits for one addition only.
            insts.push(pick(cond, new, Op::C(yes), Op::C(no)));
            let before = checks.len();
            checks.retain(|(n, root, by)| *root != Some(v) || *by != Some([yes, no][*n] as i128));
            counters.push((v, new, checks.len() != before));
        } else if cond == (BinK::And, Op::V(v), Op::C(1)) {
            let (odd, more) = match made(&arms[0].insts, outs[0]) {
                Some(Inst::Bin(BinK::Add, _, a @ Op::V(_), Op::C(1))) if one_more => (*a, true),
                _ => (outs[0], false),
            };
            needed(&arms[0].insts, odd, &mut insts);
            needed(&arms[1].insts, outs[1], &mut insts);
            insts.push(Inst::Pick(cond.0, new, cond.1, cond.2, odd, outs[1], more));
            results.push((v, Op::V(new)));
        } else {
            return None;
        }
    }
    let mut tested: Vec<V> = checks.into_iter().filter_map(|c| c.1).collect();
    tested.sort_unstable();
    tested.dedup();
    (insts.len() <= INSTS + RESULTS && tested.len() <= TESTED).then_some(Plan { tail, insts, results, counters, tested, end })
}

/// The condition behind `c` at the end of a block, how many instructions there only make it, and whether it is true
/// where `c` is not.
fn condition(insts: &[Inst], c: Op) -> ((BinK, Op, Op), usize, bool) {
    if let [.., Inst::Bin(k, d, x, y)] = insts
        && Op::V(*d) == c
        && k.is_compare()
        && !matches!(k, BinK::FEq | BinK::FNe)
        && ![*x, *y].contains(&c)
    {
        if let [.., Inst::Bin(BinK::And, t, p, q), _] = insts
            && matches!(k, BinK::Eq | BinK::Ne)
            && (*x, *y) == (Op::V(*t), Op::C(0))
            && [p, q].into_iter().all(|op| *op != *x && *op != c)
        {
            return ((BinK::And, *p, *q), 2, *k == BinK::Eq);
        }
        return ((*k, *x, *y), 1, false);
    }
    ((BinK::Ne, c, Op::C(0)), 0, false)
}

fn pick((k, x, y): (BinK, Op, Op), d: V, yes: Op, no: Op) -> Inst {
    if (yes, no) == (Op::C(1), Op::C(0)) && (k.is_compare() || y == Op::C(1)) {
        return Inst::Bin(k, d, x, y);
    }
    if (yes, no) == (Op::C(0), Op::C(1)) && matches!(k, BinK::Lt | BinK::Le) {
        return Inst::Bin(if k == BinK::Lt { BinK::Le } else { BinK::Lt }, d, y, x);
    }
    Inst::Pick(k, d, x, y, yes, no, false)
}

/// Adds the instructions that make `op`, in their order.
fn needed(insts: &[Inst], op: Op, to: &mut Vec<Inst>) {
    if made(to, op).is_none()
        && let Some(i) = made(insts, op)
    {
        i.clone().each_use(&mut |op| needed(insts, *op, to));
        to.push(i.clone());
    }
}

/// Which registers have a part in the condition, on this trip of the loop or on a later one.
fn depends_on(f: &mut Func, body: &[bool], cond: (BinK, Op, Op)) -> Vec<bool> {
    let mut behind = vec![false; f.nvregs as usize];
    for op in [cond.1, cond.2] {
        if let Op::V(v) = op {
            behind[v as usize] = true;
        }
    }
    let mut again = true;
    while again {
        again = false;
        for (block, _) in f.blocks.iter_mut().zip(body).filter(|b| *b.1) {
            for i in block.insts.iter_mut().rev() {
                if i.def().is_some_and(|d| behind[d as usize]) {
                    i.each_use(&mut |op| {
                        if let Op::V(v) = op
                            && !std::mem::replace(&mut behind[*v as usize], true)
                        {
                            again = true;
                        }
                    });
                }
            }
        }
    }
    behind
}

fn change(f: &mut Func, b: usize, plan: Plan, uses: &[u32]) -> usize {
    let Term::Br(c, yes, no) = f.blocks[b].term else { return b };
    // What only the jump needs goes where the jump goes.
    let at = f.blocks[b].insts.len() - plan.tail;
    let alone = f.blocks[b].insts[at..].iter().all(|i| i.def().is_some_and(|d| uses[d as usize] == 1));
    let test = if alone { f.blocks[b].insts.split_off(at) } else { Vec::new() };
    let mut slow = None;
    let mut now = b;
    // Ends the block: on to a new one if `check` is true, and to the `if` as it was otherwise.
    let mut check = |f: &mut Func, now: &mut usize, check: V| {
        let slow = *slow.get_or_insert_with(|| {
            f.blocks.push(Block { insts: test.clone(), term: Term::Br(c, yes, no) });
            f.blocks.len() - 1
        });
        f.blocks.push(Block { insts: Vec::new(), term: Term::Trap });
        f.blocks[*now].term = Term::Br(Op::V(check), f.blocks.len() - 1, slow);
        *now = f.blocks.len() - 1;
    };
    if !plan.tested.is_empty() {
        // Moved up by 2^56, a number that is allowed has none of the bits from 57 on, and so have several together.
        let mut all = Op::C(0);
        for v in plan.tested {
            let up = bin(f, now, BinK::Add, Op::V(v), Op::C(1 << BITS));
            all = if all == Op::C(0) { up } else { bin(f, now, BinK::Or, all, up) };
        }
        let high = bin(f, now, BinK::And, all, Op::C(-1 << (BITS + 1)));
        let Op::V(small) = bin(f, now, BinK::Eq, high, Op::C(0)) else { return b };
        check(f, &mut now, small);
    }
    f.blocks[now].insts.extend(plan.insts);
    let mut results = plan.results;
    for (v, by, checked) in plan.counters {
        let (v_op, by) = (Op::V(v), Op::V(by));
        let sum = bin(f, now, BinK::Add, v_op, by);
        results.push((v, sum));
        if checked {
            // The shape that `native::overflow_check` makes one instruction and a jump of.
            let (x, y) = (bin(f, now, BinK::Xor, v_op, sum), bin(f, now, BinK::Xor, by, sum));
            let sign = bin(f, now, BinK::And, x, y);
            let Op::V(fits) = bin(f, now, BinK::Le, Op::C(0), sign) else { return b };
            check(f, &mut now, fits);
        }
    }
    f.blocks[now].insts.extend(results.into_iter().map(|(v, op)| Inst::Mov(v, op)));
    f.blocks[now].term = Term::Jmp(plan.end);
    now
}

/// Adds an instruction to a block, and gives its result.
fn bin(f: &mut Func, block: usize, k: BinK, a: Op, b: Op) -> Op {
    let d = f.nvregs;
    f.nvregs += 1;
    f.blocks[block].insts.push(Inst::Bin(k, d, a, b));
    Op::V(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// How many choices in the main program lose their jump.
    fn picks(source: &str) -> usize {
        crate::opt::set_level(3);
        crate::opt::set_hypo(crate::hypo::Parts(1));
        let mut m = crate::compile::compile(source, Path::new("t.bt"), crate::compile::Target::Vm).unwrap();
        let main = m.main;
        run(&mut m.funcs[main], true).len()
    }

    const LIST: &str = "xs := each i in 0..50 -> i * 7 % 11\na := 0\nb := 0\n";

    #[test]
    fn counters_and_halving_are_picked() {
        for body in [
            "for i in 0..50 { if xs[i] < 5 { a += 1 } else { b += 3 } }",
            "for i in 0..50 { if xs[i] & 4 == 0 { a += 1 } }",
            "for i in 0..50 { if xs[i] != 5 { a -= 2 } else { a += 2 } }",
            "a = 97\nwhile a != 1 { if a % 2 == 0 { a = a / 2 } else { a = 3 * a + 1 }\n b += 1 }",
        ] {
            // `hypo_loops` may have made a second copy of the loop.
            assert!((1..=2).contains(&picks(&format!("{LIST}{body}\nprint! a, b\n"))), "{body}");
        }
    }

    /// Each step reads the one before it twice. Following both every time takes 2^26 steps.
    #[test]
    fn a_chain_of_doublings_is_followed_once() {
        let program = |first: &str, step: &str, last: &str| {
            format!("a := int(args!()[0])\nwhile a != 1 {{ if a % 2 == 0 {{ a = a / 2 }} else {{ {first}\n{}{last} }} }}\nprint! a\n", format!("{step}\n").repeat(26))
        };
        let start = std::time::Instant::now();
        picks(&format!("// bt: wrapping\n{}", program("", "a = a * a", "")));
        picks(&program("y := wsub(a, a)", "y = wadd(y, y)", "a = y + 1"));
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn other_choices_keep_their_jump() {
        for body in [
            // The condition depends on what changes, or the arms do more than count.
            "for i in 0..50 { if a < xs[i] { a += 1 } else { b += 1 } }",
            "for i in 0..50 { if xs[i] > a { a = xs[i] } }",
            "for i in 0..50 { if xs[i] > 4 { a += xs[i] } }",
            "a = 50\nwhile b < a { m := (a + b) / 2\n if xs[m] < 5 { b = m + 1 } else { a = m } }",
            "for i in 0..50 { if xs[i] > 4 { a += 1\n show! a } }",
            "for i in 0..50 { if xs[i] > 4 { xs[i] = 1 } }",
            "for i in 0..50 { if xs[i] > 4 { a += 1000000000000000000 * 2 } }",
            // Not in a loop.
            "if xs[3] > 4 { a += 1 }",
        ] {
            assert_eq!(picks(&format!("{LIST}{body}\nprint! a, b\n")), 0, "{body}");
        }
    }
}
