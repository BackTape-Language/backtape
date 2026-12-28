//! Hyper-O, part 4: innermost loops that calculate each element of a list by itself, two numbers at a time.
//!
//! In front of such a loop goes one `Inst::Lanes`: it does as many whole batches of trips as it can and says
//! how many trips that was. The loop as it was does the rest. A batch in which a whole number overflows is
//! left out, before anything of it is stored, so the loop as it was meets the overflow and stops there.
//!
//! This runs on the way to machine code only: nothing else ever sees `Lanes`.

use crate::ir::*;
use crate::native::overflow_check;
use crate::opt3::{dominators, natural_loops};
use std::collections::HashMap;

/// Pointers a back end has registers for.
const POINTERS: usize = 4;
/// Longer loops gain less, and would need more registers than there are.
const MOST_OPS: usize = 40;

/// What a register holds on one trip.
#[derive(Clone, Copy)]
enum Val {
    Counter,
    /// The counter times 8.
    Scaled,
    /// Not changed by the loop.
    Steady(Op),
    /// Element `counter` of the list whose elements start in this register.
    Address(V),
    /// The result of this lane operation.
    Lane(usize),
}

/// `regs` are the vector registers that may be used.
pub fn run(f: &mut Func, regs: &[u8]) {
    let (order, idom, preds) = dominators(f);
    let loops = natural_loops(f, &order, &idom, &preds);
    let mut writes = vec![0u32; f.nvregs as usize];
    let mut uses = vec![0u32; f.nvregs as usize];
    let mut elements = vec![false; f.nvregs as usize];
    for block in &mut f.blocks {
        for i in &mut block.insts {
            i.each_use(&mut |op| count(op, &mut uses));
            if let Some(d) = i.def() {
                writes[d as usize] += 1;
                elements[d as usize] = matches!(i, Inst::Load(_, _, 24, 8));
            }
        }
        block.term.each_use(&mut |op| count(op, &mut uses));
    }
    for v in 0..elements.len() {
        elements[v] &= writes[v] == 1;
    }
    for (header, body) in &loops {
        if loops.iter().any(|l| l.0 != *header && body[l.0]) {
            continue;
        }
        let Some((counter, limit, lanes, pointers)) = lanes(f, *header, body, &uses, &elements) else { continue };
        let Some(trips) = plan(&lanes.1, regs).map(|p| p.trips) else { continue };
        let first = f.nvregs;
        f.nvregs += 4 + pointers.len() as V;
        let (left, scaled, done, enough) = (first, first + 1, first + 2, first + 3);
        let mut insts = vec![Inst::Bin(BinK::Shl, scaled, Op::V(counter), Op::C(3))];
        let (mut args, ops) = lanes;
        args[0] = Op::V(left);
        for (n, base) in pointers.iter().enumerate() {
            let at = first + 4 + n as V;
            insts.push(Inst::Bin(BinK::Add, at, Op::V(*base), Op::V(scaled)));
            args[1 + n] = Op::V(at);
        }
        insts.push(Inst::Lanes(done, Box::new(Lanes { args, pointers: pointers.len(), ops })));
        insts.push(Inst::Bin(BinK::Add, counter, Op::V(counter), Op::V(done)));
        let front = f.blocks.len();
        for (b, block) in f.blocks.iter_mut().enumerate() {
            if !body.get(b).copied().unwrap_or(false) {
                block.term.each_target(&mut |t| {
                    if *t == *header {
                        *t = front;
                    }
                });
            }
        }
        // A short loop does not pay for getting ready.
        let test = vec![Inst::Bin(BinK::Sub, left, limit, Op::V(counter)), Inst::Bin(BinK::Le, enough, Op::C(trips as i64), Op::V(left))];
        f.blocks.push(Block { insts: test, term: Term::Br(Op::V(enough), front + 1, *header) });
        f.blocks.push(Block { insts, term: Term::Jmp(*header) });
    }
}

fn count(op: &Op, uses: &mut [u32]) {
    if let Op::V(v) = op {
        uses[*v as usize] += 1;
    }
}

