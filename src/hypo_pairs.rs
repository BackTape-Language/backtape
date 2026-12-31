//! Hyper-O, part 2: an inner loop that calculates with decimals runs for several trips of the loop around it
//! at once, two in each vector register.
//!
//! Nothing is proven about those trips. In front of the inner loop the program guesses what the next trips
//! will start it with, and runs it for this trip and the guesses together. When a next trip gets there, it
//! compares its true start with the guess, bit by bit. If they are the same, so is the result, because the
//! inner loop does nothing but calculate; if not, the inner loop runs as it was. The same happens when a trip
//! would stop the program.
//!
//! This runs on the way to machine code only.

use crate::hypo_simd::Step;
use crate::native::live_in;
use crate::ir::*;
use crate::opt3::{dominators, natural_loops};
use std::collections::HashMap;

/// Fewer calculations with decimals than this do not pay for the work around them.
const FEWEST: usize = 4;
const MOST_OPS: usize = 60;
/// After a try that did not pay, so many trips go by without one: 1, 3, 7 and so on, up to this. A try that
/// did pay halves the number.
const PAUSE: i64 = 31;
/// A shared run with fewer rounds than this does not pay.
const SHORT: i64 = 8;

/// What `Inst::Race` does, with the registers chosen.
#[derive(Clone, Debug)]
pub struct Race {
    /// The values all lanes share, then the starts of each lane.
    pub args: Vec<Op>,
    pub same: Vec<Place>,
    pub starts: Vec<Place>,
    /// How many numbers of 16 bytes wait in memory.
    pub places: usize,
    pub steps: Vec<Step>,
    /// For each pair: which lanes still run, all bits or none.
    pub live: Vec<u8>,
    /// For each pair: negative where the program would stop. Empty if it never would.
    pub bad: Vec<u8>,
    /// The registers with the results: for each pair, each result of both lanes.
    pub results: Vec<u8>,
    pub scratch: [u8; 2],
    /// Stops after `1 << MOST_ROUNDS` rounds, even if this trip is not done.
    pub limited: bool,
}

/// On all cores a trip without an end must notice that its work is not wanted any more. The loop as it was looks
/// for that, so this many rounds later it takes over.
pub const MOST_ROUNDS: u8 = 24;

/// How a loop in a slice of `hypo_threads` starts: it counts its steps, and now and then looks whether its work is
/// still wanted. What the loop itself does begins at `real`.
struct Counted {
    left: V,
    steps: i64,
    look: usize,
    real: usize,
    stop: usize,
}

fn counted(f: &Func, header: usize, body: &[bool], preds: &[Vec<usize>]) -> Option<Counted> {
    // No name in a program has a `$`, and the only calls in a slice are these.
    if !f.name.ends_with("$slice") {
        return None;
    }
    let [Inst::Bin(BinK::Sub, left, Op::V(a), Op::C(steps)), Inst::Bin(BinK::Lt, over, Op::V(b), Op::C(0))] = f.blocks[header].insts[..] else { return None };
    let Term::Br(Op::V(asked), look, real) = f.blocks[header].term else { return None };
    let Term::Br(_, wanted, stop) = f.blocks[look].term else { return None };
    let calls = f.blocks[look].insts.iter().any(Inst::is_call);
    let right = left == a && left == b && asked == over && calls && wanted == real && preds[look] == [header] && body[look] && body[real] && !body[stop];
    right.then_some(Counted { left, steps, look, real, stop })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Reg(u8),
    /// The loop does not change it, and there are not enough registers.
    Memory(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Live,
    Bad,
    /// What a register held when the lane left the loop.
    Held(V),
    Var(V),
}

/// One operation of a round, named by its place.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lop {
    /// What a slot held when the round began.
    In(usize),
    Same(Op),
    Bin(BinK, usize, usize),
    Shift(BinK, usize, u8),
    Sqrt(usize),
    /// All bits where it is true.
    Cmp(BinK, usize, usize),
    /// Mask, value where it is set, value elsewhere.
    Pick(usize, usize, usize),
}

