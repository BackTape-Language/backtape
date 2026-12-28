//! Hyper-O, part 1: loops over lists. None of this may change a result, a stop message, or the line a
//! stop message names. Every limit counts instructions, never time, so a build is the same everywhere.
//!
//! `guard_loops` gives a loop a second, faster copy without its range checks and without the loads of the
//! list's length and address. A test in front of the loop picks the copy: when every index is sure to be
//! in range, the fast one, and otherwise the loop as it was, which stops at the same trip as before.

use crate::ir::*;
use crate::opt3::{dominates, dominators, natural_loops};

/// Bigger loops are left alone: what is saved in front of the work no longer shows.
const LOOP_INSTS: usize = 200;
/// How much the fast copies may add to one function.
const ADDED_INSTS: usize = 2000;

/// Where a list keeps its length and the address of its elements.
pub const LENGTH: i64 = 8;
pub const ELEMENTS: i64 = 24;

pub fn run(m: &mut Module) {
    let stops = Stops::of(m);
    for f in &mut m.funcs {
        guard_loops(&stops, f);
    }
}

/// The functions that end a program with a message. A program cannot define names like these, so a call
/// of `index` proves that the check in front of it was written by the compiler, for a list or a text.
pub struct Stops {
    pub index: Option<usize>,
    pub other: Option<usize>,
}

impl Stops {
    pub fn of(m: &Module) -> Stops {
        let named = |name: &str| m.funcs.iter().position(|f| f.name == name);
        Stops { index: named("__fail_index"), other: named("__fail") }
    }
}

/// Block and position in it.
type At = (usize, usize);

/// What a value is, seen from one trip of the loop.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Root {
    Const(i64),
    /// Not written in the loop.
    Steady(V),
    /// The counter, before it goes up at the end of the trip.
    Counter,
    /// Written once in the loop, and already written on this trip.
    Local(V),
}

struct Loop {
    header: usize,
    body: Vec<bool>,
    idom: Vec<usize>,
    /// For each register, how often the loop writes it, and where it does last.
    writes: Vec<(u32, At)>,
    counter: V,
    /// Where the counter goes up.
    bump: At,
}

impl Loop {
    fn before(&self, a: At, b: At) -> bool {
        if a.0 == b.0 { a.1 < b.1 } else { dominates(&self.idom, a.0, b.0) }
    }

    /// What `op` is when it is read at `at`; `None` when that is not certain.
    fn root(&self, f: &Func, op: Op, mut at: At) -> Option<Root> {
        let mut v = match op {
            Op::C(c) => return Some(Root::Const(c)),
            Op::V(v) => v,
        };
        loop {
            let (count, place) = self.writes[v as usize];
            if v == self.counter {
                // The bump is in the last block of a trip, so everything else in the loop is before it.
                return (at.0 != self.bump.0 || at.1 <= self.bump.1).then_some(Root::Counter);
            }
            match count {
                0 => return Some(Root::Steady(v)),
                1 if self.before(place, at) => {}
                _ => return None,
            }
            match f.blocks[place.0].insts[place.1] {
                Inst::Mov(_, Op::C(c)) => return Some(Root::Const(c)),
                Inst::Mov(_, Op::V(from)) => (v, at) = (from, place),
                _ => return Some(Root::Local(v)),
            }
        }
    }

    /// The instruction behind a register that is written once on each trip.
    fn made<'a>(&self, f: &'a Func, op: Op, at: At) -> Option<(&'a Inst, At)> {
        let Some(Root::Local(v)) = self.root(f, op, at) else { return None };
        let place = self.writes[v as usize].1;
        Some((&f.blocks[place.0].insts[place.1], place))
    }

    /// The list whose length (or address of elements) `op` is.
    fn field(&self, f: &Func, op: Op, at: At, offset: i64) -> Option<Root> {
        match self.made(f, op, at)? {
            (Inst::Load(_, list, o, 8), place) if *o == offset => self.root(f, *list, place),
            _ => None,
        }
    }
}

/// `if index <u length { good } else { stop }`
struct Check {
    block: usize,
    good: usize,
    index: Root,
    list: Root,
}

/// One list, by whatever registers hold it. That they do hold the same one is tested in front of the
/// loop, so finding them by name only has to be a good guess.
struct List {
    names: Vec<V>,
    guess: V,
    length: Option<V>,
    elements: Option<V>,
}

