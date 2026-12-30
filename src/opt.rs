//! Small, quick passes over the IR: inlining, folding, copy propagation, dead code removal.

use crate::hypo::Parts;
use crate::ir::*;
use std::cell::Cell;
use std::collections::HashMap;

/// A function this small is worth copying into its callers: instructions, blocks, and how many calls
/// one function may have copied into it. `-O3` is willing to grow the program more.
fn inline_limits() -> (usize, usize, usize) {
    if level() >= 3 { (48, 16, 800) } else { (24, 8, 400) }
}

/// Hyper-O also copies functions of this size: instructions and blocks.
const DEEP_LIMITS: (usize, usize) = (80, 50);

/// The same for functions with a loop, but only those of the runtime: finding a key in a map just fits, and
/// copying that takes 12% off a program that counts words. In a program's own functions the loop takes the time,
/// not the call, and in its new place it may no longer run in batches.
const LOOP_LIMITS: (usize, usize) = (64, 24);

/// Hyper-O copies a function that calls itself into itself this many times over, so that most of its
/// calls disappear. Measured on fib: 1 saves 16% of the cycles, 2 saves 37%, 3 saves 40%.
const SELF_COPIES: usize = 3;

/// Copies that only Hyper-O makes stop once a function has grown by this many instructions.
const GROWTH: usize = 3000;

thread_local! {
    static LEVEL: Cell<u8> = const { Cell::new(2) };
    static HYPO: Cell<Parts> = const { Cell::new(Parts::NONE) };
}

/// `-O0` to `-O3`; 2 is the default. No level changes what a program prints or when it stops.
pub fn set_level(n: u8) {
    LEVEL.set(n.min(3));
}

pub fn level() -> u8 {
    LEVEL.get()
}

/// The parts of Hyper-O that run after the level's own passes.
pub fn set_hypo(parts: Parts) {
    HYPO.set(parts);
}

pub fn hypo() -> Parts {
    HYPO.get()
}

/// Whether part 1 of Hyper-O is on.
pub fn deep() -> bool {
    hypo().0 & Parts::DEEP != 0
}

pub fn optimize(m: &mut Module) {
    let level = level();
    // Most of the runtime is not used by any one program: do not spend time on it.
    prune(m);
    if level >= 2 {
        inline(m);
        prune(m);
    }
    if level >= 1 {
        tidy(m);
    }
    if level >= 3 {
        crate::opt3::run(m);
        tidy(m);
    }
    #[cfg(feature = "hypo")]
    if hypo().0 & Parts::THREADS != 0 {
        crate::hypo_threads::run(m);
        tidy(m);
    }
    #[cfg(feature = "hypo")]
    if hypo().0 & (Parts::DEEP | Parts::SIMD) != 0 {
        crate::hypo_loops::run(m);
        tidy(m);
    }
    #[cfg(feature = "hypo")]
    if deep() {
        crate::hypo_known::run(m);
        crate::hypo_shape::run(m);
        tidy(m);
    }
    prune(m);
}

fn tidy(m: &mut Module) {
    for f in &mut m.funcs {
        for _ in 0..3 {
            propagate(f);
            clean_blocks(f);
            dead_code(f);
            coalesce(f);
        }
        renumber(f);
    }
}

/// Gives the registers that are left the numbers from 0 on, in the order they had. Copying functions into each other
/// leaves most numbers unused, and every table of the passes after this one has a place for each number.
fn renumber(f: &mut Func) {
    let mut used = vec![false; f.nvregs as usize];
    used[..f.params as usize].fill(true);
    for block in &mut f.blocks {
        let mut read = |op: &mut Op| {
            if let Op::V(v) = op {
                used[*v as usize] = true;
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut read));
        block.term.each_use(&mut read);
        block.insts.iter().filter_map(Inst::def).for_each(|d| used[d as usize] = true);
    }
    let mut next = 0;
    let number: Vec<V> = used
        .iter()
        .map(|used| {
            next += *used as V;
            next.saturating_sub(1)
        })
        .collect();
    if next == f.nvregs {
        return;
    }
    f.nvregs = next;
    for block in &mut f.blocks {
        let mut change = |op: &mut Op| {
            if let Op::V(v) = op {
                *v = number[*v as usize];
            }
        };
        for i in &mut block.insts {
            i.each_use(&mut change);
            if let Some(d) = i.def() {
                i.set_def(number[d as usize]);
            }
        }
        block.term.each_use(&mut change);
    }
}

