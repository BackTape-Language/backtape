//! `-O3`: passes that cost more compile time and only pay off in a program that runs a lot. None of
//! them may change a result, a stop message, or the line a stop message names.

use crate::ir::*;

pub fn run(m: &mut Module) {
    for f in &mut m.funcs {
        if crate::opt::deep() {
            // Before `strength`, which hides what a remainder says about its result.
            ranges(f);
            never_negative(f);
        }
        strength(f);
        unroll(f);
        ranges(f);
        licm(f);
    }
}

/// Multiplication by a constant and division by a power of two, as shifts and adds. Every rewrite
/// gives the same value for every input, including the smallest and the largest int.
pub fn strength(f: &mut Func) {
    let mut next = f.nvregs;
    let mut uses = vec![0u32; f.nvregs as usize];
    for block in &mut f.blocks {
        let mut count = |o: &mut Op| {
            if let Op::V(v) = o {
                uses[*v as usize] += 1;
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut count));
        block.term.each_use(&mut count);
    }
    for block in &mut f.blocks {
        let mut out = Vec::with_capacity(block.insts.len());
        let insts = std::mem::take(&mut block.insts);
        for (at, inst) in insts.iter().cloned().enumerate() {
            // `x % 2^k` that only a test against zero reads is zero exactly when the low bits are.
            if let Inst::Bin(BinK::SRem, d, a, Op::C(c)) = inst
                && c > 1
                && (c as u64).is_power_of_two()
                && uses[d as usize] == 1
                && matches!(insts.get(at + 1), Some(Inst::Bin(BinK::Eq | BinK::Ne, _, Op::V(x), Op::C(0))) if *x == d)
            {
                out.push(Inst::Bin(BinK::And, d, a, Op::C(c - 1)));
                continue;
            }
            let reduced = match inst {
                Inst::Bin(k, d, a, Op::C(c)) => reduce(&mut next, &mut out, k, d, a, c),
                _ => false,
            };
            if !reduced {
                out.push(inst);
            }
        }
        block.insts = out;
    }
    f.nvregs = next;
}

/// Pushes the cheaper form of `d = a <k> c` and says so, or leaves `out` alone.
fn reduce(next: &mut u32, out: &mut Vec<Inst>, k: BinK, d: V, a: Op, c: i64) -> bool {
    use BinK::*;
    let mut fresh = || {
        *next += 1;
        *next - 1
    };
    let log = |n: i64| n.trailing_zeros() as i64;
    let power = |n: i64| n > 1 && (n as u64).is_power_of_two();
    let upower = |n: i64| n != 1 && n != 0 && (n as u64).is_power_of_two();
    match k {
        Mul if c == 0 => out.push(Inst::Mov(d, Op::C(0))),
        // 2^k + 1 and 2^k - 1: one shift and one add or subtract. Wrapping, like the multiply.
        Mul if c > 2 && power(c - 1) => {
            let t = fresh();
            out.push(Inst::Bin(Shl, t, a, Op::C(log(c - 1))));
            out.push(Inst::Bin(Add, d, Op::V(t), a));
        }
        Mul if c > 2 && (c as u64 + 1).is_power_of_two() => {
            let t = fresh();
            out.push(Inst::Bin(Shl, t, a, Op::C(log(c.wrapping_add(1)))));
            out.push(Inst::Bin(Sub, d, Op::V(t), a));
        }
        SDiv if c == 1 => out.push(Inst::Mov(d, a)),
        SRem if c == 1 => out.push(Inst::Mov(d, Op::C(0))),
        // A negative number rounds towards zero, so it gets 2^k - 1 added before the shift.
        SDiv | SRem if power(c) => {
            let n = log(c);
            let (sign, bias, sum) = (fresh(), fresh(), fresh());
            out.push(Inst::Bin(Sar, sign, a, Op::C(63)));
            out.push(Inst::Bin(Shr, bias, Op::V(sign), Op::C(64 - n)));
            out.push(Inst::Bin(Add, sum, a, Op::V(bias)));
            if k == SDiv {
                out.push(Inst::Bin(Sar, d, Op::V(sum), Op::C(n)));
            } else {
                let kept = fresh();
                out.push(Inst::Bin(And, kept, Op::V(sum), Op::C(-c)));
                out.push(Inst::Bin(Sub, d, a, Op::V(kept)));
            }
        }
        UDiv if c == 1 => out.push(Inst::Mov(d, a)),
        URem if c == 1 => out.push(Inst::Mov(d, Op::C(0))),
        UDiv if upower(c) => out.push(Inst::Bin(Shr, d, a, Op::C(log(c)))),
        URem if upower(c) => out.push(Inst::Bin(And, d, a, Op::C(c.wrapping_sub(1)))),
        // Any other constant: multiply by a precomputed reciprocal and keep the high half.
        SDiv | SRem if c != 0 && c != 1 && c != -1 => {
            let (m, s) = magic_signed(c);
            let (hi, sum, shifted, sign) = (fresh(), fresh(), fresh(), fresh());
            let q = if k == SDiv { d } else { fresh() };
            out.push(Inst::Bin(MulH, hi, a, Op::C(m)));
            out.push(Inst::Bin(Add, sum, a, Op::V(hi)));
            let from = if s > 0 {
                out.push(Inst::Bin(Sar, shifted, Op::V(sum), Op::C(s as i64)));
                shifted
            } else {
                sum
            };
            out.push(Inst::Bin(Sar, sign, a, Op::C(63)));
            if c > 0 {
                out.push(Inst::Bin(Sub, q, Op::V(from), Op::V(sign)));
            } else {
                let pos = fresh();
                out.push(Inst::Bin(Sub, pos, Op::V(from), Op::V(sign)));
                out.push(Inst::Un(UnK::Neg, q, Op::V(pos)));
            }
            remainder(next, out, k == SRem, d, a, q, c);
        }
        UDiv | URem if c as u64 >= 2 => {
            let (m, s, add) = magic_unsigned(c as u64);
            let q = if k == UDiv { d } else { fresh() };
            let t = fresh();
            out.push(Inst::Bin(UMulH, t, a, Op::C(m as i64)));
            if add {
                let (diff, half, sum) = (fresh(), fresh(), fresh());
                out.push(Inst::Bin(Sub, diff, a, Op::V(t)));
                out.push(Inst::Bin(Shr, half, Op::V(diff), Op::C(1)));
                out.push(Inst::Bin(Add, sum, Op::V(half), Op::V(t)));
                if s > 1 {
                    out.push(Inst::Bin(Shr, q, Op::V(sum), Op::C(s as i64 - 1)));
                } else {
                    out.push(Inst::Mov(q, Op::V(sum)));
                }
            } else if s > 0 {
                out.push(Inst::Bin(Shr, q, Op::V(t), Op::C(s as i64)));
            } else {
                out.push(Inst::Mov(q, Op::V(t)));
            }
            remainder(next, out, k == URem, d, a, q, c);
        }
        _ => return false,
    }
    true
}

/// `d = a - q * c` when the remainder is wanted (`want`); otherwise `q` is already in `d`.
fn remainder(next: &mut u32, out: &mut Vec<Inst>, want: bool, d: V, a: Op, q: V, c: i64) {
    if want {
        let prod = *next;
        *next += 1;
        out.push(Inst::Bin(BinK::Mul, prod, Op::V(q), Op::C(c)));
        out.push(Inst::Bin(BinK::Sub, d, a, Op::V(prod)));
    }
}

/// Multiplier and shift that divide by `d` (`|d| >= 2`, not 1 or -1), after Granlund and Montgomery,
/// "Division by invariant integers using multiplication", figure 5.2. The multiplier is the high
/// word of a 65-bit number minus 2^64, which is why the caller adds the dividend back in.
pub fn magic_signed(d: i64) -> (i64, u32) {
    let ad = d.unsigned_abs() as u128;
    let l = (128 - (ad - 1).leading_zeros()).max(1);
    let m = 1 + (1u128 << (64 + l - 1)) / ad;
    ((m as i128 - (1i128 << 64)) as i64, l - 1)
}