/// Follows copies through registers that are written once in the whole function.
fn guess(f: &Func, once: &[Option<At>], mut v: V) -> V {
    for _ in 0..32 {
        match once[v as usize].map(|(b, i)| &f.blocks[b].insts[i]) {
            Some(Inst::Mov(_, Op::V(from))) => v = *from,
            _ => break,
        }
    }
    v
}

fn guard_loops(stops: &Stops, f: &mut Func) {
    let mut left = ADDED_INSTS;
    // Loops already looked at, by their first block; both copies of a loop count as looked at.
    let mut done = std::collections::HashSet::new();
    'search: loop {
        let (order, idom, preds) = dominators(f);
        let loops = natural_loops(f, &order, &idom, &preds);
        for (header, body) in &loops {
            let inner = !loops.iter().any(|l| l.0 != *header && body[l.0]);
            if !done.insert(*header) || !inner {
                continue;
            }
            let size: usize = (0..f.blocks.len()).filter(|b| body[*b]).map(|b| f.blocks[b].insts.len()).sum();
            if size > LOOP_INSTS || size > left {
                continue;
            }
            if let Some(fast) = guard(stops, f, *header, body, &idom, &preds) {
                left -= size;
                done.insert(fast);
                continue 'search;
            }
        }
        return;
    }
}