impl Lop {
    fn uses(self) -> Vec<usize> {
        match self {
            Lop::In(_) | Lop::Same(_) => vec![],
            Lop::Bin(_, a, b) | Lop::Cmp(_, a, b) => vec![a, b],
            Lop::Shift(_, a, _) | Lop::Sqrt(a) => vec![a],
            Lop::Pick(m, a, b) => vec![m, a, b],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Val {
    Lane(usize),
    /// 1 where the operation gave all bits, or where it did not if the second is set.
    Mask(usize, bool),
    /// 1 where the operation gave a negative number, or the other way round.
    Sign(usize, bool),
}

#[derive(Default, Debug)]
struct Round {
    ops: Vec<Lop>,
    slots: Vec<Slot>,
    /// What each slot holds after the round.
    next: Vec<usize>,
    results: Vec<V>,
}

/// Puts everything into a function that it can. `wide`: a register may turn out to hold four numbers, so there
/// are values for twice as many lanes.
pub fn run(f: &mut Func, regs: &[u8], wide: bool) {
    shorten(f);
    // A loop that was done has another way in, so it is not found again.
    while one(f, regs, wide) {}
}

/// A test whose answer is known from the test in front of it is skipped: `a and b` makes those.
fn shorten(f: &mut Func) {
    loop {
        let mut changed = false;
        for b in 0..f.blocks.len() {
            let Term::Br(Op::V(c), yes, no) = f.blocks[b].term else { continue };
            let over = |t: usize, is: bool| {
                let Term::Br(Op::V(m), y, n) = f.blocks[t].term else { return t };
                let last = f.blocks[b].insts.iter().rev().find(|i| matches!(i.def(), Some(d) if d == m || d == c));
                let same = m == c || matches!(last, Some(Inst::Mov(d, Op::V(s))) if *d == m && *s == c);
                if t != b && f.blocks[t].insts.is_empty() && same { if is { y } else { n } } else { t }
            };
            let new = (over(yes, true), over(no, false));
            if new != (yes, no) {
                f.blocks[b].term = Term::Br(Op::V(c), new.0, new.1);
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

fn one(f: &mut Func, regs: &[u8], wide: bool) -> bool {
    let (order, idom, preds) = dominators(f);
    let loops = natural_loops(f, &order, &idom, &preds);
    let live = live_in(f);
    for (header, body) in &loops {
        if loops.iter().any(|l| l.0 != *header && body[l.0]) {
            continue;
        }
        let Some((outer, around)) = loops.iter().find(|l| l.0 != *header && l.1[*header]) else { continue };
        let mut front = preds[*header].iter().filter(|p| !body[**p]);
        let (Some(&front), None) = (front.next(), front.next()) else { continue };
        let count = counted(f, *header, body, &preds);
        let Some((round, leave)) = round(f, *header, body, &live, count.as_ref()) else { continue };
        if share(f, (regs, wide), &live, round, &preds, front, *header, leave, body, (*outer, around), count) {
            return true;
        }
    }
    false
}

fn written(f: &Func, body: &[bool]) -> Vec<bool> {
    let mut w = vec![false; f.nvregs as usize];
    for d in f.blocks.iter().zip(body).filter(|b| *b.1).flat_map(|b| &b.0.insts).filter_map(Inst::def) {
        w[d as usize] = true;
    }
    w
}

impl Round {
    /// The same operation is not done twice.
    fn op(&mut self, op: Lop) -> usize {
        self.ops.iter().position(|o| *o == op).unwrap_or_else(|| {
            self.ops.push(op);
            self.ops.len() - 1
        })
    }

    fn slot(&mut self, slot: Slot) -> usize {
        let n = self.slots.iter().position(|s| *s == slot).unwrap_or_else(|| {
            self.slots.push(slot);
            self.next.push(usize::MAX);
            self.slots.len() - 1
        });
        self.op(Lop::In(n))
    }

    fn flip(&mut self, a: usize) -> usize {
        let ones = self.op(Lop::Same(Op::C(-1)));
        self.op(Lop::Bin(BinK::Xor, a, ones))
    }

    /// All bits where `v` is true.
    fn mask(&mut self, v: Val) -> Option<usize> {
        let (m, not) = match v {
            Val::Lane(_) => return None,
            Val::Mask(m, not) => (m, not),
            Val::Sign(a, not) => {
                let zero = self.op(Lop::Same(Op::C(0)));
                (self.op(Lop::Cmp(BinK::Lt, a, zero)), not)
            }
        };
        Some(if not { self.flip(m) } else { m })
    }
}

/// What one round of the loop at `header` does, and the block it leaves to. The steps are not counted.
fn round(f: &Func, header: usize, body: &[bool], live: &[Vec<u64>], count: Option<&Counted>) -> Option<(Round, usize)> {
    let mut body = body.to_vec();
    if let Some(c) = count {
        (body[header], body[c.look]) = (false, false);
    }
    // The way back goes to the header.
    let inside = |b: usize| body[b] || b == header;
    let written = written(f, &body);
    let trap = |b: usize| !inside(b) && (matches!(f.blocks[b].term, Term::Trap) || count.is_some_and(|c| c.stop == b));
    let mut leave = None;
    for b in (0..body.len()).filter(|b| body[*b]) {
        for t in f.blocks[b].term.targets() {
            if !inside(t) && !trap(t) && *leave.get_or_insert(t) != t {
                return None;
            }
        }
    }
    let leave = leave?;
    let mut r = Round { results: (0..written.len()).filter(|v| written[*v] && live[leave][v / 64] >> (v % 64) & 1 != 0).map(|v| v as V).collect(), ..Round::default() };
    if r.results.is_empty() {
        return None;
    }
    let mut cur: HashMap<V, Val> = HashMap::new();
    let alive = r.slot(Slot::Live);
    let mut alive_now = alive;
    let mut bad: Option<usize> = None;
    let mut held: Vec<Option<usize>> = vec![None; r.results.len()];
    // What the results were at the last test for leaving the loop.
    let mut kept: Vec<usize> = Vec::new();
    // `a < b` that hold in every lane that still runs.
    let mut below: Vec<(usize, usize)> = Vec::new();
    let mut decimals = 0;
    let (mut b, mut seen) = (count.map_or(header, |c| c.real), 0);
    loop {
        seen += 1;
        for inst in &f.blocks[b].insts {
            let (d, made) = match *inst {
                Inst::Mov(d, a) => (d, value(&mut r, &cur, a)),
                Inst::Un(k, d, a) => {
                    let a = lane(&mut r, &cur, a)?;
                    let mut with = |k, c| {
                        let c = r.op(Lop::Same(Op::C(c)));
                        Lop::Bin(k, a, c)
                    };
                    let op = match k {
                        UnK::FSqrt => Lop::Sqrt(a),
                        UnK::FNeg => with(BinK::Xor, i64::MIN),
                        UnK::FAbs => with(BinK::And, i64::MAX),
                        UnK::Not => with(BinK::Xor, -1),
                        _ => return None,
                    };
                    (d, Val::Lane(r.op(op)))
                }
                Inst::Bin(k, d, a, b) => {
                    use BinK::*;
                    let (x, y) = (value(&mut r, &cur, a), value(&mut r, &cur, b));
                    let made = match (k, x, y) {
                        (Shl | Shr, Val::Lane(x), _) => {
                            let Op::C(by @ 1..=63) = b else { return None };
                            Val::Lane(r.op(Lop::Shift(k, x, by as u8)))
                        }
                        (Add | Sub | And | Or | Xor | FAdd | FSub | FMul | FDiv, Val::Lane(x), Val::Lane(y)) => {
                            decimals += matches!(k, FAdd | FSub | FMul | FDiv) as usize;
                            Val::Lane(r.op(Lop::Bin(k, x, y)))
                        }
                        (Lt, Val::Lane(x), Val::Lane(_)) if b == Op::C(0) => Val::Sign(x, false),
                        (Le, Val::Lane(_), Val::Lane(y)) if a == Op::C(0) => Val::Sign(y, true),
                        (Eq | Lt | FEq | FLt | FLe, Val::Lane(x), Val::Lane(y)) => Val::Mask(r.op(Lop::Cmp(k, x, y)), false),
                        (Ne, Val::Lane(x), Val::Lane(y)) => Val::Mask(r.op(Lop::Cmp(Eq, x, y)), true),
                        (FNe, Val::Lane(x), Val::Lane(y)) => Val::Mask(r.op(Lop::Cmp(FEq, x, y)), true),
                        (Le, Val::Lane(x), Val::Lane(y)) => match grows(&r.ops, x, y) {
                            // Wrong only where the sum went from positive to negative.
                            Some((from, to)) => {
                                let not = r.flip(from);
                                Val::Sign(r.op(Lop::Bin(And, to, not)), true)
                            }
                            None => Val::Mask(r.op(Lop::Cmp(Lt, y, x)), true),
                        },
                        (And | Or, Val::Mask(..) | Val::Sign(..), Val::Mask(..) | Val::Sign(..)) => {
                            let (x, y) = (r.mask(x)?, r.mask(y)?);
                            Val::Mask(r.op(Lop::Bin(k, x, y)), false)
                        }
                        (Eq, Val::Mask(m, not), _) if b == Op::C(0) => Val::Mask(m, !not),
                        (Xor, Val::Mask(m, not), _) if b == Op::C(1) => Val::Mask(m, !not),
                        _ => return None,
                    };
                    (d, made)
                }
                _ => return None,
            };
            cur.insert(d, made);
        }
        let (stay, next, stops) = match f.blocks[b].term {
            Term::Jmp(t) => (None, t, false),
            Term::Br(c, yes, no) => {
                let (next, other, not) = if inside(yes) { (yes, no, false) } else { (no, yes, true) };
                if inside(other) || !inside(next) {
                    return None;
                }
                let stay = match value(&mut r, &cur, c) {
                    Val::Lane(_) => return None,
                    Val::Mask(m, n) => Val::Mask(m, n ^ not),
                    Val::Sign(m, n) => Val::Sign(m, n ^ not),
                };
                (Some(stay), next, trap(other))
            }
            _ => return None,
        };
        let mut now = Vec::new();
        for n in 0..r.results.len() {
            let v = r.results[n];
            now.push(lane(&mut r, &cur, Op::V(v))?);
        }
        if let Some(stay) = stay {
            // What is below another number can grow by one.
            if stops
                && let Val::Sign(w, true) = stay
                && let Lop::Bin(BinK::And, sum, _) = r.ops[w]
                && let Lop::Bin(BinK::Add, x, by) = r.ops[sum]
                && r.ops[by] == Lop::Same(Op::C(1))
                && below.iter().any(|b| b.0 == x)
            {
                if next == header {
                    break;
                }
                b = next;
                continue;
            }
            if stops {
                let (Val::Sign(w, fine) | Val::Mask(w, fine)) = stay else { return None };
                // `fine` says that the program stops where `w` is set.
                let w = if fine { w } else { r.flip(w) };
                let hit = r.op(Lop::Bin(BinK::And, alive_now, w));
                let old = bad.unwrap_or_else(|| r.slot(Slot::Bad));
                bad = Some(r.op(Lop::Bin(BinK::Or, old, hit)));
            } else {
                if let Val::Mask(m, false) = stay
                    && let Lop::Cmp(BinK::Lt, x, y) = r.ops[m]
                {
                    below.push((x, y));
                }
                // A lane that leaves here keeps what it has. One that goes on takes it again at the next test.
                if kept != now {
                    for n in 0..now.len() {
                        let old = held[n].unwrap_or_else(|| r.slot(Slot::Held(r.results[n])));
                        held[n] = Some(r.op(Lop::Pick(alive_now, now[n], old)));
                    }
                    kept = now;
                }
                let m = r.mask(stay)?;
                alive_now = r.op(Lop::Bin(BinK::And, alive_now, m));
            }
        }
        if next == header {
            break;
        }
        if seen > body.len() {
            return None;
        }
        b = next;
    }
    if seen != body.iter().filter(|b| **b).count() || decimals < FEWEST || r.ops.len() > MOST_OPS {
        return None;
    }
    let mut n = 0;
    while n < r.slots.len() {
        r.next[n] = match r.slots[n] {
            Slot::Live => alive_now,
            Slot::Bad => bad?,
            Slot::Held(v) => held[r.results.iter().position(|x| *x == v)?]?,
            Slot::Var(v) => lane(&mut r, &cur, Op::V(v))?,
        };
        n += 1;
    }
    if held.contains(&None) {
        return None;
    }
    Some((r, leave))
}

/// If `Le(x, y)` only asks whether adding a constant went past the end: what must not be negative while what
/// is. `y` is `x` plus something, or `x` is `y` minus something.
fn grows(ops: &[Lop], x: usize, y: usize) -> Option<(usize, usize)> {
    let by = |n: usize, from: usize, up: bool| match ops[n] {
        Lop::Bin(k @ (BinK::Add | BinK::Sub), a, c) if a == from => match ops[c] {
            Lop::Same(Op::C(c)) if c != i64::MIN => (c >= 0) == ((k == BinK::Add) == up) || c == 0,
            _ => false,
        },
        _ => false,
    };
    if by(y, x, true) {
        // x + c: x is not negative and the sum is.
        return Some((x, y));
    }
    // y - c: y is negative and the difference is not.
    by(x, y, false).then_some((x, y))
}

fn value(r: &mut Round, cur: &HashMap<V, Val>, op: Op) -> Val {
    match op {
        Op::C(_) => Val::Lane(r.op(Lop::Same(op))),
        // Whether it is the same for all lanes is decided later.
        Op::V(v) => cur.get(&v).copied().unwrap_or_else(|| Val::Lane(r.slot(Slot::Var(v)))),
    }
}

fn lane(r: &mut Round, cur: &HashMap<V, Val>, op: Op) -> Option<usize> {
    match value(r, cur, op) {
        Val::Lane(n) => Some(n),
        _ => None,
    }
}

/// Calculates what a register will hold when a later trip reaches the inner loop.
struct Guess<'a> {
    /// What every trip does on its way to the inner loop.
    way: Vec<&'a Inst>,
    /// For each register that changes by the same amount on each trip: that amount.
    grows: HashMap<V, i64>,
    changes: &'a [bool],
    made: Vec<Inst>,
    known: HashMap<(V, usize), Op>,
    next: V,
}

impl Guess<'_> {
    /// `op` as it is in front of instruction `at`, `trips` trips from now.
    fn at(&mut self, op: Op, at: usize, trips: i64) -> Option<Op> {
        let Op::V(v) = op else { return Some(op) };
        if !self.changes[v as usize] {
            return Some(op);
        }
        let def = (0..at).rev().find(|n| self.way[*n].def() == Some(v));
        let key = (v, def.map_or(0, |n| n + 1));
        if let Some(op) = self.known.get(&key) {
            return Some(*op);
        }
        if self.made.len() > 24 {
            return None;
        }
        let new = match def.map(|n| (n, self.way[n])) {
            None => Inst::Bin(BinK::Add, 0, op, Op::C(self.grows.get(&v)?.wrapping_mul(trips))),
            Some((n, Inst::Mov(_, a))) => {
                let a = self.at(*a, n, trips)?;
                self.known.insert(key, a);
                return Some(a);
            }
            Some((n, Inst::Un(k, _, a))) => Inst::Un(*k, 0, self.at(*a, n, trips)?),
            Some((n, Inst::Bin(k, _, a, b))) => {
                // Nothing here may stop the program.
                if matches!(k, BinK::SDiv | BinK::UDiv | BinK::SRem | BinK::URem) && !matches!(b, Op::C(c) if *c > 0) {
                    return None;
                }
                Inst::Bin(*k, 0, self.at(*a, n, trips)?, self.at(*b, n, trips)?)
            }
            _ => return None,
        };
        let d = self.next;
        self.next += 1;
        self.made.push(new);
        self.made.last_mut().unwrap().set_def(d);
        self.known.insert(key, Op::V(d));
        Some(Op::V(d))
    }
}

#[allow(clippy::too_many_arguments)]
fn share(f: &mut Func, (regs, wide): (&[u8], bool), live: &[Vec<u64>], mut round: Round, preds: &[Vec<usize>], front: usize, header: usize, leave: usize, body: &[bool], outer: (usize, &[bool]), counted: Option<Counted>) -> bool {
    let changes = written(f, outer.1);
    // The blocks every trip goes through, from the front of the inner loop back.
    let mut way = vec![front];
    while way[way.len() - 1] != outer.0
        && let [p] = preds[way[way.len() - 1]][..]
        && !way.contains(&p)
    {
        way.push(p);
    }
    let way: Vec<&Inst> = way.iter().rev().flat_map(|b| &f.blocks[*b].insts).collect();
    let mut defs: HashMap<V, Vec<(usize, &Inst)>> = HashMap::new();
    for (b, block) in f.blocks.iter().enumerate().filter(|b| outer.1[b.0]) {
        for i in &block.insts {
            if let Some(d) = i.def() {
                defs.entry(d).or_default().push((b, i));
            }
        }
    }
    let mut grows = HashMap::new();
    for (v, list) in &defs {
        let [(b, mut i)] = list[..] else { continue };
        if let Inst::Mov(_, Op::V(t)) = i
            && let Some([(_, from)]) = defs.get(t).map(|l| &l[..])
        {
            i = from;
        }
        if let Inst::Bin(BinK::Add, _, Op::V(a), Op::C(by)) = i
            && a == v
            && !body[b]
        {
            grows.insert(*v, *by);
        }
    }

    // What all lanes start with needs no lane of its own, unless the loop changes it.
    let constant = |v: V| match way.iter().rev().find(|i| i.def() == Some(v)) {
        Some(Inst::Mov(_, c @ Op::C(_))) => Some(*c),
        None if !changes[v as usize] => Some(Op::V(v)),
        _ => None,
    };
    let mut varies = Vec::new();
    for s in 0..round.slots.len() {
        let Slot::Var(v) = round.slots[s] else { continue };
        let here = round.ops.iter().position(|o| *o == Lop::In(s)).expect("it was read");
        match constant(v) {
            Some(c) if round.next[s] == here => round.ops[here] = Lop::Same(c),
            Some(_) => {}
            None => varies.push(v),
        }
    }
    if varies.is_empty() {
        return false;
    }
    let Some((pairs, race, starts)) = [4, 3, 2, 1].into_iter().skip(if wide { 2 } else { 0 }).find_map(|pairs| {
        (0..round.ops.len()).find_map(|wait| plan(&round, regs, pairs, wait)).map(|(r, s)| (pairs, r, s))
    }) else { return false };
    let lanes = if wide { 4 * pairs } else { 2 * pairs };
    let first = f.nvregs;
    let mut next = first;
    let mut new = |n: usize| {
        next += n as V;
        (next - n as V..next).collect::<Vec<V>>()
    };
    let results = round.results.clone();
    // Trip 0 is this one.
    let guesses: Vec<Vec<V>> = (0..lanes).map(|_| new(varies.len())).collect();
    let found: Vec<Vec<V>> = (0..lanes).map(|_| new(results.len())).collect();
    let [waiting, pause, longer, count, rounds, a, b, steps] = new(8)[..] else { unreachable!() };
    let mut go = Vec::new();
    for (k, guess) in guesses.iter().enumerate().skip(1) {
        let mut g = Guess { way: way.clone(), grows: grows.clone(), changes: &changes, made: Vec::new(), known: HashMap::new(), next };
        for (v, to) in varies.iter().zip(guess) {
            let Some(op) = g.at(Op::V(*v), g.way.len(), k as i64) else { return false };
            g.made.push(Inst::Mov(*to, op));
        }
        next = g.next;
        go.append(&mut g.made);
    }

    let mut race = race;
    race.limited = counted.is_some();
    for (k, guess) in guesses.iter().enumerate() {
        for s in &starts {
            let Slot::Var(v) = round.slots[*s] else { unreachable!() };
            race.args.push(match (constant(v), varies.iter().position(|x| *x == v)) {
                (Some(c), _) => c,
                (None, Some(n)) if k > 0 => Op::V(guess[n]),
                _ => Op::V(v),
            });
        }
    }
    let give = |k: usize| results.iter().zip(&found[k]).map(|(v, r)| Inst::Mov(*v, Op::V(*r))).collect::<Vec<_>>();
    go.push(Inst::Race(count, Box::new(race)));
    go.push(Inst::Lane(rounds, 0));
    for (k, found) in found.iter().enumerate() {
        for (n, to) in found.iter().enumerate() {
            go.push(Inst::Lane(*to, 1 + 2 * (k / 2 * results.len() + n) + k % 2));
        }
    }

    let bin = Inst::Bin;
    if let Some(c) = counted {
        go.push(bin(BinK::Mul, steps, Op::V(rounds), Op::C(c.steps)));
        go.push(bin(BinK::Sub, c.left, Op::V(c.left), Op::V(steps)));
    }
    let base = f.blocks.len();
    let [check, hit, miss, off, start, good, resume, poor, paid, rest, enter, own] = std::array::from_fn(|n| base + 1 + n);
    let mut blocks = vec![Block { insts: vec![], term: Term::Br(Op::V(waiting), check, off) }];
    // The guesses move up one place each time one is used.
    let mut insts = vec![bin(BinK::Sub, waiting, Op::V(waiting), Op::C(1)), Inst::Mov(a, Op::C(0))];
    for (v, g) in varies.iter().zip(&guesses[1]) {
        insts.push(bin(BinK::Xor, b, Op::V(*v), Op::V(*g)));
        insts.push(bin(BinK::Or, a, Op::V(a), Op::V(b)));
    }
    blocks.push(Block { insts, term: Term::Br(Op::V(a), miss, hit) });
    let mut insts = give(1);
    for k in 2..lanes {
        let up = guesses[k].iter().zip(&guesses[k - 1]).chain(found[k].iter().zip(&found[k - 1]));
        insts.extend(up.map(|(from, to)| Inst::Mov(*to, Op::V(*from))));
    }
    // It paid if all its guesses were right.
    blocks.push(Block { insts, term: Term::Br(Op::V(waiting), leave, paid) });
    let lost = || {
        [
            bin(BinK::Shl, longer, Op::V(longer), Op::C(1)),
            bin(BinK::Or, longer, Op::V(longer), Op::C(1)),
            bin(BinK::And, longer, Op::V(longer), Op::C(PAUSE)),
            Inst::Mov(pause, Op::V(longer)),
        ]
    };
    blocks.push(Block { insts: [Inst::Mov(waiting, Op::C(0))].into_iter().chain(lost()).collect(), term: Term::Jmp(own) });
    blocks.push(Block { insts: vec![], term: Term::Br(Op::V(pause), rest, start) });
    blocks.push(Block { insts: go, term: Term::Br(Op::V(count), good, resume) });
    let mut insts = give(0);
    insts.extend([
        bin(BinK::Sub, waiting, Op::V(count), Op::C(1)),
        bin(BinK::Lt, a, Op::V(rounds), Op::C(SHORT)),
        bin(BinK::Lt, b, Op::V(count), Op::C(2)),
        bin(BinK::Or, a, Op::V(a), Op::V(b)),
    ]);
    blocks.push(Block { insts, term: Term::Br(Op::V(a), poor, leave) });
    blocks.push(Block { insts: lost().to_vec(), term: Term::Jmp(own) });
    blocks.push(Block { insts: lost().to_vec(), term: Term::Jmp(leave) });
    blocks.push(Block { insts: vec![bin(BinK::Shr, longer, Op::V(longer), Op::C(1))], term: Term::Jmp(leave) });
    blocks.push(Block { insts: vec![bin(BinK::Sub, pause, Op::V(pause), Op::C(1))], term: Term::Jmp(own) });
    // A guess is about this run of the loop around: what that loop does not change is not compared.
    blocks.push(Block { insts: vec![Inst::Mov(waiting, Op::C(0))], term: Term::Jmp(outer.0) });

    // The loop as it was gets registers of its own. The others are needed on both sides of the `Race`, which
    // uses all vector registers, so they would be in memory, also in here.
    let writes = written(f, body);
    let is_live = |b: usize, v: usize| live[b][v / 64] >> (v % 64) & 1 != 0;
    let mut mine: HashMap<V, V> = HashMap::new();
    let members: Vec<usize> = (0..base).filter(|b| body[*b]).collect();
    for b in &members {
        let block = &mut f.blocks[*b];
        let mut own = |v: V| {
            *mine.entry(v).or_insert_with(|| {
                next += 1;
                next - 1
            })
        };
        let mut use_own = |op: &mut Op| {
            if let Op::V(v) = op {
                *v = own(*v);
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut use_own));
        block.term.each_use(&mut use_own);
        for i in &mut block.insts {
            if let Some(d) = i.def() {
                i.set_def(own(d));
            }
        }
    }
    let mut mine: Vec<(V, V)> = mine.into_iter().collect();
    mine.sort_unstable();
    let insts = mine.iter().filter(|m| is_live(header, m.0 as usize)).map(|(v, m)| Inst::Mov(*m, Op::V(*v))).collect();
    blocks.push(Block { insts, term: Term::Jmp(header) });
    let mut ways_out: Vec<(usize, usize)> = Vec::new();
    for b in &members {
        f.blocks[*b].term.each_target(&mut |t| {
            if body.get(*t) == Some(&false) {
                let to = *t;
                *t = ways_out.iter().find(|w| w.0 == to).map_or(base + blocks.len(), |w| w.1);
                if *t == base + blocks.len() {
                    let back = mine.iter().filter(|m| writes[m.0 as usize] && is_live(to, m.0 as usize));
                    blocks.push(Block { insts: back.map(|(v, m)| Inst::Mov(*v, Op::V(*m))).collect(), term: Term::Jmp(to) });
                    ways_out.push((to, *t));
                }
            }
        });
    }

    f.nvregs = next;
    let turn = |block: &mut Block, from: usize, to: usize| {
        block.term.each_target(&mut |t| {
            if *t == from {
                *t = to;
            }
        })
    };
    turn(&mut f.blocks[front], header, base);
    for b in (0..base).filter(|b| !outer.1[*b]) {
        turn(&mut f.blocks[b], outer.0, enter);
    }
    f.blocks[0].insts.splice(0..0, [waiting, pause, longer].map(|v| Inst::Mov(v, Op::C(0))));
    // The new blocks go where they run, or every register would seem to be needed up to the end.
    let count = blocks.len();
    let place = |b: usize| match b {
        b if b >= base => front + 1 + b - base,
        b if b > front => b + count,
        b => b,
    };
    f.blocks.splice(front + 1..front + 1, blocks);
    for block in &mut f.blocks {
        block.term.each_target(&mut |t| *t = place(*t));
    }
    true
}

/// Gives out registers for so many pairs of lanes, while `wait` of the values wait in memory. Also gives the slots that need a start.
fn plan(r: &Round, regs: &[u8], pairs: usize, wait: usize) -> Option<(Race, Vec<usize>)> {
    // On arm64 the results stay in the first eight registers, which hold nothing else.
    if pairs * r.results.len() > 8 || regs.len() < 4 {
        return None;
    }
    let (regs, scratch) = regs.split_at(regs.len() - 2);
    let mut free: Vec<u8> = regs.iter().rev().copied().collect();
    const END: usize = usize::MAX;
    let mut last = vec![None; r.ops.len()];
    let mut wanted = vec![false; r.ops.len()];
    for n in &r.next {
        wanted[*n] = true;
        last[*n] = Some(END);
    }
    for n in (0..r.ops.len()).rev() {
        if wanted[n] {
            for u in r.ops[n].uses() {
                wanted[u] = true;
                last[u] = last[u].max(Some(n));
            }
        }
    }
    let slots: Vec<usize> = (0..r.slots.len()).filter(|s| r.ops.iter().zip(&wanted).any(|(o, w)| *w && *o == Lop::In(*s))).collect();
    // What is read least waits. Something that changes never does.
    let input = |s: usize| r.ops.iter().position(|o| *o == Lop::In(s));
    let mut waits: Vec<usize> = (0..r.ops.len())
        .filter(|n| wanted[*n] && matches!(r.ops[*n], Lop::Same(_)) || matches!(r.ops[*n], Lop::In(s) if slots.contains(&s) && r.next[s] == *n))
        .collect();
    if wait > waits.len() {
        return None;
    }
    waits.sort_by_key(|n| r.ops.iter().zip(&wanted).filter(|o| *o.1 && o.0.uses().contains(n)).count());
    waits.truncate(wait);
    let mut places = 0;
    let mut place = || {
        places += 1;
        places - 1
    };
    let mut fill: Vec<Vec<Option<usize>>> = vec![vec![None; r.ops.len()]; pairs];
    let mut home = vec![vec![0; r.slots.len()]; pairs];
    let mut results = Vec::new();
    for pair in &mut home {
        for v in &r.results {
            let s = r.slots.iter().position(|s| *s == Slot::Held(*v))?;
            pair[s] = free.pop()?;
            results.push(pair[s]);
        }
    }
    for (pair, fill) in home.iter_mut().zip(&mut fill) {
        for s in slots.iter().filter(|s| !matches!(r.slots[**s], Slot::Held(_))) {
            match input(*s) {
                Some(n) if waits.contains(&n) => fill[n] = Some(place()),
                _ => pair[*s] = free.pop()?,
            }
        }
    }
    let mut reg: Vec<Option<u8>> = vec![None; r.ops.len()];
    let (mut same, mut args) = (Vec::new(), Vec::new());
    for (n, op) in r.ops.iter().enumerate() {
        if let Lop::Same(c) = op
            && wanted[n]
        {
            if waits.contains(&n) {
                let at = place();
                fill.iter_mut().for_each(|f| f[n] = Some(at));
                same.push(Place::Memory(at));
            } else {
                let x = free.pop()?;
                reg[n] = Some(x);
                same.push(Place::Reg(x));
            }
            args.push(*c);
        }
    }
    // A slot's new value goes straight into its register if nothing reads the old one afterwards.
    let mut direct: HashMap<usize, usize> = HashMap::new();
    for &s in &slots {
        let n = r.next[s];
        let old = input(s)?;
        let clear = match r.ops[n] {
            Lop::In(_) | Lop::Same(_) => false,
            Lop::Bin(_, _, b) | Lop::Cmp(_, _, b) => b != old,
            Lop::Pick(m, a, _) => m != old && a != old,
            Lop::Shift(..) | Lop::Sqrt(_) => true,
        };
        if clear && last[old].is_some_and(|l| l <= n) {
            if direct.contains_key(&n) {
                continue;
            }
            direct.insert(n, s);
            // The same for what leads up to it, if that starts with the old value and nothing else reads it.
            let (mut to, mut chain) = (n, Vec::new());
            while let [a, rest @ ..] = &r.ops[to].uses()[..]
                && !matches!(r.ops[to], Lop::Pick(..))
                && !rest.contains(a)
                && last[*a] == Some(to)
            {
                if *a == old {
                    direct.extend(chain.drain(..).map(|c| (c, s)));
                    break;
                }
                if matches!(r.ops[*a], Lop::In(_) | Lop::Same(_)) || direct.contains_key(a) {
                    break;
                }
                chain.push(*a);
                to = *a;
            }
        }
    }
    // Operation `n` is the last to read the register that was borrowed for `u`.
    let done = |u: usize, n: usize| last[u] == Some(n) && !matches!(r.ops[u], Lop::In(_) | Lop::Same(_)) && !direct.contains_key(&u);
    let mut steps = Vec::new();
    for (pair, fill) in home.iter().zip(&fill) {
        for (n, op) in r.ops.iter().enumerate() {
            if !wanted[n] {
                continue;
            }
            let d = match *op {
                Lop::Same(_) => continue,
                Lop::In(s) => {
                    reg[n] = fill[n].is_none().then_some(pair[s]);
                    continue;
                }
                _ => match (direct.get(&n), &op.uses()[..]) {
                    (Some(s), _) => pair[*s],
                    // The first number is not needed any more, so the result may replace it.
                    (None, [a, rest @ ..]) if done(*a, n) && !matches!(op, Lop::Pick(..)) && !rest.contains(a) => reg[*a]?,
                    _ => free.pop()?,
                },
            };
            let mut lent = Vec::new();
            for (k, u) in op.uses().into_iter().enumerate() {
                let Some(place) = fill[u] else { continue };
                if lent.iter().any(|l: &(usize, u8)| l.0 == u) {
                    continue;
                }
                let first = k == 0 && !matches!(op, Lop::Pick(..)) && !op.uses()[1..].contains(&u);
                let x = if first { d } else { free.pop()? };
                steps.push(Step::Fill { d: x, place });
                reg[u] = Some(x);
                lent.push((u, x));
            }
            let at = |n: usize| reg[n].expect("made before");
            let step = match *op {
                Lop::Bin(k, a, b) => Step::Bin { k, d, a: at(a), b: at(b) },
                Lop::Shift(k, a, by) => Step::Shift { k, d, a: at(a), by },
                Lop::Sqrt(a) => Step::Sqrt { d, a: at(a) },
                Lop::Cmp(k, a, b) => Step::Cmp { k, d, a: at(a), b: at(b) },
                Lop::Pick(m, a, b) => {
                    steps.push(Step::Mov { d, a: at(b) });
                    Step::Pick { d, a: at(a), m: at(m) }
                }
                Lop::In(_) | Lop::Same(_) => unreachable!(),
            };
            steps.push(step);
            for (u, x) in lent {
                reg[u] = None;
                if x != d {
                    free.push(x);
                }
            }
            reg[n] = Some(d);
            for u in op.uses() {
                if done(u, n) && reg[u] != Some(d) && !free.contains(&reg[u]?) {
                    free.push(reg[u]?);
                }
            }
        }
        // The other slots change at the end, all at once.
        let mut moves = Vec::new();
        let mut spare = Vec::new();
        for &s in slots.iter().filter(|s| direct.get(&r.next[**s]) != Some(*s) && input(**s) != Some(r.next[**s])) {
            let n = r.next[s];
            if let Some(place) = fill[n] {
                moves.push(Step::Fill { d: pair[s], place });
                continue;
            }
            let mut from = reg[n]?;
            if matches!(r.ops[n], Lop::In(_)) {
                let x = free.pop()?;
                spare.push(x);
                steps.push(Step::Mov { d: x, a: from });
                from = x;
            }
            moves.push(Step::Mov { d: pair[s], a: from });
        }
        steps.append(&mut moves);
        free.append(&mut spare);
        for (n, op) in r.ops.iter().enumerate() {
            if last[n] == Some(END) && !matches!(op, Lop::In(_) | Lop::Same(_)) && !direct.contains_key(&n) {
                free.push(reg[n]?);
            }
        }
    }
    let of = |slot: Slot| r.slots.iter().position(|s| *s == slot).map(|s| home.iter().map(|p| p[s]).collect::<Vec<u8>>());
    let starts: Vec<usize> = slots.iter().copied().filter(|s| matches!(r.slots[*s], Slot::Var(_))).collect();
    let race = Race {
        args,
        same,
        starts: home.iter().zip(&fill).flat_map(|(p, f)| starts.iter().map(|s| input(*s).and_then(|n| f[n]).map_or(Place::Reg(p[*s]), Place::Memory))).collect(),
        places,
        steps,
        live: of(Slot::Live)?,
        bad: of(Slot::Bad).unwrap_or_default(),
        results,
        scratch: [scratch[0], scratch[1]],
        limited: false,
    };
    Some((race, starts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{Target, compile};

    /// What tests/hypo.rs runs, with the number of loops that run for several trips at once.
    #[test]
    fn the_right_loops_are_shared() {
        crate::opt::set_level(3);
        crate::opt::set_hypo(crate::hypo::Parts(crate::hypo::Parts::SIMD));
        let registers: Vec<u8> = (0..24).collect();
        for part in include_str!("../tests/pairs.txt").split("//// ").filter(|p| !p.trim().is_empty()) {
            let m = compile(part.split_once('\n').unwrap().1, std::path::Path::new("t.bt"), Target::LinuxX64).unwrap();
            let want = part.split([':', '\n']).nth(1).unwrap().trim();
            for (count, wide) in [(24, false), (16, false), (16, true)] {
                let shared = m.funcs.iter().filter(|f| !f.name.starts_with("__")).cloned().map(|mut f| {
                    run(&mut f, &registers[..count], wide);
                    f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(i, Inst::Race(..))).count()
                });
                assert_eq!(format!("{} shared", shared.sum::<usize>()), want, "{count} registers: {part}");
            }
        }
    }

    /// On all cores the loops count their steps. The inner ones still run for several trips at once.
    #[test]
    fn loops_on_all_cores_are_shared_too() {
        crate::opt::set_level(3);
        let programs: Vec<&str> = include_str!("../tests/cores.txt").split("//// ").filter(|p| p.starts_with("lanes_")).collect();
        assert_eq!(programs.len(), 4);
        for parts in [0, crate::hypo::Parts::DEEP] {
            crate::opt::set_hypo(crate::hypo::Parts(parts | crate::hypo::Parts::SIMD | crate::hypo::Parts::THREADS));
            for part in &programs {
                let m = compile(part.split_once('\n').unwrap().1, std::path::Path::new("t.bt"), Target::LinuxX64).unwrap();
                let mut slices: Vec<Func> = m.funcs.iter().filter(|f| f.name.ends_with("$slice")).cloned().collect();
                assert_eq!(slices.len(), 1, "{part}");
                run(&mut slices[0], &(0..24).collect::<Vec<u8>>(), false);
                assert!(slices[0].blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i, Inst::Race(..))), "{parts}: {part}");
            }
        }
    }
}