/// Multiplier, shift and whether the add-back form is needed, for unsigned division by `d >= 2`
/// (figure 4.1 of the same paper). The plain form `(n * m) >> (64 + s)` is used whenever a 64-bit
/// multiplier is exact for every 64-bit `n`; otherwise `m` is the low 64 bits of a 65-bit one, `s`
/// is the length of `d` in bits, and the quotient is `(t + ((n - t) >> 1)) >> (s - 1)`.
pub fn magic_unsigned(d: u64) -> (u64, u32, bool) {
    let l = 64 - (d - 1).leading_zeros();
    for s in 0..l.min(64) {
        let num = 1u128 << (64 + s);
        let m = num.div_ceil(d as u128);
        let excess = m * d as u128 - num;
        if m < 1u128 << 64 && excess <= 1u128 << s {
            return (m as u64, s, false);
        }
    }
    let m = ((((1u128 << l) - d as u128) << 64) / d as u128 + 1) as u64;
    (m, l, true)
}

/// Most trips a loop may have to be unrolled, and most instructions in the loop.
const UNROLL_TRIPS: usize = 8;
const UNROLL_INSTS: usize = 12;

/// Replaces a loop that runs a known number of times by that many copies of its body in a row. The
/// count is found by running the loop on the constants known when it starts, so a loop that
/// depends on anything else is left alone. Every check inside stays, in every copy.
pub fn unroll(f: &mut Func) {
    let mut tried = std::collections::HashSet::new();
    'search: loop {
        let (order, idom, preds) = dominators(f);
        for (header, body) in natural_loops(f, &order, &idom, &preds) {
            if !tried.insert(header) {
                continue;
            }
            let size: usize = (0..f.blocks.len()).filter(|b| body[*b]).map(|b| f.blocks[b].insts.len()).sum();
            let outside: Vec<usize> = preds[header].iter().copied().filter(|p| !body[*p]).collect();
            if size > UNROLL_INSTS || outside.len() != 1 {
                continue;
            }
            let Some(trips) = trip_count(f, header, &body, outside[0]) else { continue };
            copy_loop(f, header, &body, trips);
            // The blocks changed, so what was found no longer describes the function.
            continue 'search;
        }
        return;
    }
}

/// How many times the loop's test passes before it fails, by running the loop on known constants.
fn trip_count(f: &Func, header: usize, body: &[bool], before: usize) -> Option<usize> {
    use std::collections::HashMap;
    let mut known: HashMap<V, i64> = HashMap::new();
    let run = |insts: &[Inst], known: &mut HashMap<V, i64>| {
        for inst in insts {
            let value = |o: Op, known: &HashMap<V, i64>| match o {
                Op::C(c) => Some(c),
                Op::V(v) => known.get(&v).copied(),
            };
            let result = match *inst {
                Inst::Mov(_, a) => value(a, known),
                Inst::Bin(k, _, a, b) if inst.is_pure() => value(a, known).zip(value(b, known)).and_then(|(x, y)| k.eval(x, y)),
                Inst::Un(k, _, a) => value(a, known).map(|x| k.eval(x)),
                _ => None,
            };
            if let Some(d) = inst.def() {
                match result {
                    Some(r) => known.insert(d, r),
                    None => known.remove(&d),
                };
            }
        }
    };
    run(&f.blocks[before].insts, &mut known);
    let (mut at, mut trips, mut fuel) = (header, 0usize, 400);
    loop {
        if fuel == 0 {
            return None;
        }
        fuel -= 1;
        run(&f.blocks[at].insts, &mut known);
        let next = match f.blocks[at].term {
            Term::Jmp(t) => t,
            Term::Br(c, yes, no) => {
                let c = match c {
                    Op::C(c) => Some(c),
                    Op::V(v) => known.get(&v).copied(),
                };
                match c {
                    Some(c) => {
                        let t = if c != 0 { yes } else { no };
                        if at == header && !body[t] {
                            return Some(trips);
                        }
                        t
                    }
                    // An unknown test is a check that either stops the program or goes on.
                    None => {
                        let stops = |t: usize| !body[t] && matches!(f.blocks[t].term, Term::Trap);
                        match (stops(yes), stops(no)) {
                            (true, false) if body[no] => no,
                            (false, true) if body[yes] => yes,
                            _ => return None,
                        }
                    }
                }
            }
            _ => return None,
        };
        if !body[next] {
            return None;
        }
        if next == header {
            trips += 1;
            if trips > UNROLL_TRIPS {
                return None;
            }
        }
        at = next;
    }
}

/// `trips + 1` copies of the loop in a row: each copy's way back goes to the next copy, and the
/// last copy's test, which the count says fails, goes out of the loop.
fn copy_loop(f: &mut Func, header: usize, body: &[bool], trips: usize) {
    if trips == 0 {
        return;
    }
    let members: Vec<usize> = (0..f.blocks.len()).filter(|b| body[*b]).collect();
    let base = f.blocks.len();
    let at = |copy: usize, b: usize| base + copy * members.len() + members.iter().position(|m| *m == b).unwrap();
    for copy in 0..=trips {
        for &b in &members {
            let mut block = f.blocks[b].clone();
            block.term.each_target(&mut |t| {
                if *t == header {
                    *t = at((copy + 1).min(trips), header);
                } else if body[*t] {
                    *t = at(copy, *t);
                }
            });
            if b == header
                && let Term::Br(_, yes, no) = f.blocks[b].term
            {
                let (stay, leave) = if body[yes] { (yes, no) } else { (no, yes) };
                block.term = Term::Jmp(if copy < trips { at(copy, stay) } else { leave });
            }
            f.blocks.push(block);
        }
    }
    // A way back out of the last copy cannot be taken: its test left the loop.
    let first = at(0, header);
    for b in 0..base {
        if !body[b] {
            f.blocks[b].term.each_target(&mut |t| {
                if *t == header {
                    *t = first;
                }
            });
        }
    }
}

/// Blocks reachable from the entry, in reverse post-order, and the immediate dominator of each
/// (`usize::MAX` for a block nothing reaches; the entry is its own).
pub(crate) fn dominators(f: &Func) -> (Vec<usize>, Vec<usize>, Vec<Vec<usize>>) {
    let n = f.blocks.len();
    let mut seen = vec![false; n];
    let mut post = Vec::new();
    let mut stack = vec![(0usize, 0usize)];
    seen[0] = true;
    while let Some((b, i)) = stack.pop() {
        let targets = f.blocks[b].term.targets();
        if let Some(&t) = targets.get(i) {
            stack.push((b, i + 1));
            if !seen[t] {
                seen[t] = true;
                stack.push((t, 0));
            }
        } else {
            post.push(b);
        }
    }
    let order: Vec<usize> = post.into_iter().rev().collect();
    let mut at = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        at[b] = i;
    }
    let mut preds = vec![Vec::new(); n];
    for &b in &order {
        for t in f.blocks[b].term.targets() {
            preds[t].push(b);
        }
    }
    let mut idom = vec![usize::MAX; n];
    idom[0] = 0;
    let mut changed = true;
    while changed {
        changed = false;
        for &b in order.iter().skip(1) {
            let mut new = usize::MAX;
            for &p in &preds[b] {
                if idom[p] == usize::MAX {
                    continue;
                }
                new = if new == usize::MAX {
                    p
                } else {
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while at[x] > at[y] {
                            x = idom[x];
                        }
                        while at[y] > at[x] {
                            y = idom[y];
                        }
                    }
                    x
                };
            }
            if new != idom[b] {
                idom[b] = new;
                changed = true;
            }
        }
    }
    (order, idom, preds)
}

pub(crate) fn dominates(idom: &[usize], a: usize, mut b: usize) -> bool {
    loop {
        if a == b {
            return true;
        }
        if b == 0 || idom[b] == usize::MAX {
            return false;
        }
        b = idom[b];
    }
}

/// Moves arithmetic that gives the same value on every trip round a loop in front of it. Only
/// pure instructions move: never a division (it can stop the program), a load, or a call.
pub fn licm(f: &mut Func) {
    let (mut order, mut idom, preds) = dominators(f);
    let mut loops = std::collections::VecDeque::from(natural_loops(f, &order, &idom, &preds));
    // How often each register is written. Moving an instruction does not change that.
    let mut defs = vec![0u32; f.nvregs as usize];
    defs[..f.params as usize].fill(1);
    f.blocks.iter().flat_map(|b| &b.insts).filter_map(Inst::def).for_each(|d| defs[d as usize] += 1);
    while let Some((header, body)) = loops.pop_front() {
        let before = f.blocks.len();
        hoist(f, header, &body, &order, &idom, &defs);
        if f.blocks.len() > before {
            // The new block in front of this loop belongs to every loop around it.
            for (_, outer) in &mut loops {
                outer.push(outer[header]);
            }
            (order, idom, _) = dominators(f);
        }
    }
}