/// Adds the fast copy of one loop, if it has something to gain; gives the copy's first block.
fn guard(stops: &Stops, f: &mut Func, header: usize, body: &[bool], idom: &[usize], preds: &[Vec<usize>]) -> Option<usize> {
    let members: Vec<usize> = (0..f.blocks.len()).filter(|b| body[*b]).collect();
    if members.iter().any(|&b| f.blocks[b].insts.iter().any(Inst::is_call)) {
        return None;
    }
    let mut latches = preds[header].iter().copied().filter(|p| body[*p]);
    let latch = latches.next()?;
    if latches.next().is_some() {
        return None;
    }
    let mut writes = vec![(0u32, (0, 0)); f.nvregs as usize];
    for &b in &members {
        for (i, inst) in f.blocks[b].insts.iter().enumerate() {
            if let Some(d) = inst.def() {
                writes[d as usize] = (writes[d as usize].0 + 1, (b, i));
            }
        }
    }

    // The loop's own test: `counter < limit` or `counter <= limit`.
    let Term::Br(Op::V(test), stay, leave) = f.blocks[header].term else { return None };
    if !body[stay] || body[leave] || writes[test as usize].0 != 1 || writes[test as usize].1.0 != header {
        return None;
    }
    let test_at = writes[test as usize].1;
    let Inst::Bin(kind @ (BinK::Lt | BinK::Le), _, Op::V(mut counter), limit) = f.blocks[header].insts[test_at.1] else { return None };
    while let (1, at) = writes[counter as usize]
        && at.0 == header
        && at.1 < test_at.1
        && let Inst::Mov(_, Op::V(from)) = f.blocks[header].insts[at.1]
    {
        counter = from;
    }
    let (1, bump) = writes[counter as usize] else { return None };
    if bump.0 != latch || latch == header {
        return None;
    }
    let lp = Loop { header, body: body.to_vec(), idom: idom.to_vec(), writes, counter, bump };
    let step = step(f, &lp)?;

    let checks: Vec<Check> = members.iter().filter_map(|&b| check(stops, f, &lp, preds, b)).collect();
    // Each register that holds a list whose length or elements the loop loads.
    let mut once: Vec<Option<At>> = vec![None; f.nvregs as usize];
    let mut seen = vec![false; f.nvregs as usize];
    seen[..f.params as usize].fill(true);
    for (b, block) in f.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            if let Some(d) = inst.def() {
                once[d as usize] = (!std::mem::replace(&mut seen[d as usize], true)).then_some((b, i));
            }
        }
    }
    let stores = members.iter().any(|&b| f.blocks[b].insts.iter().any(|i| matches!(i, Inst::Store(..))));
    let mut lists: Vec<List> = Vec::new();
    for c in &checks {
        if let Root::Steady(v) = c.list {
            add_name(&mut lists, v, guess(f, &once, v));
        }
    }
    for &b in &members {
        for (i, inst) in f.blocks[b].insts.iter().enumerate() {
            if let Inst::Load(_, list, LENGTH | ELEMENTS, 8) = *inst
                && let Some(Root::Steady(v)) = lp.root(f, list, (b, i))
            {
                let g = guess(f, &once, v);
                // With a store in the loop, only what a range check shows to be a list will do.
                if !stores || lists.iter().any(|l| l.guess == g) {
                    add_name(&mut lists, v, g);
                }
            }
        }
    }
    if lists.is_empty() || !only_elements_are_stored(f, &lp, &checks, &lists) {
        return None;
    }

    // Either a value from before the loop, or the length of one of the lists.
    let (limit, limit_list) = match lp.root(f, limit, test_at)? {
        Root::Const(c) => (Op::C(c), None),
        Root::Steady(v) => (Op::V(v), None),
        Root::Local(_) => {
            let Some(Root::Steady(v)) = lp.field(f, limit, test_at, LENGTH) else { return None };
            (Op::V(v), Some(lists.iter().position(|l| l.names.contains(&v))?))
        }
        Root::Counter => return None,
    };
    let list_of = |lists: &[List], c: &Check| match c.list {
        Root::Steady(v) if c.index == Root::Counter => lists.iter().position(|l| l.names.contains(&v)),
        _ => None,
    };
    let wanted = checks.iter().any(|c| list_of(&lists, c).is_some());

    // The test in front. First what the loop itself does first: its own test.
    let mut front = Front { base: f.blocks.len(), next: f.nvregs, blocks: vec![Block { insts: Vec::new(), term: Term::Jmp(header) }] };
    let limit = match limit_list {
        Some(n) => {
            let length = front.load(lists[n].names[0], LENGTH);
            lists[n].length = Some(length);
            Op::V(length)
        }
        None => limit,
    };
    front.need(kind, Op::V(counter), limit, header);
    // Then what needs no memory: every name of a list holds the same one, and the counter starts in range
    // and only goes up, without wrapping.
    for l in &lists {
        for &other in &l.names[1..] {
            front.need(BinK::Eq, Op::V(l.names[0]), Op::V(other), header);
        }
    }
    if wanted {
        front.need(BinK::Le, Op::C(0), step, header);
        front.need(BinK::Le, Op::C(0), Op::V(counter), header);
        let room = front.bin(BinK::Sub, Op::C(i64::MAX), step);
        front.need(BinK::Le, limit, room, header);
    }
    // Then the loads, in the order of the first trip and only as far as it is sure to get: a list that
    // may be missing is looked at only where the program has made sure that it is there.
    let in_range = if kind == BinK::Lt { BinK::Le } else { BinK::Lt };
    let mut inside: Vec<bool> = (0..lists.len()).map(|n| limit_list == Some(n) && kind == BinK::Lt).collect();
    for seen in first_trip(stops, f, &lp, stay, &checks) {
        match seen {
            Seen::Load(v, offset) => {
                let Some(l) = lists.iter_mut().find(|l| l.names.contains(&v)) else { continue };
                let known = if offset == LENGTH { &mut l.length } else { &mut l.elements };
                if known.is_none() {
                    *known = Some(front.load(v, offset));
                }
            }
            Seen::Check(n) => {
                let Some(n) = list_of(&lists, &checks[n]) else { continue };
                if !inside[n] {
                    let Some(length) = lists[n].length else { break };
                    front.need(in_range, limit, Op::V(length), header);
                    inside[n] = true;
                }
            }
        }
    }
    // A check further on, of a list whose length is known by now, can go as well.
    for c in &checks {
        if let Some(n) = list_of(&lists, c)
            && !inside[n]
            && let Some(length) = lists[n].length
        {
            front.need(in_range, limit, Op::V(length), header);
            inside[n] = true;
        }
    }
    // A list whose length was looked at is there, so where its elements are can be looked at as well.
    for l in lists.iter_mut().filter(|l| l.length.is_some() && l.elements.is_none()) {
        l.elements = Some(front.load(l.names[0], ELEMENTS));
    }
    let gone: Vec<&Check> = checks.iter().filter(|c| list_of(&lists, c).is_some_and(|n| inside[n])).collect();
    if gone.is_empty() && lists.iter().all(|l| l.length.is_none() && l.elements.is_none()) {
        return None;
    }

    // The fast copy: loads become the values from in front, and the checks that cannot fail go.
    let start = front.base + front.blocks.len();
    let at = |b: usize| start + members.iter().position(|m| *m == b).unwrap();
    // What only the loop uses gets registers of its own in the copy. Otherwise a value that the copy no
    // longer needs would be kept, because the loop as it was still reads it.
    let mut own: Vec<Option<V>> = vec![None; f.nvregs as usize];
    let outside = used_outside(f, body);
    for v in 0..f.nvregs as usize {
        if lp.writes[v].0 > 0 && !outside[v] {
            own[v] = Some(front.reg());
        }
    }
    let rename = |op: &mut Op| {
        if let Op::V(v) = op {
            *v = own.get(*v as usize).copied().flatten().unwrap_or(*v);
        }
    };
    let mut copies: Vec<Block> = Vec::new();
    for &b in &members {
        let mut block = f.blocks[b].clone();
        for (i, inst) in block.insts.iter_mut().enumerate() {
            if let Inst::Load(d, list, offset @ (LENGTH | ELEMENTS), 8) = *inst
                && let Some(Root::Steady(v)) = lp.root(f, list, (b, i))
                && let Some(l) = lists.iter().find(|l| l.names.contains(&v))
                && let Some(value) = if offset == LENGTH { l.length } else { l.elements }
            {
                *inst = Inst::Mov(d, Op::V(value));
            }
            inst.each_use(&mut |op| rename(op));
            if let Some(d) = inst.def() {
                inst.set_def(own[d as usize].unwrap_or(d));
            }
        }
        block.term.each_use(&mut |op| rename(op));
        if let Some(c) = gone.iter().find(|c| c.block == b) {
            block.term = Term::Jmp(c.good);
        }
        block.term.each_target(&mut |t| {
            if body[*t] {
                *t = at(*t);
            }
        });
        copies.push(block);
    }
    let fast = at(header);
    front.blocks.last_mut().unwrap().term = Term::Jmp(fast);
    for b in (0..front.base).filter(|b| !body[*b]) {
        f.blocks[b].term.each_target(&mut |t| {
            if *t == header {
                *t = front.base;
            }
        });
    }
    f.nvregs = front.next;
    f.blocks.extend(front.blocks);
    f.blocks.extend(copies);
    Some(fast)
}

