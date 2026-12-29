//! Hyper-O, part 1: what a function already knows about its lists and numbers. A length or an address of elements
//! that is still in a register is not loaded again, and an index that passed its range check is not checked again.
//! After `x % 2 == 0`, `x / 2` is a shift: the correction that rounds towards zero would add nothing.
//!
//! `Known` is what is sure at one point of the function, on every way there. A call, or a store that may
//! change more than an element, makes it forget what is in memory. Only a range check proves that a register
//! holds a list, so loads of anything else stay as they are.

use crate::hypo_loops::{ELEMENTS, LENGTH, Stops, stops_with};
use crate::ir::*;
use crate::opt3::dominators;
use std::collections::{BTreeMap, BTreeSet};

/// Bigger functions are left alone, and so are those that are not settled after this many rounds.
const FUNC_INSTS: usize = 20_000;
const ROUNDS: usize = 20;

/// Registers are named by the one they are a copy of, if there is one.
#[derive(Clone, PartialEq, Default)]
struct Known {
    copies: BTreeMap<V, V>,
    /// List and offset, and the register with what is there.
    fields: BTreeMap<(V, i64), V>,
    lists: BTreeSet<V>,
    /// List and index: the index is in range.
    checked: BTreeSet<(V, Op)>,
    /// Eight times this.
    scaled: BTreeMap<V, V>,
    /// Address of an element in range, and its size.
    elements: BTreeMap<V, u8>,
    /// The lowest bits of another register, and how many.
    low_bits: BTreeMap<V, (V, u32)>,
    /// How many of the lowest bits are zero.
    multiples: BTreeMap<V, u32>,
}

impl Known {
    fn name(&self, v: V) -> V {
        *self.copies.get(&v).unwrap_or(&v)
    }

    fn name_op(&self, op: Op) -> Op {
        match op {
            Op::V(v) => Op::V(self.name(v)),
            c => c,
        }
    }

    fn overwrite(&mut self, d: V) {
        self.copies.retain(|v, of| *v != d && *of != d);
        self.fields.retain(|(list, _), v| *list != d && *v != d);
        self.lists.remove(&d);
        self.checked.retain(|(list, index)| *list != d && *index != Op::V(d));
        self.scaled.retain(|v, of| *v != d && *of != d);
        self.elements.remove(&d);
        self.low_bits.retain(|v, (of, _)| *v != d && *of != d);
        self.multiples.remove(&d);
    }

    fn forget_memory(&mut self) {
        self.fields.clear();
        self.lists.clear();
        self.checked.clear();
        self.elements.clear();
    }

    /// The size of the element whose address is `a + b`.
    fn element(&self, a: Op, b: Op) -> Option<u8> {
        [(a, b), (b, a)].into_iter().find_map(|(data, offset)| {
            let (Op::V(data), Op::V(offset)) = (self.name_op(data), self.name_op(offset)) else { return None };
            let list = self.fields.iter().find(|((_, field), v)| *field == ELEMENTS && **v == data)?.0.0;
            let in_range = |index: V| self.lists.contains(&list) && self.checked.contains(&(list, Op::V(index)));
            match self.scaled.get(&offset) {
                Some(index) if in_range(*index) => Some(8),
                _ => in_range(offset).then_some(1),
            }
        })
    }