/// The natural loops as (header, member blocks), smallest first so inner loops come before the
/// loops around them. A loop is a header that dominates a block jumping back to it.
pub(crate) fn natural_loops(f: &Func, order: &[usize], idom: &[usize], preds: &[Vec<usize>]) -> Vec<(usize, Vec<bool>)> {
    #[cfg(test)]
    tests::SEARCHES.with(|n| n.set(n.get() + 1));
    let mut loops: Vec<(usize, Vec<bool>)> = Vec::new();
    for &u in order {
        for h in f.blocks[u].term.targets() {
            if h == 0 || !dominates(idom, h, u) {
                continue;
            }
            let mut body = vec![false; f.blocks.len()];
            body[h] = true;
            let mut work = vec![u];
            while let Some(b) = work.pop() {
                if !std::mem::replace(&mut body[b], true) {
                    work.extend(preds[b].iter().copied());
                }
            }
            match loops.iter_mut().find(|l| l.0 == h) {
                Some(l) => l.1.iter_mut().zip(&body).for_each(|(a, b)| *a |= *b),
                None => loops.push((h, body)),
            }
        }
    }
    loops.sort_by_cached_key(|l| l.1.iter().filter(|b| **b).count());
    loops
}

fn hoist(f: &mut Func, header: usize, body: &[bool], order: &[usize], idom: &[usize], defs: &[u32]) {
    let n = f.nvregs as usize;
    let mut in_loop = vec![false; n];
    // Instructions that may move, as (block, position, register), and for each register which of them makes it.
    let mut may: Vec<(usize, usize, usize)> = Vec::new();
    for &b in order.iter().filter(|b| body[**b]) {
        for (i, inst) in f.blocks[b].insts.iter().enumerate() {
            let Some(d) = inst.def() else { continue };
            in_loop[d as usize] = true;
            let division = matches!(inst, Inst::Bin(BinK::SDiv | BinK::UDiv | BinK::SRem | BinK::URem, ..));
            if inst.is_pure() && !division && defs[d as usize] == 1 {
                may.push((b, i, d as usize));
            }
        }
    }
    let steady = |f: &mut Func, in_loop: &[bool], b: usize, i: usize| {
        let mut steady = true;
        f.blocks[b].insts[i].each_use(&mut |op| {
            if let Op::V(v) = op {
                steady &= !in_loop[*v as usize];
            }
        });
        steady
    };
    // In most loops nothing can move, and then the reads need not be looked at.
    if !may.iter().any(|&(b, i, _)| steady(f, &in_loop, b, i)) {
        return;
    }
    // Every read must come after the one definition, or the first trip would see the old value.
    let mut made = vec![None; n];
    may.iter().for_each(|&(b, i, d)| made[d] = Some((b, i)));
    let mut early = vec![false; n];
    for (b, block) in f.blocks.iter_mut().enumerate() {
        let mut read = |op: &Op, at: usize| {
            if let Op::V(v) = op
                && let Some((db, di)) = made[*v as usize]
                && !(if b == db { at > di } else { dominates(idom, db, b) })
            {
                early[*v as usize] = true;
            }
        };
        for (i, inst) in block.insts.iter_mut().enumerate() {
            inst.each_use(&mut |op| read(op, i));
        }
        let end = block.insts.len();
        block.term.each_use(&mut |op| read(op, end));
    }
    may.retain(|&(.., d)| !early[d]);
    let mut moved: Vec<(usize, usize)> = Vec::new();
    let mut changed = true;
    while changed {
        changed = false;
        may.retain(|&(b, i, d)| {
            let moves = steady(f, &in_loop, b, i);
            if moves {
                moved.push((b, i));
                in_loop[d] = false;
                changed = true;
            }
            !moves
        });
    }
    if moved.is_empty() {
        return;
    }
    let pre = f.blocks.len();
    let taken: std::collections::HashSet<(usize, usize)> = moved.iter().copied().collect();
    let mut hoisted: Vec<Inst> = Vec::new();
    // What the loop reads instead of a register that moved: of a copy the original, which the loop does not change,
    // and of two that are the same the first. Behind the loop the original may have changed, so there the copy is read.
    let mut instead: Vec<Option<(V, bool)>> = vec![None; n];
    let replace = |instead: &[Option<(V, bool)>], op: &mut Op, inside: bool| {
        if let Op::V(v) = op
            && let Some((first, copy)) = instead[*v as usize]
            && (inside || !copy)
        {
            *v = first;
        }
    };
    for &(b, i) in &moved {
        let mut inst = f.blocks[b].insts[i].clone();
        inst.each_use(&mut |op| replace(&instead, op, true));
        let d = inst.def().expect("only these move") as usize;
        if let Inst::Mov(_, Op::V(from)) = inst {
            instead[d] = Some((from, true));
        } else if let Some(first) = hoisted.iter().find(|h| same_value(h, &inst)).and_then(Inst::def) {
            instead[d] = Some((first, false));
            continue;
        }
        hoisted.push(inst);
    }
    let mut still_read = vec![false; n];
    for (b, block) in f.blocks.iter_mut().enumerate() {
        let mut i = 0;
        block.insts.retain(|_| {
            i += 1;
            !taken.contains(&(b, i - 1))
        });
        let mut read = |op: &mut Op| {
            replace(&instead, op, body[b]);
            if let Op::V(v) = op {
                still_read[*v as usize] = true;
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut read));
        block.term.each_use(&mut read);
        if !body[b] {
            block.term.each_target(&mut |t| {
                if *t == header {
                    *t = pre;
                }
            });
        }
    }
    hoisted.retain(|i| !matches!(i, Inst::Mov(d, Op::V(_)) if !still_read[*d as usize]));
    f.blocks.push(Block { insts: hoisted, term: Term::Jmp(header) });
}

/// Whether two instructions without side effects surely give the same.
fn same_value(a: &Inst, b: &Inst) -> bool {
    match (a, b) {
        (Inst::Mov(_, a), Inst::Mov(_, b)) => a == b,
        (Inst::Un(j, _, a), Inst::Un(k, _, b)) => (j, a) == (k, b),
        (Inst::Bin(j, _, a, b), Inst::Bin(k, _, c, d)) => (j, a, b) == (k, c, d),
        (Inst::Data(_, a), Inst::Data(_, b)) | (Inst::Bss(_, a), Inst::Bss(_, b)) => a == b,
        _ => false,
    }
}

/// A closed range of values a register can hold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Iv {
    lo: i64,
    hi: i64,
}

const TOP: Iv = Iv { lo: i64::MIN, hi: i64::MAX };

impl Iv {
    fn of(c: i64) -> Iv {
        Iv { lo: c, hi: c }
    }

    /// From mathematical (not wrapped) bounds: anything that does not fit in an int may have wrapped.
    fn fit(lo: i128, hi: i128) -> Iv {
        if fits(lo, hi) { Iv { lo: lo as i64, hi: hi as i64 } } else { TOP }
    }

    /// The part of `self` inside `lo..=hi`, or `None` if nothing is left.
    fn clamp(self, lo: i128, hi: i128) -> Option<Iv> {
        let (l, h) = ((self.lo as i128).max(lo), (self.hi as i128).min(hi));
        (l <= h).then_some(Iv { lo: l as i64, hi: h as i64 })
    }

    fn nonneg(self) -> bool {
        self.lo >= 0
    }
}

fn fits(lo: i128, hi: i128) -> bool {
    lo >= i64::MIN as i128 && hi <= i64::MAX as i128
}

type State = Vec<Iv>;

fn iv(state: &State, op: Op) -> Iv {
    match op {
        Op::C(c) => Iv::of(c),
        Op::V(v) => state[v as usize],
    }
}