/// The blocks in front of the loop. Each needed fact that fails goes to the loop as it was.
struct Front {
    /// The number the first of these blocks will have.
    base: usize,
    next: V,
    blocks: Vec<Block>,
}

impl Front {
    fn reg(&mut self) -> V {
        self.next += 1;
        self.next - 1
    }

    fn emit(&mut self, inst: Inst) {
        self.blocks.last_mut().unwrap().insts.push(inst);
    }

    fn bin(&mut self, k: BinK, a: Op, b: Op) -> Op {
        let d = self.reg();
        self.emit(Inst::Bin(k, d, a, b));
        Op::V(d)
    }

    fn load(&mut self, list: V, offset: i64) -> V {
        let d = self.reg();
        self.emit(Inst::Load(d, Op::V(list), offset, 8));
        d
    }

    fn need(&mut self, k: BinK, a: Op, b: Op, otherwise: usize) {
        let ok = self.bin(k, a, b);
        let next = self.base + self.blocks.len();
        self.blocks.last_mut().unwrap().term = Term::Br(ok, next, otherwise);
        self.blocks.push(Block { insts: Vec::new(), term: Term::Trap });
    }
}

/// The register behind a list, added to the list it seems to be.
fn add_name(lists: &mut Vec<List>, v: V, guess: V) {
    match lists.iter_mut().find(|l| l.guess == guess) {
        Some(l) if l.names.contains(&v) => {}
        Some(l) => l.names.push(v),
        None => lists.push(List { names: vec![v], guess, length: None, elements: None }),
    }
}

/// The registers that something outside the loop reads or writes, and the function's parameters.
fn used_outside(f: &mut Func, body: &[bool]) -> Vec<bool> {
    let mut used = vec![false; f.nvregs as usize];
    used[..f.params as usize].fill(true);
    for (_, block) in f.blocks.iter_mut().enumerate().filter(|(b, _)| !body[*b]) {
        let mut read = |op: &mut Op| {
            if let Op::V(v) = op {
                used[*v as usize] = true;
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut read));
        block.term.each_use(&mut read);
        for d in block.insts.iter().filter_map(Inst::def) {
            used[d as usize] = true;
        }
    }
    used
}

/// How much the counter goes up by on every trip.
fn step(f: &Func, lp: &Loop) -> Option<Op> {
    let (mut inst, mut at) = (&f.blocks[lp.bump.0].insts[lp.bump.1], lp.bump);
    if let Inst::Mov(_, from) = *inst {
        (inst, at) = lp.made(f, from, at)?;
    }
    let Inst::Bin(BinK::Add, _, a, b) = *inst else { return None };
    let step = match (lp.root(f, a, at)?, lp.root(f, b, at)?) {
        (Root::Counter, s) | (s, Root::Counter) => s,
        _ => return None,
    };
    match step {
        Root::Const(c) => Some(Op::C(c)),
        Root::Steady(v) => Some(Op::V(v)),
        _ => None,
    }
}

