//! Hyper-O, part 6: a function that only calculates, and calls itself at least twice, remembers its answers.
//!
//! Each such function has a table of a fixed size, where a new answer takes the place of an old one. An
//! answer is only used where the stack is no deeper than where it was worked out: a program that runs out
//! of stack without the table then does so with it. Only the main thread uses the tables. A function that
//! finds too few of its answers stops looking: from there on an untouched copy of it does the work.
//!
//! This runs on the way to machine code only, for programs and not for libraries, which other threads call.

use crate::compile::Target;
use crate::ir::*;
use crate::native::{STACK_FLOOR, stack_budget};
use crate::opt3::{dominates, dominators, natural_loops};

/// Answers a table has room for, as a power of two.
const SIZE_BITS: i64 = 14;
/// Each table takes 512 KB or 1 MB once it is full.
const MOST_TABLES: usize = 8;
const MOST_PARAMS: u32 = 6;
/// Misses before a function gives up; each answer found makes up for `WORTH` of them.
const PATIENCE: i64 = 4096;
const WORTH: i64 = 4;
/// 2^64 divided by the golden ratio: spreads numbers that are close together.
const SPREAD: i64 = 0x9E37_79B9_7F4A_7C15_u64 as i64;

// A place in the table: the stack where the answer was worked out, the answer, the parameters.
const STACK: i64 = 0;
const ANSWER: i64 = 8;
const PARAMS: i64 = 16;

pub fn run(m: &mut Module, target: Target) {
    if !m.exports.is_empty() {
        return;
    }
    let threads = m.funcs.iter().any(|f| f.name == "__thread_entry").then(|| stack_budget(target));
    let mut tables = 0;
    for id in 0..m.funcs.len() {
        if tables < MOST_TABLES && id != m.main && only_calculates(&m.funcs[id], id) {
            let plain = m.funcs.len();
            let mut copy = m.funcs[id].clone();
            for i in copy.blocks.iter_mut().flat_map(|b| &mut b.insts) {
                if let Inst::Call(_, g, _) = i
                    && *g == id
                {
                    *g = plain;
                }
            }
            m.funcs.push(copy);
            m.guard.push(m.guard[id]);
            let f = &mut m.funcs[id];
            let shift = if f.params <= 2 { 5 } else { 6 };
            // The first word counts the misses.
            let at = m.bss.next_multiple_of(64);
            m.bss = at + 64 + (1 << (SIZE_BITS + shift));
            remember(f, id, plain, Table { at, shift, threads });
            tables += 1;
        }
    }
}

struct Table {
    at: u32,
    /// The size of a place, as a power of two.
    shift: i64,
    /// How big the main stack is, if the program has other threads.
    threads: Option<i64>,
}

/// Whether the answer depends on the parameters alone and nothing else happens, except that it may stop.
fn only_calculates(f: &Func, id: usize) -> bool {
    let mut calls = 0;
    (1..=MOST_PARAMS).contains(&f.params)
        && f.blocks.iter().filter(|b| !matches!(b.term, Term::Trap)).all(|b| {
            b.insts.iter().all(|i| match i {
                Inst::Mov(..) | Inst::Bin(..) | Inst::Un(..) => i.def().is_none_or(|d| d >= f.params),
                Inst::Call(Some(d), g, _) if *g == id => {
                    calls += 1;
                    *d >= f.params
                }
                _ => false,
            })
        })
        && calls >= 2
}

/// Writes instructions into one block after another.
struct Writer<'a> {
    f: &'a mut Func,
    insts: Vec<Inst>,
}

impl Writer<'_> {
    fn reg(&mut self) -> V {
        self.f.nvregs += 1;
        self.f.nvregs - 1
    }

    fn bin(&mut self, k: BinK, a: Op, b: Op) -> Op {
        let d = self.reg();
        self.insts.push(Inst::Bin(k, d, a, b));
        Op::V(d)
    }

    fn load(&mut self, at: Op, offset: i64) -> Op {
        let d = self.reg();
        self.insts.push(Inst::Load(d, at, offset, 8));
        Op::V(d)
    }

    fn address(&mut self, of: u32) -> Op {
        let d = self.reg();
        self.insts.push(Inst::Bss(d, of));
        Op::V(d)
    }

    fn entry(&mut self) -> Op {
        let d = self.reg();
        self.insts.push(Inst::Entry(d));
        Op::V(d)
    }

    /// Whether to use the table: the misses so far, and the test.
    fn usable(&mut self, t: &Table) -> (Op, Op) {
        let at = self.address(t.at);
        let misses = self.load(at, 0);
        let mut ok = self.bin(BinK::Lt, misses, Op::C(PATIENCE));
        if let Some(size) = t.threads {
            let floor = self.address(STACK_FLOOR);
            let floor = self.load(floor, 0);
            let here = self.entry();
            let above = self.bin(BinK::Sub, here, floor);
            let main = self.bin(BinK::ULt, above, Op::C(size));
            ok = self.bin(BinK::And, ok, main);
        }
        (misses, ok)
    }

    /// The place for these parameters.
    fn place(&mut self, t: &Table) -> Op {
        let mut mixed = Op::C(0);
        for p in 0..self.f.params {
            let sum = if p == 0 { Op::V(p) } else { self.bin(BinK::Add, mixed, Op::V(p)) };
            mixed = self.bin(BinK::Mul, sum, Op::C(SPREAD));
        }
        let number = self.bin(BinK::Shr, mixed, Op::C(64 - SIZE_BITS));
        let offset = self.bin(BinK::Shl, number, Op::C(t.shift));
        let first = self.address(t.at + 64);
        self.bin(BinK::Add, first, offset)
    }

    fn take(&mut self) -> Vec<Inst> {
        std::mem::take(&mut self.insts)
    }
}