fn size(f: &Func) -> usize {
    f.blocks.iter().map(|b| b.insts.len()).sum()
}

fn calls_self(f: &Func, id: usize) -> bool {
    f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i, Inst::Call(_, g, _) if *g == id))
}

fn has_loop(f: &Func) -> bool {
    let (order, idom, preds) = crate::opt3::dominators(f);
    !crate::opt3::natural_loops(f, &order, &idom, &preds).is_empty()
}

fn inline(m: &mut Module) {
    let (max_insts, max_blocks, calls) = inline_limits();
    let own: Vec<bool> = m.funcs.iter().enumerate().map(|(id, f)| calls_self(f, id)).collect();
    let small: Vec<bool> = m
        .funcs
        .iter()
        .enumerate()
        .map(|(id, f)| id != m.main && f.blocks.len() <= max_blocks && size(f) <= max_insts && !own[id])
        .collect();
    let looping: Vec<bool> = m.funcs.iter().map(|f| deep() && has_loop(f)).collect();
    let medium: Vec<bool> = m
        .funcs
        .iter()
        .enumerate()
        .map(|(id, f)| {
            let (insts, blocks) = if looping[id] { LOOP_LIMITS } else { DEEP_LIMITS };
            let suits = !looping[id] || f.name.starts_with("__") && !own[id];
            deep() && id != m.main && !small[id] && suits && size(f) <= insts && f.blocks.len() <= blocks
        })
        .collect();
    let originals = m.funcs.clone();
    for id in 0..m.funcs.len() {
        let mut budget = calls;
        let mut growth = GROWTH;
        // For each block: how many copies of functions that call themselves it is inside of, and whether it is in
        // a copy that only Hyper-O makes. A loop in there is mostly a rare path, such as moving a full list.
        let mut copies = vec![(0, false); m.funcs[id].blocks.len()];
        let mut b = 0;
        while b < m.funcs[id].blocks.len() {
            // At -O3 a call on the way to a stop is left alone: copying the failure code into every
            // check made the hot function bigger and, measured on fib, twice as slow.
            let cold = level() >= 3 && matches!(m.funcs[id].blocks[b].term, Term::Trap);
            let (depth, extra) = copies[b];
            let wanted = |g: usize| {
                (small[g] && !(extra && looping[g]) || medium[g] && size(&originals[g]) <= growth)
                    && if own[g] { depth < SELF_COPIES } else { g != id }
            };
            let found = m.funcs[id].blocks[b].insts.iter().position(|i| !cold && matches!(i, Inst::Call(_, g, _) if wanted(*g)));
            let Some(at) = found.filter(|_| budget > 0) else {
                b += 1;
                continue;
            };
            budget -= 1;
            let f = &mut m.funcs[id];
            let rest = f.blocks[b].insts.split_off(at + 1);
            let Some(Inst::Call(dst, callee, args)) = f.blocks[b].insts.pop() else { unreachable!() };
            let g = &originals[callee];
            growth -= if medium[callee] { size(g) } else { 0 };
            let inside = (depth + own[callee] as usize, extra || medium[callee]);
            let base_v = f.nvregs;
            let base_b = f.blocks.len();
            f.nvregs += g.nvregs;
            let after = base_b + g.blocks.len();
            for (i, a) in args.into_iter().enumerate() {
                f.blocks[b].insts.push(Inst::Mov(base_v + i as V, a));
            }
            let term = std::mem::replace(&mut f.blocks[b].term, Term::Jmp(base_b));
            for gb in &g.blocks {
                let mut nb = gb.clone();
                for i in &mut nb.insts {
                    i.each_use(&mut |op| shift(op, base_v));
                    if let Some(d) = i.def() {
                        i.set_def(d + base_v);
                    }
                }
                nb.term.each_use(&mut |op| shift(op, base_v));
                nb.term.each_target(&mut |t| *t += base_b);
                if let Term::Ret(v) = nb.term {
                    if let Some(d) = dst {
                        nb.insts.push(Inst::Mov(d, v));
                    }
                    nb.term = Term::Jmp(after);
                }
                f.blocks.push(nb);
                copies.push(inside);
            }
            f.blocks.push(Block { insts: rest, term });
            copies.push(copies[b]);
            b += 1;
        }
    }
}