/// Whether block `t` only ends the program, with a message of the function `with`.
pub fn stops_with(f: &Func, t: usize, with: Option<usize>) -> bool {
    matches!(f.blocks[t].term, Term::Trap) && f.blocks[t].insts.iter().any(|i| matches!(i, Inst::Call(_, g, _) if Some(*g) == with))
}

/// The range check a block ends in, if it does.
fn check(stops: &Stops, f: &Func, lp: &Loop, preds: &[Vec<usize>], block: usize) -> Option<Check> {
    let Term::Br(ok, good, bad) = f.blocks[block].term else { return None };
    if !lp.body[good] || good == lp.header || preds[good].len() != 1 || !stops_with(f, bad, stops.index) {
        return None;
    }
    let (Inst::Bin(BinK::ULt, _, index, length), at) = lp.made(f, ok, (block, f.blocks[block].insts.len()))? else { return None };
    Some(Check { block, good, index: lp.root(f, *index, at)?, list: lp.field(f, *length, at, LENGTH)? })
}

/// Whether every store of the loop puts an element into a list, at an index that a check of that list has
/// just passed. The elements of a list never share memory with the length or address of any list, so
/// such stores leave both as they are.
fn only_elements_are_stored(f: &Func, lp: &Loop, checks: &[Check], lists: &[List]) -> bool {
    let same = |a: Root, b: Root| match (a, b) {
        (Root::Steady(x), Root::Steady(y)) => lists.iter().any(|l| l.names.contains(&x) && l.names.contains(&y)),
        _ => a == b,
    };
    let element = |to: Op, size: u8, at: At| -> Option<(Root, Root)> {
        let (Inst::Bin(BinK::Add, _, a, b), at) = lp.made(f, to, at)? else { return None };
        [(*a, *b), (*b, *a)].into_iter().find_map(|(data, offset)| {
            let list = lp.field(f, data, at, ELEMENTS)?;
            let index = match (size, lp.made(f, offset, at)) {
                (1, _) => lp.root(f, offset, at)?,
                (8, Some((Inst::Bin(BinK::Shl, _, index, Op::C(3)), at))) => lp.root(f, *index, at)?,
                _ => return None,
            };
            Some((list, index))
        })
    };
    (0..lp.body.len()).filter(|b| lp.body[*b]).all(|b| {
        f.blocks[b].insts.iter().enumerate().all(|(i, inst)| {
            let Inst::Store(to, offset, _, size) = *inst else { return true };
            offset == 0
                && element(to, size, (b, i)).is_some_and(|(list, index)| {
                    checks.iter().any(|c| c.index == index && same(c.list, list) && dominates(&lp.idom, c.good, b))
                })
        })
    })
}

/// What the first trip meets on the way it is sure to take.
enum Seen {
    Load(V, i64),
    /// Which of the loop's checks.
    Check(usize),
}