    /// Goes past one instruction. Gives the register that already holds what it would load.
    fn pass(&mut self, inst: &Inst) -> Option<V> {
        match *inst {
            Inst::Mov(d, Op::V(from)) => {
                let from = self.name(from);
                if from != d {
                    self.overwrite(d);
                    self.copies.insert(d, from);
                }
            }
            Inst::Load(d, Op::V(list), offset @ (LENGTH | ELEMENTS), 8) => {
                let list = self.name(list);
                if let Some(&held) = self.fields.get(&(list, offset)).filter(|_| self.lists.contains(&list)) {
                    if held != d {
                        self.overwrite(d);
                        self.copies.insert(d, held);
                    }
                    return Some(held);
                }
                self.overwrite(d);
                if list != d {
                    self.fields.insert((list, offset), d);
                }
            }
            Inst::Bin(BinK::Shl, d, Op::V(index), Op::C(3)) => {
                let index = self.name(index);
                self.overwrite(d);
                if index != d {
                    self.scaled.insert(d, index);
                }
            }
            Inst::Bin(BinK::And, d, Op::V(of), Op::C(mask)) if mask > 0 && mask & mask.wrapping_add(1) == 0 => {
                let of = self.name(of);
                self.overwrite(d);
                if of != d {
                    self.low_bits.insert(d, (of, mask.count_ones()));
                }
            }
            Inst::Bin(BinK::Add, d, a, b) => {
                let size = self.element(a, b);
                self.overwrite(d);
                if let Some(size) = size {
                    self.elements.insert(d, size);
                }
            }
            Inst::Store(Op::V(to), 0, _, size) if self.elements.get(&self.name(to)) == Some(&size) => {}
            Inst::Mov(d, _) | Inst::Bin(_, d, ..) | Inst::Un(_, d, _) | Inst::Load(d, ..) => self.overwrite(d),
            _ => {
                if let Some(d) = inst.def() {
                    self.overwrite(d);
                }
                self.forget_memory();
            }
        }
        None
    }

    /// The list and index of the range check that block `b` ends in, and where it goes on.
    fn check(&self, stops: &Stops, f: &Func, b: usize) -> Option<(V, Op, usize)> {
        let Block { insts, term: Term::Br(Op::V(ok), good, bad) } = &f.blocks[b] else { return None };
        let Some(Inst::Bin(BinK::ULt, d, index, Op::V(length))) = insts.last() else { return None };
        if d != ok || *index == Op::V(*d) || length == d || good == bad || !stops_with(f, *bad, stops.index) {
            return None;
        }
        let length = self.name(*length);
        let list = self.fields.iter().find(|((_, field), v)| *field == LENGTH && **v == length)?.0.0;
        Some((list, self.name_op(*index), *good))
    }

    /// What going from block `from` to block `to` proves.
    fn enter(&mut self, stops: &Stops, f: &Func, from: usize, to: usize) {
        if let Some((list, index, good)) = self.check(stops, f, from)
            && good == to
        {
            self.lists.insert(list);
            self.checked.insert((list, index));
        }
        let Block { insts, term: Term::Br(Op::V(test), yes, no) } = &f.blocks[from] else { return };
        let (bits, zero) = match insts.last() {
            Some(Inst::Bin(BinK::Eq, d, Op::V(bits), Op::C(0))) if d == test => (*bits, *yes),
            Some(Inst::Bin(BinK::Ne, d, Op::V(bits), Op::C(0))) if d == test => (*bits, *no),
            _ => (*test, *no),
        };
        if yes != no
            && zero == to
            && let Some(&(of, count)) = self.low_bits.get(&self.name(bits))
        {
            self.multiples.insert(of, count);
        }
    }

    /// Keeps what `other` knows too.
    fn meet(&mut self, other: &Known) {
        self.copies.retain(|k, v| other.copies.get(k) == Some(v));
        self.fields.retain(|k, v| other.fields.get(k) == Some(v));
        self.lists.retain(|k| other.lists.contains(k));
        self.checked.retain(|k| other.checked.contains(k));
        self.scaled.retain(|k, v| other.scaled.get(k) == Some(v));
        self.elements.retain(|k, v| other.elements.get(k) == Some(v));
        self.low_bits.retain(|k, v| other.low_bits.get(k) == Some(v));
        self.multiples.retain(|k, v| other.multiples.get(k) == Some(v));
    }
}

pub fn run(m: &mut Module) {
    let stops = Stops::of(m);
    for f in &mut m.funcs {
        known_lists(&stops, f);
    }
}