fn bool_iv(yes: bool, no: bool) -> Iv {
    match (yes, no) {
        (true, _) => Iv::of(1),
        (_, true) => Iv::of(0),
        _ => Iv { lo: 0, hi: 1 },
    }
}

fn corners(a: Iv, b: Iv) -> (i128, i128) {
    let (al, ah, bl, bh) = (a.lo as i128, a.hi as i128, b.lo as i128, b.hi as i128);
    let p = [al * bl, al * bh, ah * bl, ah * bh];
    (*p.iter().min().unwrap(), *p.iter().max().unwrap())
}

/// The range of `a <k> b` for whole numbers; anything else is unknown.
fn binary(k: BinK, a: Iv, b: Iv) -> Iv {
    use BinK::*;
    let single = b.lo == b.hi;
    match k {
        Add => Iv::fit(a.lo as i128 + b.lo as i128, a.hi as i128 + b.hi as i128),
        Sub => Iv::fit(a.lo as i128 - b.hi as i128, a.hi as i128 - b.lo as i128),
        Mul => {
            let (lo, hi) = corners(a, b);
            Iv::fit(lo, hi)
        }
        MulH => {
            let (lo, hi) = corners(a, b);
            Iv { lo: (lo >> 64) as i64, hi: (hi >> 64) as i64 }
        }
        And if single && b.lo >= 0 => Iv { lo: 0, hi: b.lo },
        And if a.lo == a.hi && a.lo >= 0 => Iv { lo: 0, hi: a.lo },
        And if a.nonneg() && b.nonneg() => Iv { lo: 0, hi: a.hi.min(b.hi) },
        Shr if single && (1..64).contains(&b.lo) => {
            if a.nonneg() { Iv { lo: a.lo >> b.lo, hi: a.hi >> b.lo } } else { Iv { lo: 0, hi: (u64::MAX >> b.lo) as i64 } }
        }
        Sar if single && (0..64).contains(&b.lo) => Iv { lo: a.lo >> b.lo, hi: a.hi >> b.lo },
        Shl if single && (0..63).contains(&b.lo) && a.nonneg() => Iv::fit((a.lo as i128) << b.lo, (a.hi as i128) << b.lo),
        SDiv if single && b.lo > 0 => Iv { lo: a.lo / b.lo, hi: a.hi / b.lo },
        SRem if single && b.lo > 0 => {
            if a.nonneg() { Iv { lo: 0, hi: a.hi.min(b.lo - 1) } } else { Iv { lo: 1 - b.lo, hi: b.lo - 1 } }
        }
        // One factor may use all 64 bits, so the high half is at most the other one.
        UMulH if a.nonneg() && crate::opt::deep() => Iv { lo: 0, hi: a.hi },
        URem if single && b.lo > 0 => Iv { lo: 0, hi: b.lo - 1 },
        Eq => bool_iv(a.lo == a.hi && single && a.lo == b.lo, a.hi < b.lo || b.hi < a.lo),
        Ne => bool_iv(a.hi < b.lo || b.hi < a.lo, a.lo == a.hi && single && a.lo == b.lo),
        Lt => bool_iv(a.hi < b.lo, a.lo >= b.hi),
        Le => bool_iv(a.hi <= b.lo, a.lo > b.hi),
        ULt if a.nonneg() && b.nonneg() => binary(Lt, a, b),
        ULe if a.nonneg() && b.nonneg() => binary(Le, a, b),
        ULt | ULe | FEq | FNe | FLt | FLe => Iv { lo: 0, hi: 1 },
        _ => TOP,
    }
}

fn unary(k: UnK, a: Iv) -> Iv {
    match k {
        UnK::Neg if a.lo > i64::MIN => Iv { lo: -a.hi, hi: -a.lo },
        UnK::Not => Iv { lo: !a.hi, hi: !a.lo },
        _ => TOP,
    }
}

/// The calculations of the block so far that still say how a register got its value: an entry goes
/// when its register or one of its inputs is written again.
type Recent = Vec<Inst>;

fn recent(seen: &Recent, v: V) -> Option<&Inst> {
    seen.iter().find(|i| i.def() == Some(v))
}

fn recent_of(seen: &Recent, o: Op) -> Option<&Inst> {
    match o {
        Op::V(v) => recent(seen, v),
        Op::C(_) => None,
    }
}

fn pair(i: Option<&Inst>, k: BinK) -> Option<(Op, Op)> {
    match i {
        Some(Inst::Bin(kind, _, a, b)) if *kind == k => Some((*a, *b)),
        _ => None,
    }
}

/// If this compare is one of the lowering's "did it overflow" tests: the operation (`Add`, `Sub` or `Mul`),
/// its inputs, and the register with the result.
fn tested(k: BinK, a: Op, b: Op, seen: &Recent) -> Option<(BinK, Op, Op, Op)> {
    use BinK::*;
    match k {
        // `r = x + c` then `x <= r` (c >= 0) or `r <= x` (c < 0); `r = x - c` the other way round.
        Le if a != Op::C(0) => {
            match recent_of(seen, b) {
                Some(Inst::Bin(Add, _, y, Op::C(c))) if *y == a && *c >= 0 => return Some((Add, a, Op::C(*c), b)),
                Some(Inst::Bin(Sub, _, y, Op::C(c))) if *y == a && *c < 0 => return Some((Sub, a, Op::C(*c), b)),
                _ => {}
            }
            match recent_of(seen, a) {
                Some(Inst::Bin(Add, _, y, Op::C(c))) if *y == b && *c < 0 => Some((Add, b, Op::C(*c), a)),
                Some(Inst::Bin(Sub, _, y, Op::C(c))) if *y == b && *c >= 0 => Some((Sub, b, Op::C(*c), a)),
                _ => None,
            }
        }
        // `0 <= p & q` where p and q are the xors of a sum's inputs with its result (or, for a
        // difference, of its inputs, and of the first input with the result).
        Le => {
            let (p, q) = pair(recent_of(seen, b), And)?;
            let (px, qx) = (pair(recent_of(seen, p), Xor)?, pair(recent_of(seen, q), Xor)?);
            for ((u1, u2), (v1, v2)) in [(px, qx), (qx, px)] {
                // sum: u = {x, r}, v = {y, r}, r = x + y
                for (x, r) in [(u1, u2), (u2, u1)] {
                    for (y, other) in [(v1, v2), (v2, v1)] {
                        if other == r
                            && let Some((l, rr)) = pair(recent_of(seen, r), Add)
                            && ((l == x && rr == y) || (l == y && rr == x))
                        {
                            return Some((Add, l, rr, r));
                        }
                    }
                }
                // difference: u = {x, y}, v = {x, r}, r = x - y
                for (x, y) in [(u1, u2), (u2, u1)] {
                    for (r, other) in [(v1, v2), (v2, v1)] {
                        if other == x && pair(recent_of(seen, r), Sub) == Some((x, y)) {
                            return Some((Sub, x, y, r));
                        }
                    }
                }
            }
            None
        }
        // `mulh(x, y) == (x * y) >> 63`.
        Eq => {
            let ((x, y), (r, shift)) = (pair(recent_of(seen, a), MulH)?, pair(recent_of(seen, b), Sar)?);
            let (x2, y2) = pair(recent_of(seen, r), Mul)?;
            (shift == Op::C(63) && ((x == x2 && y == y2) || (x == y2 && y == x2))).then_some((Mul, x, y, r))
        }
        _ => None,
    }
}

/// The range of `Add`, `Sub` or `Mul` before the result is cut to 64 bits.
fn uncut(k: BinK, a: Iv, b: Iv) -> (i128, i128) {
    match k {
        BinK::Add => (a.lo as i128 + b.lo as i128, a.hi as i128 + b.hi as i128),
        BinK::Sub => (a.lo as i128 - b.hi as i128, a.hi as i128 - b.lo as i128),
        _ => corners(a, b),
    }
}

/// Is this compare an overflow test on arithmetic that cannot overflow? Then it always passes.
fn cannot_overflow(k: BinK, a: Op, b: Op, seen: &Recent, state: &State) -> bool {
    tested(k, a, b, seen).is_some_and(|(k, x, y, _)| {
        let (lo, hi) = uncut(k, iv(state, x), iv(state, y));
        fits(lo, hi)
    })
}