fn first_trip(stops: &Stops, f: &Func, lp: &Loop, stay: usize, checks: &[Check]) -> Vec<Seen> {
    let mut seen = Vec::new();
    let mut b = lp.header;
    loop {
        for (i, inst) in f.blocks[b].insts.iter().enumerate() {
            if let Inst::Load(_, list, offset @ (LENGTH | ELEMENTS), 8) = *inst
                && let Some(Root::Steady(v)) = lp.root(f, list, (b, i))
            {
                seen.push(Seen::Load(v, offset));
            }
        }
        b = if b == lp.header {
            stay
        } else if let Some(n) = checks.iter().position(|c| c.block == b) {
            seen.push(Seen::Check(n));
            checks[n].good
        } else {
            match f.blocks[b].term {
                Term::Jmp(t) => t,
                // Past a check of arithmetic, which says nothing about lists. A test for a missing value
                // compares with `==` or `!=`, and what comes after it must not be done early.
                Term::Br(ok, good, bad)
                    if stops_with(f, bad, stops.other)
                        && matches!(lp.made(f, ok, (b, f.blocks[b].insts.len())), Some((Inst::Bin(BinK::Lt | BinK::Le, ..), _))) =>
                {
                    good
                }
                _ => return seen,
            }
        };
        if !lp.body[b] || b == lp.header {
            return seen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A program's IR at `-O3`, and with part 1 as well.
    fn compiled(source: &str) -> (Module, Module) {
        let build = |parts| {
            crate::opt::set_level(3);
            crate::opt::set_hypo(crate::hypo::Parts(parts));
            crate::compile::compile(source, Path::new("t.bt"), crate::compile::Target::Vm).unwrap()
        };
        (build(0), build(1))
    }

    /// For each innermost loop of `f`: range checks, loads of a length or an address, and instructions.
    fn loops(m: &Module, name: &str) -> Vec<(usize, usize, usize)> {
        let f = m.funcs.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name} in {:?}", m.funcs.iter().map(|f| (&f.name, f.blocks.len())).collect::<Vec<_>>()));
        let (order, idom, preds) = dominators(f);
        let all = natural_loops(f, &order, &idom, &preds);
        all.iter()
            .filter(|(h, body)| !all.iter().any(|l| l.0 != *h && body[l.0]))
            .map(|(_, body)| {
                let insts: Vec<&Inst> = (0..body.len()).filter(|b| body[*b]).flat_map(|b| &f.blocks[b].insts).collect();
                let count = |want: &dyn Fn(&Inst) -> bool| insts.iter().filter(|i| want(i)).count();
                (count(&|i| matches!(i, Inst::Bin(BinK::ULt, ..))), count(&|i| matches!(i, Inst::Load(_, _, LENGTH | ELEMENTS, 8))), insts.len())
            })
            .collect()
    }

    /// A function that calls itself is not copied into its caller, so it can be found by name.
    fn alone(body: &str) -> String {
        format!(
            "fn f(xs: [int], ys: [int], n: int, d: int) -> int {{\nif n > 99 {{ return f(xs, ys, 99, d) }}\n{body}\n}}\n\
             for i in 0..3 {{ print! f([i], [2], i, 1) }}\n"
        )
    }

    #[test]
    fn a_loop_gets_a_fast_copy_without_checks_or_loads() {
        // Whether the loop checks one index of one list twice: `hypo_known` drops the second check and its loads.
        for (body, twice) in [
            ("j := 0\nwhile j < n { xs[j] = j\n j += d }\nj", false),
            ("s := 0\nfor i in 0..n { s += xs[i] }\ns", false),
            ("for i in 0..n { xs[i] = ys[i] }\n0", false),
            ("for i in 0..len(xs) { xs[i] += 1 }\n0", false),
            ("i := 0\nwhile i < len(xs) { xs[i] += 1\n i += 1 }\n0", false),
            ("zs := xs\nfor i in 0..n { zs[i] = xs[i] + 1 }\n0", true),
            ("s := 0\nfor i in 0..n { if xs[i] > 3 { s += xs[i] } }\ns", true),
        ] {
            let (plain, fast) = compiled(&alone(body));
            let (before, after) = (loops(&plain, "f"), loops(&fast, "f"));
            assert_eq!(after.len(), before.len() + 1, "{body}: {before:?} {after:?}");
            assert!(after.iter().any(|l| l.0 == 0 && l.1 == 0), "{body}: {after:?}");
            let kept = if twice { after.iter().any(|l| (l.0, l.1) == (1, 2)) } else { after.contains(&before[0]) };
            assert!(kept, "{body}: the loop as it was is gone: {before:?} {after:?}");
        }
    }

    #[test]
    fn a_loop_that_could_change_a_list_is_left_alone() {
        for body in [
            "for i in 0..n { xs[i] = i\n if i == 5 { xs.push(1) } }\n0",
            "for i in 0..n { xs[i] = i\n poke64(d + i, 0) }\n0",
            "m := d\nfor i in 0..n { xs[i % 3] = m\n m = m * 3 % 7 }\nm",
            "i := 0\nk := d\nwhile i < n { xs[i] = i\n i += k\n k += 1 }\n0",
        ] {
            let (plain, fast) = compiled(&alone(body));
            let (before, after) = (loops(&plain, "f"), loops(&fast, "f"));
            assert!(after.iter().all(|l| l.0 >= before[0].0.min(1)), "{body}: {before:?} {after:?}");
        }
    }

    /// Two registers that seem to hold one list are compared before the fast copy may rely on it.
    #[test]
    fn two_names_of_a_list_are_compared_in_front() {
        let compared = |m: &Module| {
            let f = m.funcs.iter().find(|f| f.name == "f").unwrap();
            f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(i, Inst::Bin(BinK::Eq, _, Op::V(_), Op::V(_)))).count()
        };
        let (plain, fast) = compiled(&alone("zs := xs\nfor i in 0..n { zs[i] = xs[i] + 1 }\n0"));
        assert!(compared(&fast) > compared(&plain));
    }
}