fn shift(op: &mut Op, by: V) {
    if let Op::V(v) = op {
        *v += by;
    }
}

/// Folds constants and forwards copies. A vreg defined exactly once keeps its value everywhere;
/// others are tracked within a block.
fn propagate(f: &mut Func) {
    let mut defs = vec![0u32; f.nvregs as usize];
    for p in 0..f.params {
        defs[p as usize] += 1;
    }
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(d) = i.def() {
            defs[d as usize] += 1;
        }
    }
    let mut global: HashMap<V, i64> = HashMap::new();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Inst::Mov(d, Op::C(c)) = i
            && defs[*d as usize] == 1
        {
            global.insert(*d, *c);
        }
    }
    for block in &mut f.blocks {
        let mut known: HashMap<V, Op> = HashMap::new();
        // known sources -> vregs that mirror them, to forget them when the source changes
        let mut mirrors: HashMap<V, Vec<V>> = HashMap::new();
        let sub = |known: &HashMap<V, Op>, op: &mut Op| {
            if let Op::V(v) = *op {
                if let Some(o) = known.get(&v) {
                    *op = *o;
                } else if let Some(c) = global.get(&v) {
                    *op = Op::C(*c);
                }
            }
        };
        for i in &mut block.insts {
            i.each_use(&mut |op| sub(&known, op));
            simplify(i);
            let Some(d) = i.def() else { continue };
            known.remove(&d);
            for m in mirrors.remove(&d).unwrap_or_default() {
                if known.get(&m) == Some(&Op::V(d)) {
                    known.remove(&m);
                }
            }
            if let Inst::Mov(d, src) = i
                && *src != Op::V(*d)
            {
                known.insert(*d, *src);
                if let Op::V(s) = src {
                    mirrors.entry(*s).or_default().push(*d);
                }
            }
        }
        block.term.each_use(&mut |op| sub(&known, op));
        match &block.term {
            Term::Br(Op::C(c), a, b) => block.term = Term::Jmp(if *c != 0 { *a } else { *b }),
            Term::Br(_, a, b) if a == b => block.term = Term::Jmp(*a),
            Term::Switch(Op::C(c), cases, other) => {
                let t = cases.iter().find(|x| x.0 == *c).map_or(*other, |x| x.1);
                block.term = Term::Jmp(t);
            }
            _ => {}
        }
    }
}

fn simplify(i: &mut Inst) {
    use BinK::*;
    match *i {
        Inst::Bin(k, d, Op::C(a), Op::C(b)) => {
            if let Some(v) = k.eval(a, b) {
                *i = Inst::Mov(d, Op::C(v));
            }
        }
        Inst::Un(k, d, Op::C(a)) => *i = Inst::Mov(d, Op::C(k.eval(a))),
        // Constants go second, where the back ends can use them as immediates.
        Inst::Bin(k @ (Add | Mul | And | Or | Xor | Eq | Ne), d, a @ Op::C(_), b) => {
            *i = Inst::Bin(k, d, b, a);
            simplify(i);
        }
        Inst::Bin(Add | Sub | Or | Xor | Shl | Shr | Sar, d, a, Op::C(0)) | Inst::Bin(Mul, d, a, Op::C(1)) => {
            *i = Inst::Mov(d, a)
        }
        Inst::Bin(Mul, d, a, Op::C(c)) if c > 1 && (c as u64).is_power_of_two() => {
            *i = Inst::Bin(Shl, d, a, Op::C(c.trailing_zeros() as i64))
        }
        _ => {}
    }
}