/// Runs a block over `state`; gives what is still known about how its registers were made.
fn step(block: &Block, state: &mut State) -> Recent {
    let mut seen: Recent = Vec::new();
    for inst in &block.insts {
        let result = match *inst {
            Inst::Mov(_, a) => iv(state, a),
            Inst::Bin(k, _, a, b) if k.is_compare() && cannot_overflow(k, a, b, &seen, state) => Iv::of(1),
            Inst::Bin(k, _, a, b) => binary(k, iv(state, a), iv(state, b)),
            Inst::Un(k, _, a) => unary(k, iv(state, a)),
            Inst::Load(_, _, _, size) if size < 8 => Iv { lo: 0, hi: (1i64 << (8 * size as u32)) - 1 },
            _ => TOP,
        };
        if let Some(d) = inst.def() {
            state[d as usize] = result;
            seen.retain(|i| i.def() != Some(d) && !mentions(i, d));
            if matches!(inst, Inst::Bin(..)) && !mentions(inst, d) {
                seen.push(inst.clone());
            }
        }
    }
    seen
}

fn mentions(inst: &Inst, v: V) -> bool {
    matches!(inst, Inst::Bin(_, _, a, b) if *a == Op::V(v) || *b == Op::V(v))
}

/// What a taken (or not taken) compare tells about its two inputs, or `None` if it cannot happen.
fn learn(k: BinK, x: Iv, y: Iv, taken: bool) -> Option<(Iv, Iv)> {
    use BinK::*;
    let (xl, xh, yl, yh) = (x.lo as i128, x.hi as i128, y.lo as i128, y.hi as i128);
    let (below, above) = (i128::from(i64::MIN), i128::from(i64::MAX));
    Some(match (k, taken) {
        (Lt, true) => (x.clamp(below, yh - 1)?, y.clamp(xl + 1, above)?),
        (Lt, false) => (x.clamp(yl, above)?, y.clamp(below, xh)?),
        (Le, true) => (x.clamp(below, yh)?, y.clamp(xl, above)?),
        (Le, false) => (x.clamp(yl + 1, above)?, y.clamp(below, xh - 1)?),
        (Eq, true) | (Ne, false) => {
            let both = x.clamp(yl, yh)?;
            (both, both)
        }
        (ULt, true) if y.nonneg() => (x.clamp(0, yh - 1)?, y),
        (ULe, true) if y.nonneg() => (x.clamp(0, yh)?, y),
        _ => (x, y),
    })
}

/// The states going to each successor; an edge that cannot be taken is left out.
fn edges(block: &Block, seen: &Recent, state: &State) -> Vec<(usize, State)> {
    match &block.term {
        Term::Jmp(t) => vec![(*t, state.clone())],
        Term::Ret(_) | Term::Trap => Vec::new(),
        Term::Switch(_, cases, other) => cases.iter().map(|c| c.1).chain([*other]).map(|t| (t, state.clone())).collect(),
        Term::Br(c, yes, no) => {
            let cv = iv(state, *c);
            let mut out = Vec::new();
            for (taken, to) in [(true, *yes), (false, *no)] {
                if (taken && cv.lo == 0 && cv.hi == 0) || (!taken && (cv.lo > 0 || cv.hi < 0)) {
                    continue;
                }
                let mut s = state.clone();
                if let Op::V(c) = c
                    && let Some(Inst::Bin(k, _, a, b)) = recent(seen, *c)
                {
                    let Some((nx, ny)) = learn(*k, iv(state, *a), iv(state, *b), taken) else { continue };
                    for (o, n) in [(*a, nx), (*b, ny)] {
                        if let Op::V(v) = o {
                            match s[v as usize].clamp(n.lo as i128, n.hi as i128) {
                                Some(m) => s[v as usize] = m,
                                None => {
                                    s.clear();
                                    break;
                                }
                            }
                        }
                    }
                    if s.is_empty() {
                        continue;
                    }
                    // Behind a test that passed, the result is the true one: positive times positive is positive.
                    if taken
                        && crate::opt::deep()
                        && let Some((k, x, y, Op::V(r))) = tested(*k, *a, *b, seen)
                    {
                        let (lo, hi) = uncut(k, iv(state, x), iv(state, y));
                        let Some(m) = s[r as usize].clamp(lo, hi) else { continue };
                        s[r as usize] = m;
                    }
                }
                out.push((to, s));
            }
            out
        }
    }
}

/// Finds branches that always go one way, from the ranges the registers can have, and makes them
/// plain jumps. That removes the overflow checks of arithmetic that cannot overflow.
pub fn ranges(f: &mut Func) {
    let Some(entry) = entries(f) else { return };
    for (b, start) in entry.into_iter().enumerate() {
        let Some(mut state) = start else { continue };
        let Term::Br(_, yes, no) = f.blocks[b].term else { continue };
        let seen = step(&f.blocks[b], &mut state);
        let live = edges(&f.blocks[b], &seen, &state);
        let (goes_yes, goes_no) = (live.iter().any(|e| e.0 == yes), live.iter().any(|e| e.0 == no));
        if goes_yes != goes_no && yes != no {
            f.blocks[b].term = Term::Jmp(if goes_yes { yes } else { no });
        }
    }
}

/// Division of a number that is never negative needs no steps that round towards zero.
fn never_negative(f: &mut Func) {
    if !f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i, Inst::Bin(BinK::SDiv | BinK::SRem, _, _, Op::C(2..)))) {
        return;
    }
    let Some(entry) = entries(f) else { return };
    let mut next = f.nvregs;
    for (block, start) in f.blocks.iter_mut().zip(entry) {
        let Some(mut state) = start else { continue };
        let mut out = Vec::with_capacity(block.insts.len());
        for inst in std::mem::take(&mut block.insts) {
            match inst {
                Inst::Bin(k @ (BinK::SDiv | BinK::SRem), d, a, Op::C(c @ 2..)) if iv(&state, a).nonneg() => divide(&mut next, &mut out, k, d, a, c),
                _ => out.push(inst.clone()),
            }
            step(&Block { insts: vec![inst], term: Term::Trap }, &mut state);
        }
        block.insts = out;
    }
    f.nvregs = next;
}

/// `d = a / c` or `d = a % c` for `a >= 0` and `c >= 2`. For the 63 bits of such a number, a multiplier of 64 bits
/// is always exact (figure 4.1 of the paper at `magic_signed`, with N = 63).
fn divide(next: &mut u32, out: &mut Vec<Inst>, k: BinK, d: V, a: Op, c: i64) {
    let bits = 64 - ((c - 1) as u64).leading_zeros();
    if (c as u64).is_power_of_two() {
        out.push(if k == BinK::SDiv { Inst::Bin(BinK::Shr, d, a, Op::C(bits as i64)) } else { Inst::Bin(BinK::And, d, a, Op::C(c - 1)) });
        return;
    }
    let m = (1u128 << (63 + bits)).div_ceil(c as u128) as u64;
    let (high, q) = (*next, if k == BinK::SDiv { d } else { *next + 1 });
    *next += 2;
    out.push(Inst::Bin(BinK::UMulH, high, a, Op::C(m as i64)));
    out.push(Inst::Bin(BinK::Shr, q, Op::V(high), Op::C(bits as i64 - 1)));
    remainder(next, out, k == BinK::SRem, d, a, q, c);
}