fn known_lists(stops: &Stops, f: &mut Func) {
    let size: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
    let divides = |b: &Block| (0..b.insts.len()).any(|i| rounded(&b.insts, i).is_some());
    if size > FUNC_INSTS || !(0..f.blocks.len()).any(|b| stops_with(f, b, stops.index) || divides(&f.blocks[b])) {
        return;
    }
    let (order, _, preds) = dominators(f);
    let mut before: Vec<Option<Known>> = vec![None; f.blocks.len()];
    let mut after = before.clone();
    // A block that was not reached yet does not count: what holds in front of a loop is taken to hold in
    // it, until the end of the loop says otherwise.
    let settled = (0..ROUNDS).any(|_| {
        let mut changed = false;
        for &b in &order {
            let mut now = (b == 0).then(Known::default);
            for &p in &preds[b] {
                let Some(mut from) = after[p].clone() else { continue };
                from.enter(stops, f, p, b);
                match &mut now {
                    Some(now) => now.meet(&from),
                    None => now = Some(from),
                }
            }
            if now == before[b] {
                continue;
            }
            changed = true;
            before[b] = now.clone();
            if let Some(now) = &mut now {
                f.blocks[b].insts.iter().for_each(|i| {
                    now.pass(i);
                });
            }
            after[b] = now;
        }
        !changed
    });
    if !settled {
        return;
    }
    for b in 0..f.blocks.len() {
        let Some(mut now) = before[b].take() else { continue };
        for i in 0..f.blocks[b].insts.len() {
            let insts = &mut f.blocks[b].insts;
            if let Some((d, x, by)) = rounded(insts, i)
                && now.multiples.get(&now.name(x)).is_some_and(|zeros| *zeros >= by)
            {
                insts[i] = Inst::Bin(BinK::Sar, d, Op::V(x), Op::C(by as i64));
            }
            if let Some(held) = now.pass(&insts[i])
                && let Inst::Load(d, ..) = insts[i]
            {
                insts[i] = Inst::Mov(d, Op::V(held));
            }
        }
        if let Some((list, index, good)) = now.check(stops, f, b)
            && now.lists.contains(&list)
            && now.checked.contains(&(list, index))
        {
            f.blocks[b].term = Term::Jmp(good);
        }
    }
}