/// The lane operations of a loop, with their arguments: the trips that are left, the pointers, then the
/// values that stay the same. Gives the counter, its limit, both of those, and the pointers.
#[allow(clippy::type_complexity)]
fn lanes(f: &mut Func, header: usize, body: &[bool], uses: &[u32], elements: &[bool]) -> Option<(V, Op, (Vec<Op>, Vec<LaneOp>), Vec<V>)> {
    let members: Vec<usize> = (0..body.len()).filter(|b| body[*b]).collect();
    let mut written = vec![false; f.nvregs as usize];
    for d in members.iter().flat_map(|b| &f.blocks[*b].insts).filter_map(Inst::def) {
        written[d as usize] = true;
    }
    let steady = |op: Op| matches!(op, Op::V(v) if !written[v as usize]) || matches!(op, Op::C(_));
    let [Inst::Bin(BinK::Lt, test, Op::V(counter), limit)] = f.blocks[header].insts[..] else { return None };
    let Term::Br(Op::V(t), first, leave) = f.blocks[header].term else { return None };
    if t != test || !body[first] || body[leave] || !steady(limit) || first == header {
        return None;
    }

    let mut vals: HashMap<V, Val> = HashMap::from([(counter, Val::Counter)]);
    let (mut ops, mut pointers, mut same) = (Vec::new(), Vec::<V>::new(), Vec::<Op>::new());
    let (mut loaded, mut stored) = (false, false);
    let mut b = first;
    let mut seen = 1;
    'trip: loop {
        seen += 1;
        let block = &f.blocks[b];
        let (checked, next) = match block.term {
            Term::Jmp(t) => (0, t),
            Term::Br(_, good, bad) if !body[bad] && matches!(f.blocks[bad].term, Term::Trap) => (overflow_check(block, uses)?, good),
            _ => return None,
        };
        let plain = block.insts.len() - checked.saturating_sub(1);
        for (n, inst) in block.insts[..plain].iter().enumerate() {
            let val = |op: Op| match op {
                Op::V(v) if written[v as usize] => vals.get(&v).copied(),
                _ => Some(Val::Steady(op)),
            };
            let mut lane = |v: Val, ops: &mut Vec<LaneOp>| match v {
                Val::Lane(n) => Some(n),
                Val::Steady(op) => {
                    let n = same.iter().position(|s| *s == op).unwrap_or_else(|| {
                        same.push(op);
                        same.len() - 1
                    });
                    Some(ops.iter().position(|o| *o == LaneOp::Same(n)).unwrap_or_else(|| {
                        ops.push(LaneOp::Same(n));
                        ops.len() - 1
                    }))
                }
                _ => None,
            };
            let mut pointer = |base: V| {
                pointers.iter().position(|p| *p == base).unwrap_or_else(|| {
                    pointers.push(base);
                    pointers.len() - 1
                })
            };
            let (d, made) = match *inst {
                Inst::Bin(BinK::Add, d, Op::V(c), Op::C(1)) if d == counter && c == counter => {
                    // The end of a trip.
                    if next != header || n + 1 != block.insts.len() {
                        return None;
                    }
                    break 'trip;
                }
                Inst::Mov(d, op) => (d, val(op)?),
                Inst::Load(d, at, 0, 8) => {
                    // A list may have two names, so what was stored on this trip may be read again.
                    let Val::Address(base) = val(at)? else { return None };
                    if stored {
                        return None;
                    }
                    loaded = true;
                    ops.push(LaneOp::Load(pointer(base)));
                    (d, Val::Lane(ops.len() - 1))
                }
                Inst::Store(at, 0, v, 8) => {
                    let Val::Address(base) = val(at)? else { return None };
                    let v = lane(val(v)?, &mut ops)?;
                    stored = true;
                    ops.push(LaneOp::Store(pointer(base), v));
                    continue;
                }
                Inst::Un(k, d, a) => {
                    let a = val(a)?;
                    let a = lane(a, &mut ops)?;
                    let sign = |ops: &mut Vec<LaneOp>, lane: &mut dyn FnMut(Val, &mut Vec<LaneOp>) -> Option<usize>, k, c| {
                        let c = lane(Val::Steady(Op::C(c)), ops)?;
                        Some(LaneOp::Bin(k, a, c))
                    };
                    let op = match k {
                        UnK::FSqrt => LaneOp::Sqrt(a),
                        UnK::FNeg => sign(&mut ops, &mut lane, BinK::Xor, i64::MIN)?,
                        UnK::FAbs => sign(&mut ops, &mut lane, BinK::And, i64::MAX)?,
                        UnK::Not => sign(&mut ops, &mut lane, BinK::Xor, -1)?,
                        _ => return None,
                    };
                    ops.push(op);
                    (d, Val::Lane(ops.len() - 1))
                }
                Inst::Bin(k, d, a, b) => {
                    use BinK::*;
                    let made = match (k, val(a)?, val(b)?) {
                        (Shl, Val::Counter, Val::Steady(Op::C(3))) => Val::Scaled,
                        (Add, Val::Steady(Op::V(base)), Val::Scaled) | (Add, Val::Scaled, Val::Steady(Op::V(base))) if elements[base as usize] => {
                            Val::Address(base)
                        }
                        (Shl | Shr, x, Val::Steady(Op::C(by @ 1..=63))) => {
                            let x = lane(x, &mut ops)?;
                            ops.push(LaneOp::Shift(k, x, by as u8));
                            Val::Lane(ops.len() - 1)
                        }
                        (Add | Sub | And | Or | Xor | FAdd | FSub | FMul | FDiv, x, y) => {
                            let (x, y) = (lane(x, &mut ops)?, lane(y, &mut ops)?);
                            ops.push(LaneOp::Bin(k, x, y));
                            let r = ops.len() - 1;
                            if checked > 0 && n + 1 == plain {
                                // Negative where it overflowed.
                                let (p, q) = if k == Add { ((x, r), (y, r)) } else { ((x, y), (x, r)) };
                                ops.push(LaneOp::Bin(Xor, p.0, p.1));
                                ops.push(LaneOp::Bin(Xor, q.0, q.1));
                                ops.push(LaneOp::Bin(And, r + 1, r + 2));
                                ops.push(LaneOp::Check(r + 3));
                            }
                            Val::Lane(r)
                        }
                        _ => return None,
                    };
                    (d, made)
                }
                _ => return None,
            };
            vals.insert(d, made);
        }
        // What only the test uses is not kept.
        for d in block.insts[plain..].iter().filter_map(Inst::def) {
            vals.remove(&d);
        }
        if !body[next] || next == header || seen > members.len() {
            return None;
        }
        b = next;
    }
    if !loaded || !stored || seen != members.len() || ops.len() > MOST_OPS || pointers.len() > POINTERS {
        return None;
    }
    // Nothing the loop makes may be needed by a later trip or behind the loop, except the counter.
    let live = live_in(f);
    let kept = |b: usize| (0..written.len()).any(|v| v != counter as usize && written[v] && live[b][v / 64] >> (v % 64) & 1 != 0);
    if kept(header) || kept(leave) {
        return None;
    }
    let args = vec![Op::C(0); 1 + pointers.len()].into_iter().chain(same).collect();
    Some((counter, limit, (args, ops), pointers))
}