fn clean_blocks(f: &mut Func) {
    // Skip blocks that only jump on.
    let hop: Vec<usize> = (0..f.blocks.len())
        .map(|start| {
            let mut at = start;
            for _ in 0..f.blocks.len() {
                match f.blocks[at] {
                    Block { ref insts, term: Term::Jmp(next) } if insts.is_empty() && next != at => at = next,
                    _ => break,
                }
            }
            at
        })
        .collect();
    for b in &mut f.blocks {
        b.term.each_target(&mut |t| *t = hop[*t]);
    }
    // Join a block with its only successor when it is that successor's only predecessor.
    let mut preds = vec![0u32; f.blocks.len()];
    let mut seen = vec![false; f.blocks.len()];
    let mut work = vec![0];
    seen[0] = true;
    while let Some(b) = work.pop() {
        for t in f.blocks[b].term.targets() {
            preds[t] += 1;
            if !seen[t] {
                seen[t] = true;
                work.push(t);
            }
        }
    }
    for b in 0..f.blocks.len() {
        while seen[b]
            && let Term::Jmp(t) = f.blocks[b].term
            && t != b
            && t != 0
            && preds[t] == 1
        {
            let next = std::mem::replace(&mut f.blocks[t], Block { insts: Vec::new(), term: Term::Trap });
            seen[t] = false;
            f.blocks[b].insts.extend(next.insts);
            f.blocks[b].term = next.term;
        }
    }
    // Drop what cannot be reached.
    let mut index = vec![usize::MAX; f.blocks.len()];
    let mut kept = Vec::new();
    for (i, b) in std::mem::take(&mut f.blocks).into_iter().enumerate() {
        if seen[i] {
            index[i] = kept.len();
            kept.push(b);
        }
    }
    for b in &mut kept {
        b.term.each_target(&mut |t| *t = index[*t]);
    }
    f.blocks = kept;
}

pub fn use_counts(f: &mut Func) -> Vec<u32> {
    let mut uses = vec![0u32; f.nvregs as usize];
    let mut count = |op: &mut Op| {
        if let Op::V(v) = op {
            uses[*v as usize] += 1;
        }
    };
    for b in &mut f.blocks {
        for i in &mut b.insts {
            i.each_use(&mut count);
        }
        b.term.each_use(&mut count);
    }
    uses
}

fn dead_code(f: &mut Func) {
    loop {
        let uses = use_counts(f);
        let mut changed = false;
        for b in &mut f.blocks {
            let n = b.insts.len();
            b.insts.retain(|i| !(i.is_pure() && i.def().is_some_and(|d| uses[d as usize] == 0)));
            changed |= n != b.insts.len();
        }
        if !changed {
            return;
        }
    }
}

/// `t = a + b; x = t` becomes `x = a + b` when nothing else reads `t`.
fn coalesce(f: &mut Func) {
    let uses = use_counts(f);
    for b in &mut f.blocks {
        let mut i = 1;
        while i < b.insts.len() {
            if let Inst::Mov(x, Op::V(t)) = b.insts[i]
                && uses[t as usize] == 1
                && b.insts[i - 1].def() == Some(t)
            {
                b.insts[i - 1].set_def(x);
                b.insts.remove(i);
            } else {
                i += 1;
            }
        }
    }
}