/// Whether instruction `i` is the end of `d = x / 2^by`, which adds `2^by - 1` to a negative `x` first.
fn rounded(insts: &[Inst], i: usize) -> Option<(V, V, u32)> {
    let [.., Inst::Bin(BinK::Sar, sign, Op::V(x), Op::C(63)), Inst::Bin(BinK::Shr, extra, Op::V(s), Op::C(left)), Inst::Bin(BinK::Add, sum, a, b), Inst::Bin(BinK::Sar, d, Op::V(t), Op::C(by))] =
        &insts[..=i]
    else {
        return None;
    };
    let adds = (*a, *b) == (Op::V(*x), Op::V(*extra)) || (*b, *a) == (Op::V(*x), Op::V(*extra));
    (s == sign && t == sum && adds && left + by == 64 && ![sign, extra, sum].contains(&x)).then_some((*d, *x, *by as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAIL: usize = 9;

    /// `list[index]` is read twice, with `between` in the middle: the loads and range checks that are left.
    fn left(between: Vec<Inst>) -> (usize, usize) {
        let read = |r: V, next: usize| {
            let check = vec![Inst::Load(r, Op::V(0), LENGTH, 8), Inst::Bin(BinK::ULt, r + 1, Op::V(1), Op::V(r))];
            let element = vec![
                Inst::Load(r + 2, Op::V(0), ELEMENTS, 8),
                Inst::Bin(BinK::Shl, r + 3, Op::V(1), Op::C(3)),
                Inst::Bin(BinK::Add, r + 4, Op::V(r + 2), Op::V(r + 3)),
            ];
            [Block { insts: check, term: Term::Br(Op::V(r + 1), next, 4) }, Block { insts: element, term: Term::Jmp(next + 1) }]
        };
        let [a, mut b] = read(10, 1);
        let [c, mut d] = read(20, 3);
        b.insts.extend(between);
        d.term = Term::Ret(Op::V(24));
        let stop = Block { insts: vec![Inst::Call(None, FAIL, vec![])], term: Term::Trap };
        let mut f = Func { name: "f".into(), params: 3, nvregs: 40, blocks: vec![a, b, c, d, stop] };
        known_lists(&Stops { index: Some(FAIL), other: None }, &mut f);
        let loads = f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(i, Inst::Load(..))).count();
        (loads, f.blocks.iter().filter(|b| matches!(b.term, Term::Br(..))).count())
    }

    #[test]
    fn a_list_is_read_once_until_something_may_change_it() {
        assert_eq!(left(vec![]), (2, 1));
        // An element of the list itself.
        assert_eq!(left(vec![Inst::Store(Op::V(14), 0, Op::C(5), 8)]), (2, 1));
        // Another index: the list is as it was, the check is needed.
        assert_eq!(left(vec![Inst::Mov(1, Op::V(2))]), (2, 2));
        assert_eq!(left(vec![Inst::Bin(BinK::Add, 1, Op::V(1), Op::C(1))]), (2, 2));
        // Another list, a call, the length itself, and addresses that nothing is known about.
        assert_eq!(left(vec![Inst::Mov(0, Op::V(2))]), (4, 2));
        assert_eq!(left(vec![Inst::Call(None, 3, vec![Op::V(0)])]), (4, 2));
        assert_eq!(left(vec![Inst::Store(Op::V(0), LENGTH, Op::C(5), 8)]), (4, 2));
        assert_eq!(left(vec![Inst::Store(Op::V(2), 0, Op::C(5), 8)]), (4, 2));
        assert_eq!(left(vec![Inst::Store(Op::V(14), 8, Op::C(5), 8)]), (4, 2));
        // The register with the length is used for something else.
        assert_eq!(left(vec![Inst::Mov(10, Op::C(1))]), (3, 1));
    }

    /// `x & mask` picks a block, and that block starts with `between` and divides `x` by 4: what is left to do.
    fn division(mask: i64, test: BinK, zero_goes_on: bool, between: Vec<Inst>) -> usize {
        let first = vec![Inst::Bin(BinK::And, 5, Op::V(0), Op::C(mask)), Inst::Bin(test, 6, Op::V(5), Op::C(0))];
        let mut then = between;
        then.extend([
            Inst::Bin(BinK::Sar, 7, Op::V(0), Op::C(63)),
            Inst::Bin(BinK::Shr, 8, Op::V(7), Op::C(62)),
            Inst::Bin(BinK::Add, 9, Op::V(0), Op::V(8)),
            Inst::Bin(BinK::Sar, 10, Op::V(9), Op::C(2)),
        ]);
        let (yes, no) = if zero_goes_on { (1, 2) } else { (2, 1) };
        let blocks = vec![
            Block { insts: first, term: Term::Br(Op::V(6), yes, no) },
            Block { insts: then, term: Term::Ret(Op::V(10)) },
            Block { insts: vec![], term: Term::Ret(Op::C(0)) },
        ];
        let mut f = Func { name: "f".into(), params: 2, nvregs: 12, blocks };
        known_lists(&Stops { index: None, other: None }, &mut f);
        f.blocks[1].insts.iter().filter(|i| matches!(i, Inst::Bin(BinK::Sar, 10, Op::V(9), _))).count()
    }

    #[test]
    fn only_a_multiple_is_divided_by_a_shift() {
        assert_eq!(division(3, BinK::Eq, true, vec![]), 0);
        assert_eq!(division(7, BinK::Eq, true, vec![]), 0);
        assert_eq!(division(i64::MAX, BinK::Eq, true, vec![]), 0);
        assert_eq!(division(3, BinK::Ne, false, vec![]), 0);
        // Even is not enough for 4, and 5 is not a row of bits.
        assert_eq!(division(1, BinK::Eq, true, vec![]), 1);
        assert_eq!(division(5, BinK::Eq, true, vec![]), 1);
        // The way for all other numbers.
        assert_eq!(division(3, BinK::Eq, false, vec![]), 1);
        assert_eq!(division(3, BinK::Ne, true, vec![]), 1);
        assert_eq!(division(3, BinK::Eq, true, vec![Inst::Bin(BinK::Add, 0, Op::V(0), Op::C(1))]), 1);
    }
}