/// For each block, the registers whose value it or what follows still reads.
pub fn live_in(f: &mut Func) -> Vec<Vec<u64>> {
    let words = (f.nvregs as usize).div_ceil(64).max(1);
    let mut live = vec![vec![0u64; words]; f.blocks.len()];
    loop {
        let mut changed = false;
        for b in (0..f.blocks.len()).rev() {
            let mut now = vec![0u64; words];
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
            for i in block.insts.iter_mut().rev() {
                if let Some(d) = i.def() {
                    now[d as usize / 64] &= !(1 << (d % 64));
                }
                i.each_use(&mut |op| read(&mut now, op));
            }
            if now != live[b] {
                live[b] = now;
                changed = true;
            }
        }
        if !changed {
            return live;
        }
    }
}

/// One vector instruction. Registers are the back end's own numbers; offsets are in bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Load { d: u8, pointer: usize, offset: u32 },
    Store { s: u8, pointer: usize, offset: u32 },
    /// `d` is never `b`, unless it is `a` as well.
    Bin { k: BinK, d: u8, a: u8, b: u8 },
    Shift { k: BinK, d: u8, a: u8, by: u8 },
    Sqrt { d: u8, a: u8 },
    Mov { d: u8, a: u8 },
    /// Fetches a value that waits in memory.
    Fill { d: u8, place: usize },
    /// All bits where it is true. `d` is not `b`.
    Cmp { k: BinK, d: u8, a: u8, b: u8 },
    /// `d` becomes `a` where the mask `m` is set.
    Pick { d: u8, a: u8, m: u8 },
    /// Leave the batch if either number in `a` is negative. May change `a`.
    Check { a: u8 },
}