fn remember(f: &mut Func, id: usize, plain: usize, t: Table) {
    // The table is asked in front of all calls, behind the quick ways out.
    let (order, idom, preds) = dominators(f);
    let calling: Vec<usize> = order.iter().copied().filter(|&b| f.blocks[b].insts.iter().any(|i| matches!(i, Inst::Call(_, g, _) if *g == id))).collect();
    let loops = natural_loops(f, &order, &idom, &preds);
    let mut ask = calling[0];
    while ask != 0 && (!calling.iter().all(|&b| dominates(&idom, ask, b)) || loops.iter().any(|l| l.1[ask])) {
        ask = idom[ask];
    }
    // The answers behind it are kept.
    let mut behind = vec![false; f.blocks.len()];
    let mut next = vec![ask];
    while let Some(b) = next.pop() {
        if !std::mem::replace(&mut behind[b], true) {
            next.extend(f.blocks[b].term.targets());
        }
    }
    let ends: Vec<(usize, Op)> = (0..behind.len()).filter(|b| behind[*b]).filter_map(|b| if let Term::Ret(v) = f.blocks[b].term { Some((b, v)) } else { None }).collect();
    let params = f.params;
    let mut w = Writer { f, insts: Vec::new() };
    for (b, answer) in ends {
        let place = w.place(&t);
        let here = w.entry();
        w.insts.push(Inst::Store(place, STACK, here, 8));
        w.insts.push(Inst::Store(place, ANSWER, answer, 8));
        for p in 0..params {
            w.insts.push(Inst::Store(place, PARAMS + p as i64 * 8, Op::V(p), 8));
        }
        let keep = w.take();
        w.f.blocks[b].insts.extend(keep);
    }

    let first = w.f.blocks.len();
    let (look, found, missed, work, give_up) = (first, first + 1, first + 2, first + 3, first + 4);
    let (misses, ok) = w.usable(&t);
    let test = w.take();
    let place = w.place(&t);
    let mut different = None;
    for p in 0..params {
        let kept = w.load(place, PARAMS + p as i64 * 8);
        let other = w.bin(BinK::Xor, kept, Op::V(p));
        different = Some(different.map_or(other, |d| w.bin(BinK::Or, d, other)));
    }
    let same = w.bin(BinK::Eq, different.unwrap(), Op::C(0));
    // Addresses go down as the stack gets deeper. An empty place has 0, which fails this too.
    let stack = w.load(place, STACK);
    let here = w.entry();
    let above = w.bin(BinK::Sub, here, stack);
    let no_deeper = w.bin(BinK::ULt, above, here);
    let hit = w.bin(BinK::And, same, no_deeper);
    let looking = w.take();
    let answer = w.load(place, ANSWER);
    let count = w.address(t.at);
    let fewer = w.bin(BinK::Sub, misses, Op::C(WORTH));
    w.insts.push(Inst::Store(count, 0, fewer, 8));
    let finding = w.take();
    let count = w.address(t.at);
    let more = w.bin(BinK::Add, misses, Op::C(1));
    w.insts.push(Inst::Store(count, 0, more, 8));
    let missing = w.take();
    let answer_of_plain = w.reg();
    w.insts.push(Inst::Call(Some(answer_of_plain), plain, (0..params).map(Op::V).collect()));
    let giving_up = w.take();
    let old = std::mem::replace(&mut f.blocks[ask], Block { insts: test, term: Term::Br(ok, look, give_up) });
    f.blocks.push(Block { insts: looking, term: Term::Br(hit, found, missed) });
    f.blocks.push(Block { insts: finding, term: Term::Ret(answer) });
    f.blocks.push(Block { insts: missing, term: Term::Jmp(work) });
    f.blocks.push(old);
    f.blocks.push(Block { insts: giving_up, term: Term::Ret(Op::V(answer_of_plain)) });
}
