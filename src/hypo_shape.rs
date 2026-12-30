//! Hyper-O, part 1: the shape of a function. None of these change a result, a stop message, or its line.
//!
//! `own_returns` gives a path that only has to return its own `return`, so that a function whose first test
//! ends it needs no frame there. `overwritten` drops what is written and never read. `turn_loops` puts the
//! test of a loop at its end, which saves a jump on every trip.

use crate::native::live_in;
use crate::ir::*;
use crate::opt3::{dominates, dominators};

/// How much a copied block may hold, besides its jump.
const COPIED_INSTS: usize = 8;

pub fn run(m: &mut Module) {
    for f in &mut m.funcs {
        own_returns(f);
        overwritten(f);
    }
}

fn own_returns(f: &mut Func) {
    // Each round reaches one block further back.
    for _ in 0..3 {
        let short: Vec<bool> = f.blocks.iter().map(|b| matches!(b.term, Term::Ret(_)) && b.insts.len() <= 2 && b.insts.iter().all(Inst::is_pure)).collect();
        for b in 0..f.blocks.len() {
            if let Term::Jmp(t) = f.blocks[b].term
                && t != b
                && short[t]
            {
                let Block { insts, term } = f.blocks[t].clone();
                f.blocks[b].insts.extend(insts);
                f.blocks[b].term = term;
            }
        }
    }
}

fn overwritten(f: &mut Func) {
    let live = live_in(f);
    for b in 0..f.blocks.len() {
        let mut now = vec![0u64; live[b].len()];
        for t in f.blocks[b].term.targets() {
            now.iter_mut().zip(&live[t]).for_each(|(a, b)| *a |= b);
        }
        let read = |now: &mut Vec<u64>, op: &Op| {
            if let Op::V(v) = op {
                now[*v as usize / 64] |= 1 << (v % 64);
            }
        };
        let block = &mut f.blocks[b];
        block.term.each_use(&mut |op| read(&mut now, op));
        let mut kept = Vec::with_capacity(block.insts.len());
        for mut i in std::mem::take(&mut block.insts).into_iter().rev() {
            if let Some(d) = i.def() {
                let (word, bit) = (d as usize / 64, 1 << (d % 64));
                if now[word] & bit == 0 && i.is_pure() {
                    continue;
                }
                now[word] &= !bit;
            }
            i.each_use(&mut |op| read(&mut now, op));
            kept.push(i);
        }
        kept.reverse();
        block.insts = kept;
    }
}

/// Runs last: the other parts look for loops with their test in front.
pub fn turn_loops(f: &mut Func) {
    let live = live_in(f);
    let (_, idom, _) = dominators(f);
    for b in 0..f.blocks.len() {
        let Term::Jmp(header) = f.blocks[b].term else { continue };
        if !matches!(f.blocks[header].term, Term::Br(..)) {
            continue;
        }
        // A jump to a block that every way here has passed is the end of a loop.
        if !dominates(&idom, header, b) || !short(&f.blocks[header]) {
            continue;
        }
        let copy = copied(f, &live, header);
        f.blocks[b].insts.extend(copy.insts);
        f.blocks[b].term = copy.term;
    }
}

/// The same for `blocks`, which end in a jump to what follows an `if`.
pub fn go_on(f: &mut Func, blocks: &[usize]) {
    let live = live_in(f);
    for &b in blocks {
        if let Term::Jmp(next) = f.blocks[b].term
            && next != b
            && short(&f.blocks[next])
        {
            let copy = copied(f, &live, next);
            f.blocks[b].insts.extend(copy.insts);
            f.blocks[b].term = copy.term;
        }
    }
}

fn short(block: &Block) -> bool {
    block.insts.len() <= COPIED_INSTS && !block.insts.iter().any(|i| i.is_call() || i.is_lanes())
}

fn copied(f: &mut Func, live: &[Vec<u64>], from: usize) -> Block {
    let mut copy = f.blocks[from].clone();
    // What only the test reads gets a register of its own in the copy, so that it still has one use.
    for at in 0..copy.insts.len() {
        let Some(d) = copy.insts[at].def() else { continue };
        // A register that an earlier copy got is not in the table: only its own block reads it.
        let read_later = |to: usize| live[to].get(d as usize / 64).is_some_and(|w| w & 1 << (d % 64) != 0);
        if copy.term.targets().any(read_later) || copy.insts[at + 1..].iter().any(|i| i.def() == Some(d)) {
            continue;
        }
        let own = f.nvregs;
        f.nvregs += 1;
        copy.insts[at].set_def(own);
        let mut rename = |op: &mut Op| {
            if *op == Op::V(d) {
                *op = Op::V(own);
            }
        };
        copy.insts[at + 1..].iter_mut().for_each(|i| i.each_use(&mut rename));
        copy.term.each_use(&mut rename);
    }
    copy
}