/// What the registers can hold where each block starts, or `None` for a block that nothing reaches. Nothing at all
/// for a function that takes too long.
fn entries(f: &Func) -> Option<Vec<Option<State>>> {
    let n = f.blocks.len();
    let regs = f.nvregs as usize;
    if n * regs > 2_000_000 {
        return None;
    }
    let mut entry: Vec<Option<State>> = vec![None; n];
    entry[0] = Some(vec![TOP; regs]);
    let mut changes = vec![0u32; n];
    // Position in reverse post-order: an edge to an earlier or equal position closes a loop.
    let mut at = vec![usize::MAX; n];
    for (i, &b) in dominators(f).0.iter().enumerate() {
        at[b] = i;
    }
    let mut work = std::collections::VecDeque::from([0usize]);
    let mut fuel = 40 * n + 100;
    while let Some(b) = work.pop_front() {
        if fuel == 0 {
            return None;
        }
        fuel -= 1;
        let mut state = entry[b].clone().unwrap();
        let seen = step(&f.blocks[b], &mut state);
        for (t, incoming) in edges(&f.blocks[b], &seen, &state) {
            let merged = match &entry[t] {
                None => incoming,
                Some(old) => {
                    // Only where a loop closes: elsewhere a branch's refinement must not be thrown away.
                    let widen = changes[t] >= 2 && at[t] <= at[b];
                    old.iter()
                        .zip(&incoming)
                        .map(|(o, i)| Iv {
                            lo: if i.lo >= o.lo { o.lo } else if widen { i64::MIN } else { i.lo },
                            hi: if i.hi <= o.hi { o.hi } else if widen { i64::MAX } else { i.hi },
                        })
                        .collect()
                }
            };
            if entry[t].as_ref() != Some(&merged) {
                entry[t] = Some(merged);
                changes[t] += 1;
                if !work.contains(&t) {
                    work.push_back(t);
                }
            }
        }
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn value(env: &HashMap<V, i64>, op: Op) -> i64 {
        match op {
            Op::C(c) => c,
            Op::V(v) => env[&v],
        }
    }

    fn run_insts(insts: &[Inst], x: i64) -> i64 {
        let mut env = HashMap::from([(0, x)]);
        for i in insts {
            match i {
                Inst::Mov(d, a) => drop(env.insert(*d, value(&env, *a))),
                Inst::Bin(k, d, a, b) => {
                    let r = k.eval(value(&env, *a), value(&env, *b)).expect("no fault");
                    env.insert(*d, r);
                }
                Inst::Un(k, d, a) => drop(env.insert(*d, k.eval(value(&env, *a)))),
                other => panic!("unexpected {other:?}"),
            }
        }
        env[&99]
    }

    const EDGES: [i64; 17] = [i64::MIN, i64::MIN + 1, -1000, -9, -8, -7, -3, -2, -1, 0, 1, 2, 3, 7, 1000, i64::MAX - 1, i64::MAX];

    fn check(k: BinK, c: i64, expect: impl Fn(i64) -> i64) {
        let mut out = Vec::new();
        let mut next = 1;
        assert!(reduce(&mut next, &mut out, k, 99, Op::V(0), c), "{k:?} by {c} should reduce");
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let random = (0..200).map(move |_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s as i64
        });
        for x in EDGES.into_iter().chain((-70..70).map(|n| n * 7919)).chain(random) {
            assert_eq!(run_insts(&out, x), expect(x), "{x} {k:?} {c}");
        }
    }

    #[test]
    fn dividing_by_any_constant_gives_the_hardware_result() {
        let odd = [-2, -3, -7, -8, -1000, 641, 1_000_000_007, i64::MAX, i64::MIN, i64::MIN + 1, i64::MAX - 1, -(1 << 40) - 3, (1 << 62) | 1];
        for c in (2..=300).chain(odd) {
            check(BinK::SDiv, c, |x| x.wrapping_div(c));
            check(BinK::SRem, c, |x| x.wrapping_rem(c));
        }
    }

    #[test]
    fn unsigned_division_by_any_constant_gives_the_hardware_result() {
        let big = [641, 1_000_000_007, u64::MAX as i64, i64::MIN, i64::MIN + 1, i64::MAX, (1 << 62) + 1, -3, -1000];
        for c in (2..=300).chain(big) {
            check(BinK::UDiv, c, |x| ((x as u64) / (c as u64)) as i64);
            check(BinK::URem, c, |x| ((x as u64) % (c as u64)) as i64);
        }
    }

    fn one_block(insts: Vec<Inst>) -> Func {
        Func { name: "f".into(), params: 1, nvregs: 120, blocks: vec![Block { insts, term: Term::Ret(Op::V(99)) }] }
    }

    #[test]
    fn a_remainder_only_compared_with_zero_becomes_a_mask() {
        for (k, want) in [(BinK::Eq, 1), (BinK::Ne, 0)] {
            for c in [2, 8, 1 << 20] {
                let mut f = one_block(vec![Inst::Bin(BinK::SRem, 5, Op::V(0), Op::C(c)), Inst::Bin(k, 99, Op::V(5), Op::C(0))]);
                strength(&mut f);
                let insts = &f.blocks[0].insts;
                assert_eq!(insts.len(), 2, "{insts:?}");
                assert!(matches!(insts[0], Inst::Bin(BinK::And, 5, _, Op::C(m)) if m == c - 1), "{insts:?}");
                for x in EDGES.into_iter().chain([c, -c, c * 3, -c * 3, c + 1, -c - 1]) {
                    assert_eq!(run_insts(insts, x), if x % c == 0 { want } else { 1 - want }, "{x} % {c} {k:?}");
                }
            }
        }
    }

    #[test]
    fn a_remainder_used_elsewhere_keeps_its_sign() {
        let mut f = one_block(vec![
            Inst::Bin(BinK::SRem, 5, Op::V(0), Op::C(4)),
            Inst::Bin(BinK::Eq, 6, Op::V(5), Op::C(0)),
            Inst::Bin(BinK::Add, 99, Op::V(5), Op::V(6)),
        ]);
        strength(&mut f);
        for x in EDGES {
            assert_eq!(run_insts(&f.blocks[0].insts, x), x % 4 + (x % 4 == 0) as i64, "{x}");
        }
    }

    /// The short forms, against the hardware, for every kind of divisor and up to the largest number.
    #[test]
    fn dividing_what_is_never_negative_gives_the_hardware_result() {
        let mut x = 88172645463325252u64;
        let mut random = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> (x % 63)) as i64 & i64::MAX
        };
        let mut divisors: Vec<i64> = (2..200).chain([1000, 65536, 1_000_003, 1 << 31, (1 << 31) - 1, 1 << 62, (1 << 62) + 1, i64::MAX, i64::MAX - 1]).collect();
        divisors.extend((0..300).map(|_| random().max(2)));
        for c in divisors {
            let near = (0..5).flat_map(|i| [c.wrapping_add(i - 2), (i64::MAX / c * c).wrapping_add(i - 2), i64::MAX - i, i]);
            for a in near.chain((0..200).map(|_| random())).filter(|a| *a >= 0) {
                for (k, want) in [(BinK::SDiv, a / c), (BinK::SRem, a % c)] {
                    let (mut next, mut out) = (100, Vec::new());
                    divide(&mut next, &mut out, k, 99, Op::V(0), c);
                    assert_eq!(run_insts(&out, a), want, "{a} {k:?} {c}");
                }
            }
        }
    }

    #[test]
    fn dividing_by_zero_or_one_or_minus_one_is_left_alone() {
        for (k, c) in [(BinK::SDiv, 0), (BinK::SRem, 0), (BinK::SDiv, -1), (BinK::SRem, -1), (BinK::UDiv, 0), (BinK::URem, 0)] {
            let (mut out, mut next) = (Vec::new(), 1);
            assert!(!reduce(&mut next, &mut out, k, 99, Op::V(0), c), "{k:?} by {c}");
        }
    }

    #[test]
    fn multiplying_by_a_constant_gives_the_same_product() {
        for c in [0, 3, 5, 7, 9, 15, 17, 31, 1025, (1 << 62) + 1, i64::MAX] {
            check(BinK::Mul, c, |x| x.wrapping_mul(c));
        }
    }

    #[test]
    fn dividing_by_a_power_of_two_rounds_towards_zero_for_negatives_too() {
        for c in [1, 2, 4, 8, 1024, 1 << 40, 1 << 62] {
            check(BinK::SDiv, c, |x| x / c);
            check(BinK::SRem, c, |x| x % c);
        }
    }

    fn block(insts: Vec<Inst>, term: Term) -> Block {
        Block { insts, term }
    }

    /// `i = 0; do { i = i + a * b + 3 } while i < 100; return i`, with `a` and `b` the parameters.
    fn counting_loop(body: Vec<Inst>) -> Func {
        let mut insts = body;
        insts.push(Inst::Bin(BinK::Lt, 9, Op::V(2), Op::C(100)));
        Func {
            name: "t".into(),
            params: 2,
            nvregs: 10,
            blocks: vec![
                block(vec![Inst::Mov(2, Op::C(0))], Term::Jmp(1)),
                block(insts, Term::Br(Op::V(9), 1, 2)),
                block(vec![], Term::Ret(Op::V(2))),
            ],
        }
    }

    fn in_loop(f: &Func) -> Vec<Inst> {
        f.blocks[1].insts.clone()
    }

    #[test]
    fn hoists_invariant_arithmetic() {
        let mut f = counting_loop(vec![
            Inst::Bin(BinK::Mul, 3, Op::V(0), Op::V(1)),
            Inst::Bin(BinK::Add, 4, Op::V(3), Op::C(3)),
            Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(4)),
        ]);
        licm(&mut f);
        // Only the counter update and the compare stay; the multiply and add moved.
        assert_eq!(in_loop(&f).len(), 2, "{:?}", f.blocks);
        assert_eq!(f.blocks.last().unwrap().insts.len(), 2);
        assert!(matches!(f.blocks[0].term, Term::Jmp(pre) if pre == f.blocks.len() - 1));
        assert!(matches!(f.blocks[3].term, Term::Jmp(1)));
        // A loop back to the header still goes to the header, not the new block.
        assert!(matches!(f.blocks[1].term, Term::Br(_, 1, 2)));
    }

    /// Every copy that stays alive through the loop takes a register from what the loop calculates.
    #[test]
    fn what_moves_in_front_is_there_once() {
        let mut f = counting_loop(vec![
            Inst::Mov(3, Op::V(0)),
            Inst::Bin(BinK::Shl, 4, Op::V(3), Op::C(3)),
            Inst::Mov(5, Op::V(0)),
            Inst::Bin(BinK::Shl, 6, Op::V(5), Op::C(3)),
            Inst::Mov(7, Op::V(1)),
            Inst::Bin(BinK::Add, 8, Op::V(4), Op::V(6)),
            Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(8)),
            Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(7)),
        ]);
        f.blocks[2].term = Term::Ret(Op::V(7));
        licm(&mut f);
        // The copy that is read behind the loop stays.
        let front = &f.blocks[3].insts;
        assert!(
            matches!(front[..], [Inst::Bin(BinK::Shl, 4, Op::V(0), _), Inst::Mov(7, Op::V(1)), Inst::Bin(BinK::Add, 8, Op::V(4), Op::V(4))]),
            "{front:?}"
        );
        assert!(matches!(in_loop(&f)[1], Inst::Bin(BinK::Add, 2, _, Op::V(1))), "{:?}", f.blocks);
    }

    thread_local! {
        /// How often this thread looked for the loops of a function.
        pub static SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// `count` loops, one after the other, each with `a * b` in its body.
    fn many_loops(count: usize) -> Func {
        let mut blocks = vec![block(vec![Inst::Mov(2, Op::C(0))], Term::Jmp(1))];
        for k in 1..=count {
            let own = 10 + k as V;
            blocks.push(block(
                vec![
                    Inst::Bin(BinK::Mul, own, Op::V(0), Op::V(1)),
                    Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(own)),
                    Inst::Bin(BinK::Lt, 9, Op::V(2), Op::V(0)),
                ],
                Term::Br(Op::V(9), k, k + 1),
            ));
        }
        blocks.push(block(vec![], Term::Ret(Op::V(2))));
        Func { name: "t".into(), params: 2, nvregs: 11 + count as u32, blocks }
    }

    /// Searching again for every loop made a function with many loops take 20 times as long to build.
    #[test]
    fn looks_for_the_loops_of_a_function_once() {
        for pass in [licm as fn(&mut Func), unroll] {
            let mut f = many_loops(50);
            SEARCHES.with(|n| n.set(0));
            pass(&mut f);
            assert_eq!(SEARCHES.with(|n| n.get()), 1);
        }
        let mut f = many_loops(50);
        licm(&mut f);
        assert_eq!(f.blocks.len(), 52 + 50, "every loop got its block in front");
        assert!((1..=50).all(|b| f.blocks[b].insts.len() == 2), "{:?}", f.blocks);
    }

    /// The block made in front of the inner loop is part of the outer loop, so `a * b` leaves both.
    #[test]
    fn hoists_out_of_nested_loops() {
        let mut f = Func {
            name: "t".into(),
            params: 2,
            nvregs: 10,
            blocks: vec![
                block(vec![Inst::Mov(2, Op::C(0))], Term::Jmp(1)),
                block(vec![Inst::Mov(4, Op::C(0))], Term::Jmp(2)),
                block(
                    vec![
                        Inst::Bin(BinK::Mul, 3, Op::V(0), Op::V(1)),
                        Inst::Bin(BinK::Add, 4, Op::V(4), Op::V(3)),
                        Inst::Bin(BinK::Lt, 9, Op::V(4), Op::C(100)),
                    ],
                    Term::Br(Op::V(9), 2, 3),
                ),
                block(
                    vec![Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(4)), Inst::Bin(BinK::Lt, 8, Op::V(2), Op::C(100))],
                    Term::Br(Op::V(8), 1, 4),
                ),
                block(vec![], Term::Ret(Op::V(2))),
            ],
        };
        licm(&mut f);
        let Term::Jmp(front) = f.blocks[0].term else { panic!("{:?}", f.blocks) };
        assert!(matches!(f.blocks[front].insts[..], [Inst::Bin(BinK::Mul, 3, ..)]), "{:?}", f.blocks);
        assert!(matches!(f.blocks[front].term, Term::Jmp(1)));
        assert_eq!(f.blocks[2].insts.len(), 2);
    }

    #[test]
    fn does_not_hoist_division_or_loads() {
        let mut f = counting_loop(vec![
            Inst::Bin(BinK::SDiv, 3, Op::V(0), Op::V(1)),
            Inst::Load(4, Op::V(0), 0, 8),
            Inst::Bin(BinK::Add, 5, Op::V(3), Op::V(4)),
            Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(5)),
        ]);
        licm(&mut f);
        assert_eq!(f.blocks.len(), 3, "nothing moved, so no new block");
        // The add of a division and a load is not safe to move either: its inputs stay in the loop.
        assert_eq!(in_loop(&f).len(), 5);
    }

    #[test]
    fn keeps_a_value_that_is_read_before_it_is_defined() {
        // v3 is read at the top of the loop and defined further down: the first trip reads the old one.
        let mut f = Func {
            name: "t".into(),
            params: 2,
            nvregs: 10,
            blocks: vec![
                block(vec![Inst::Mov(2, Op::C(0))], Term::Jmp(1)),
                block(vec![Inst::Bin(BinK::Add, 2, Op::V(2), Op::V(3))], Term::Jmp(2)),
                block(
                    vec![Inst::Bin(BinK::Mul, 3, Op::V(0), Op::V(1)), Inst::Bin(BinK::Lt, 9, Op::V(2), Op::C(100))],
                    Term::Br(Op::V(9), 1, 3),
                ),
                block(vec![], Term::Ret(Op::V(2))),
            ],
        };
        licm(&mut f);
        assert_eq!(f.blocks.len(), 4, "{:?}", f.blocks);
    }

    fn func(params: u32, nvregs: u32, blocks: Vec<Block>) -> Func {
        Func { name: "t".into(), params, nvregs, blocks }
    }

    /// One block that tests `ok` and goes to block 1 (all is well) or block 2 (the stop).
    fn checked(insts: Vec<Inst>, ok: V, params: u32, nvregs: u32) -> Func {
        func(
            params,
            nvregs,
            vec![
                block(insts, Term::Br(Op::V(ok), 1, 2)),
                block(vec![], Term::Ret(Op::C(0))),
                block(vec![], Term::Trap),
            ],
        )
    }

    fn goes_straight_on(f: &Func) -> bool {
        matches!(f.blocks[0].term, Term::Jmp(1))
    }

    #[test]
    fn drops_a_bounded_add_check() {
        use BinK::*;
        // i = 0; while i < 10 { r = i + 1; check; i = r }
        let mut f = func(
            0,
            4,
            vec![
                block(vec![Inst::Mov(0, Op::C(0))], Term::Jmp(1)),
                block(vec![Inst::Bin(Lt, 1, Op::V(0), Op::C(10))], Term::Br(Op::V(1), 2, 5)),
                block(vec![Inst::Bin(Add, 2, Op::V(0), Op::C(1)), Inst::Bin(Le, 3, Op::V(0), Op::V(2))], Term::Br(Op::V(3), 3, 4)),
                block(vec![Inst::Mov(0, Op::V(2))], Term::Jmp(1)),
                block(vec![], Term::Trap),
                block(vec![], Term::Ret(Op::C(0))),
            ],
        );
        ranges(&mut f);
        assert!(matches!(f.blocks[2].term, Term::Jmp(3)), "{:?}", f.blocks[2].term);
        // The loop test itself still decides: it can go either way.
        assert!(matches!(f.blocks[1].term, Term::Br(..)));
    }

    #[test]
    fn keeps_a_check_that_can_fire() {
        use BinK::*;
        for add in [true, false] {
            let kind = if add { Add } else { Sub };
            // x is a parameter: anything. x + 1 and x - 1 can leave the range of an int.
            let mut f = checked(
                vec![
                    Inst::Bin(kind, 1, Op::V(0), Op::C(1)),
                    Inst::Bin(Le, 2, if add { Op::V(0) } else { Op::V(1) }, if add { Op::V(1) } else { Op::V(0) }),
                ],
                2,
                3,
                4,
            );
            ranges(&mut f);
            assert!(matches!(f.blocks[0].term, Term::Br(..)), "add={add}");
        }
        // An unbounded counter in a loop: widening gives up, the check stays.
        let mut f = func(
            0,
            4,
            vec![
                block(vec![Inst::Mov(0, Op::C(0))], Term::Jmp(1)),
                block(vec![Inst::Bin(BinK::Add, 2, Op::V(0), Op::C(1)), Inst::Bin(BinK::Le, 3, Op::V(0), Op::V(2))], Term::Br(Op::V(3), 2, 3)),
                block(vec![Inst::Mov(0, Op::V(2))], Term::Jmp(1)),
                block(vec![], Term::Trap),
            ],
        );
        ranges(&mut f);
        assert!(matches!(f.blocks[1].term, Term::Br(..)));
    }

    #[test]
    fn drops_the_general_add_and_multiply_checks_when_the_inputs_are_small() {
        use BinK::*;
        // a = x & 255, b = x & 1023
        let small = |tail: Vec<Inst>, ok: V, nv: u32| {
            let mut insts = vec![Inst::Bin(And, 1, Op::V(0), Op::C(255)), Inst::Bin(And, 2, Op::V(0), Op::C(1023))];
            insts.extend(tail);
            checked(insts, ok, 1, nv)
        };
        let add = vec![
            Inst::Bin(Add, 3, Op::V(1), Op::V(2)),
            Inst::Bin(Xor, 4, Op::V(1), Op::V(3)),
            Inst::Bin(Xor, 5, Op::V(2), Op::V(3)),
            Inst::Bin(And, 6, Op::V(4), Op::V(5)),
            Inst::Bin(Le, 7, Op::C(0), Op::V(6)),
        ];
        let sub = vec![
            Inst::Bin(Sub, 3, Op::V(1), Op::V(2)),
            Inst::Bin(Xor, 4, Op::V(1), Op::V(2)),
            Inst::Bin(Xor, 5, Op::V(1), Op::V(3)),
            Inst::Bin(And, 6, Op::V(4), Op::V(5)),
            Inst::Bin(Le, 7, Op::C(0), Op::V(6)),
        ];
        let mul = vec![
            Inst::Bin(Mul, 3, Op::V(1), Op::V(2)),
            Inst::Bin(MulH, 4, Op::V(1), Op::V(2)),
            Inst::Bin(Sar, 5, Op::V(3), Op::C(63)),
            Inst::Bin(Eq, 7, Op::V(4), Op::V(5)),
        ];
        for (name, tail) in [("add", add), ("sub", sub), ("mul", mul)] {
            let mut f = small(tail.clone(), 7, 8);
            ranges(&mut f);
            assert!(goes_straight_on(&f), "{name} of small values cannot overflow");
            // The same test on values nothing is known about stays.
            let mut open = checked(tail.iter().cloned().map(widen_inputs).collect(), 7, 1, 9);
            ranges(&mut open);
            assert!(matches!(open.blocks[0].term, Term::Br(..)), "{name} on unknown values can overflow");
        }
    }

    /// The same instruction, reading parameters 0 and 1 where the test above read the masked values.
    fn widen_inputs(mut i: Inst) -> Inst {
        i.each_use(&mut |op| {
            if *op == Op::V(1) {
                *op = Op::V(0);
            } else if *op == Op::V(2) {
                *op = Op::V(8);
            }
        });
        i
    }

    #[test]
    fn keeps_bounds_check_on_unproven_index() {
        use BinK::*;
        // idx is a parameter and the length is read from memory: nothing is known about either.
        let mut f = checked(vec![Inst::Load(2, Op::V(1), 0, 8), Inst::Bin(ULt, 3, Op::V(0), Op::V(2))], 3, 2, 4);
        ranges(&mut f);
        assert!(matches!(f.blocks[0].term, Term::Br(..)));
        // A constant index into a constant length is known.
        let mut g = checked(vec![Inst::Bin(ULt, 1, Op::C(2), Op::C(5))], 1, 0, 2);
        ranges(&mut g);
        assert!(goes_straight_on(&g));
    }

    /// Is there a way round in what the entry can reach?
    fn has_loop(f: &Func) -> bool {
        fn visit(f: &Func, b: usize, state: &mut Vec<u8>) -> bool {
            match state[b] {
                1 => return true,
                2 => return false,
                _ => {}
            }
            state[b] = 1;
            let cyclic = f.blocks[b].term.targets().into_iter().any(|t| visit(f, t, state));
            state[b] = 2;
            cyclic
        }
        visit(f, 0, &mut vec![0; f.blocks.len()])
    }

    /// `i = 0; while i < bound { i = i + 1 }; return i`; `bound` is a constant or parameter 0.
    fn counting(bound: Op) -> Func {
        func(
            1,
            3,
            vec![
                block(vec![Inst::Mov(1, Op::C(0))], Term::Jmp(1)),
                block(vec![Inst::Bin(BinK::Lt, 2, Op::V(1), bound)], Term::Br(Op::V(2), 2, 3)),
                block(vec![Inst::Bin(BinK::Add, 1, Op::V(1), Op::C(1))], Term::Jmp(1)),
                block(vec![], Term::Ret(Op::V(1))),
            ],
        )
    }

    #[test]
    fn unrolls_small_constant_loop() {
        let mut f = counting(Op::C(4));
        assert!(has_loop(&f));
        unroll(&mut f);
        assert!(!has_loop(&f), "{:?}", f.blocks);
        // Four trips: the increment appears four times on the way through.
        let mut at = 0;
        let mut adds = 0;
        for _ in 0..40 {
            adds += f.blocks[at].insts.iter().filter(|i| matches!(i, Inst::Bin(BinK::Add, ..))).count();
            match f.blocks[at].term {
                Term::Jmp(t) => at = t,
                Term::Br(_, yes, _) => at = yes,
                _ => break,
            }
        }
        assert_eq!(adds, 4);
    }

    #[test]
    fn leaves_unknown_and_long_trip_counts() {
        for bound in [Op::V(0), Op::C(100), Op::C(0)] {
            let mut f = counting(bound);
            let before = f.blocks.len();
            unroll(&mut f);
            assert_eq!(f.blocks.len(), before, "{bound:?}");
        }
        // Exactly the most trips allowed, and one more.
        let mut at_limit = counting(Op::C(UNROLL_TRIPS as i64));
        unroll(&mut at_limit);
        assert!(!has_loop(&at_limit));
        let mut over = counting(Op::C(UNROLL_TRIPS as i64 + 1));
        unroll(&mut over);
        assert!(has_loop(&over));
    }

    #[test]
    fn what_it_cannot_help_is_left_alone() {
        let mut out = Vec::new();
        for (k, c) in [(BinK::Mul, 6), (BinK::Mul, 1), (BinK::SDiv, 0), (BinK::SRem, 0), (BinK::SDiv, -1), (BinK::Mul, i64::MIN)] {
            assert!(!reduce(&mut 1, &mut out, k, 99, Op::V(0), c), "{k:?} {c}");
        }
        assert!(out.is_empty());
    }
}