pub struct Plan {
    /// Registers to fill once with an argument that stays the same, counted behind the pointers.
    pub same: Vec<(u8, usize)>,
    pub steps: Vec<Step>,
    /// How many trips one batch is.
    pub trips: u32,
}

/// Gives out registers, for the biggest batch they are enough for.
pub fn plan(ops: &[LaneOp], regs: &[u8]) -> Option<Plan> {
    [4, 2, 1].into_iter().find_map(|copies| plan_for(ops, regs, copies))
}

fn plan_for(ops: &[LaneOp], regs: &[u8], copies: u32) -> Option<Plan> {
    let mut free: Vec<u8> = regs.iter().rev().copied().collect();
    let mut last = vec![0; ops.len()];
    for (n, op) in ops.iter().enumerate() {
        match *op {
            LaneOp::Bin(_, a, b) => (last[a], last[b]) = (n, n),
            LaneOp::Shift(_, a, _) | LaneOp::Sqrt(a) | LaneOp::Check(a) => last[a] = n,
            LaneOp::Store(_, a) => last[a] = usize::MAX,
            LaneOp::Load(_) | LaneOp::Same(_) => {}
        }
    }
    let mut reg = vec![None; ops.len()];
    let mut same = Vec::new();
    for (n, op) in ops.iter().enumerate() {
        if let LaneOp::Same(arg) = *op {
            let r = free.pop()?;
            reg[n] = Some(r);
            same.push((r, arg));
            last[n] = usize::MAX;
        }
    }
    let (mut steps, mut stores, mut bad) = (Vec::new(), Vec::new(), None);
    for copy in 0..copies {
        let offset = copy * 16;
        for (n, op) in ops.iter().enumerate() {
            let used: Vec<usize> = match *op {
                LaneOp::Same(_) => continue,
                LaneOp::Load(pointer) => {
                    let d = free.pop()?;
                    reg[n] = Some(d);
                    steps.push(Step::Load { d, pointer, offset });
                    vec![]
                }
                LaneOp::Bin(k, a, b) => {
                    let d = free.pop()?;
                    reg[n] = Some(d);
                    steps.push(Step::Bin { k, d, a: reg[a]?, b: reg[b]? });
                    vec![a, b]
                }
                LaneOp::Shift(k, a, by) => {
                    let d = free.pop()?;
                    reg[n] = Some(d);
                    steps.push(Step::Shift { k, d, a: reg[a]?, by });
                    vec![a]
                }
                LaneOp::Sqrt(a) => {
                    let d = free.pop()?;
                    reg[n] = Some(d);
                    steps.push(Step::Sqrt { d, a: reg[a]? });
                    vec![a]
                }
                LaneOp::Check(a) => match bad {
                    // `a` is made for the check alone, so its register can collect the others.
                    None => {
                        bad = reg[a];
                        reg[a] = None;
                        vec![]
                    }
                    Some(all) => {
                        steps.push(Step::Bin { k: BinK::Or, d: all, a: all, b: reg[a]? });
                        vec![a]
                    }
                },
                LaneOp::Store(pointer, a) => {
                    stores.push(Step::Store { s: reg[a]?, pointer, offset });
                    vec![]
                }
            };
            // A result nothing reads gives its register back at once.
            let unread = !matches!(op, LaneOp::Check(_) | LaneOp::Store(..)) && last[n] == 0;
            for v in used.into_iter().chain(unread.then_some(n)) {
                if (last[v] == n || v == n)
                    && let Some(r) = reg[v].take()
                {
                    free.push(r);
                }
            }
        }
    }
    if let Some(a) = bad {
        steps.push(Step::Check { a });
    }
    steps.extend(stores);
    Some(Plan { same, steps, trips: copies * 2 })
}