/// Removes functions nothing refers to, and the imports only they used.
pub fn prune(m: &mut Module) {
    let mut live = vec![false; m.funcs.len()];
    let mut work: Vec<usize> = std::iter::once(m.main).chain(m.overflow).chain(m.exports.iter().map(|e| e.1)).collect();
    #[cfg(feature = "hypo")]
    work.extend(m.hypo_run.iter().flat_map(|r| [r.0, r.1]));
    for &f in &work {
        live[f] = true;
    }
    let mut used_imports = vec![false; m.imports.len()];
    while let Some(f) = work.pop() {
        for i in m.funcs[f].blocks.iter().flat_map(|b| &b.insts) {
            match i {
                Inst::Call(_, g, _) | Inst::FuncAddr(_, g) => {
                    if !live[*g] {
                        live[*g] = true;
                        work.push(*g);
                    }
                }
                Inst::CallExt(_, x, _) => used_imports[*x] = true,
                _ => {}
            }
        }
    }
    let mut func_at = vec![0; m.funcs.len()];
    let mut funcs = Vec::new();
    for (i, f) in std::mem::take(&mut m.funcs).into_iter().enumerate() {
        if live[i] {
            func_at[i] = funcs.len();
            funcs.push(f);
        }
    }
    // The same symbol may be declared with several signatures: import it once.
    let mut import_at = vec![0; m.imports.len()];
    let mut imports: Vec<Import> = Vec::new();
    for (i, x) in std::mem::take(&mut m.imports).into_iter().enumerate() {
        if used_imports[i] {
            import_at[i] = imports.iter().position(|y| *y == x).unwrap_or_else(|| {
                imports.push(x);
                imports.len() - 1
            });
        }
    }
    for f in &mut funcs {
        for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
            match i {
                Inst::Call(_, g, _) | Inst::FuncAddr(_, g) => *g = func_at[*g],
                Inst::CallExt(_, x, _) => *x = import_at[*x],
                _ => {}
            }
        }
    }
    m.main = func_at[m.main];
    m.exports.iter_mut().for_each(|e| e.1 = func_at[e.1]);
    m.overflow = m.overflow.map(|f| func_at[f]);
    #[cfg(feature = "hypo")]
    {
        m.hypo_run = m.hypo_run.map(|r| (func_at[r.0], func_at[r.1]));
    }
    m.funcs = funcs;
    m.imports = imports;
    // Calls through a pointer are not followed, so what closures can recurse through is always checked.
    let pointed = |f: &Func| f.name.starts_with("lambda$") || f.name.starts_with("__promote_C");
    m.guard = (0..m.funcs.len()).map(|f| pointed(&m.funcs[f]) || recursive(m, f)).collect();
}

fn recursive(m: &Module, start: usize) -> bool {
    let mut seen = vec![false; m.funcs.len()];
    let mut work = vec![start];
    while let Some(f) = work.pop() {
        for i in m.funcs[f].blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::Call(_, g, _) = *i {
                if g == start {
                    return true;
                }
                if !seen[g] {
                    seen[g] = true;
                    work.push(g);
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_that_are_left_keep_their_order() {
        // Two parameters, of which the second is never read, then registers 5 and 9.
        let insts = vec![Inst::Bin(BinK::Add, 9, Op::V(0), Op::C(1)), Inst::Mov(5, Op::V(9))];
        let mut f = Func { name: "f".into(), params: 2, nvregs: 12, blocks: vec![Block { insts, term: Term::Ret(Op::V(5)) }] };
        renumber(&mut f);
        assert_eq!(f.nvregs, 4);
        let want = [Inst::Bin(BinK::Add, 3, Op::V(0), Op::C(1)), Inst::Mov(2, Op::V(3))];
        assert_eq!(format!("{:?}", f.blocks[0].insts), format!("{want:?}"));
        assert!(matches!(f.blocks[0].term, Term::Ret(Op::V(2))));
    }
}
