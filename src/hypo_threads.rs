//! Hyper-O, part 3: a `for` loop whose trips do not need each other runs on all cores.
//!
//! Such a loop only calculates and reads. What it hands on is totals and "the best so far and where it was".
//! The trips are cut into slices, and a copy of the loop does each slice (`slice`). Where a trip would stop
//! the program, the slice ends in front of that trip. The slices are then put together in order, up to the
//! first one that did not reach its end, and the loop itself goes on from there: it stops the program as it
//! always did, or finds that nothing is left.
//!
//! `__hypo_run` in the prelude does the first trips alone and starts threads if the rest is enough work.

use crate::ir::*;
use crate::opt3::{dominates, dominators, natural_loops};

/// Steps worth starting threads for. The same number is in the prelude.
const ENOUGH: i64 = 8_000_000;
/// Steps between two looks at whether an earlier slice stopped. The same number is in the prelude.
const LOOK: i64 = 1 << 20;
/// Word 63 of the runtime's memory: some loop is on all cores now.
const BUSY: u32 = 63 * 8;

// The area: what the slices need to know, five words for the prelude, the slots.
const MOST_KNOWN: usize = 40;
const SLOTS: i64 = 384;
const SLOT: i64 = 128;
const MOST_SLOTS: u32 = 64 * 8 + 1;
// A slot: the next trip, the end, the steps, the state, its number, the area, what the loop hands on.
const NEXT: i64 = 0;
const END: i64 = 8;
const STEPS: i64 = 16;
const STATE: i64 = 24;
const HANDED: i64 = 48;
const MOST_HANDED: usize = 10;
const FINISHED: i64 = 1;
const STOPPED: i64 = 2;

pub fn run(m: &mut Module) {
    let Some((driver, go_on)) = m.hypo_run.take() else { return };
    let mut area = None;
    for id in 0..m.funcs.len() {
        // The runtime's own loops are short.
        if m.funcs[id].name.starts_with("__") {
            continue;
        }
        let mut seen = Vec::new();
        while let Some(plan) = find(&mut m.funcs[id], &mut seen) {
            let area = *area.get_or_insert_with(|| {
                let at = m.bss.next_multiple_of(128);
                m.bss = at + SLOTS as u32 + SLOT as u32 * MOST_SLOTS;
                at
            });
            let copy = slice(&m.funcs[id], &plan, go_on);
            m.funcs.push(copy);
            m.guard.push(false);
            // One word for each loop with loops inside: how many trips are worth it.
            let word = (!plan.innermost).then(|| {
                m.bss += 8;
                m.bss - 8
            });
            let copy = m.funcs.len() - 1;
            share(&mut m.funcs[id], &plan, copy, driver, area, word);
        }
    }
}

/// A register that lives from one trip to the next.
enum Kind {
    /// `ranged`: if the program checks for overflow, every register that holds the total on its way.
    Sum { ranged: Vec<V> },
    /// Replaced if the comparison holds, together with others.
    Best { compare: BinK, best_first: bool, with: Vec<V> },
}

struct Plan {
    head: usize,
    body: usize,
    inside: Vec<bool>,
    /// Loops in it, itself too: where they start and the steps of one trip without the loops inside.
    heads: Vec<(usize, i64)>,
    innermost: bool,
    counter: V,
    limit: Op,
    handed: Vec<(V, Kind)>,
    known: Vec<V>,
}

impl Plan {
    /// Everything that is handed on, in the order of the slot.
    fn slots(&self) -> Vec<V> {
        let mut out = Vec::new();
        for (v, kind) in &self.handed {
            out.push(*v);
            if let Kind::Best { with, .. } = kind {
                out.extend(with);
            }
        }
        out
    }
}

fn find(f: &mut Func, seen: &mut Vec<usize>) -> Option<Plan> {
    let (order, idom, preds) = dominators(f);
    let mut loops = natural_loops(f, &order, &idom, &preds);
    loops.sort_by_key(|l| std::cmp::Reverse(l.1.iter().filter(|b| **b).count()));
    let live = crate::hypo_simd::live_in(f);
    for (head, inside) in &loops {
        if seen.contains(head) {
            continue;
        }
        seen.push(*head);
        if let Some(plan) = plan(f, *head, inside, &loops, &idom, &preds, &live[*head]) {
            seen.extend(plan.heads.iter().map(|h| h.0));
            return Some(plan);
        }
    }
    None
}

fn plan(f: &mut Func, head: usize, inside: &[bool], loops: &[(usize, Vec<bool>)], idom: &[usize], preds: &[Vec<usize>], live: &[u64]) -> Option<Plan> {
    let ([Inst::Bin(BinK::Lt, c, Op::V(counter), limit)], Term::Br(Op::V(asked), body, exit)) = (&f.blocks[head].insts[..], &f.blocks[head].term) else { return None };
    let (counter, limit, body, exit) = (*counter, *limit, *body, *exit);
    if c != asked || !inside[body] || inside[exit] || limit == Op::V(counter) {
        return None;
    }
    let blocks: Vec<usize> = (0..f.blocks.len()).filter(|b| inside[*b]).collect();
    let traps = |b: usize| matches!(f.blocks[b].term, Term::Trap);
    for &b in &blocks {
        let block = &f.blocks[b];
        let calm = block.insts.iter().all(|i| matches!(i, Inst::Mov(..) | Inst::Bin(..) | Inst::Un(..) | Inst::Load(..) | Inst::Bss(..) | Inst::Data(..)));
        let stays = matches!(block.term, Term::Jmp(_) | Term::Br(..)) && block.term.targets().iter().all(|&t| inside[t] || traps(t) || (b == head && t == exit));
        if !calm || !stays {
            return None;
        }
    }

    let n = f.nvregs as usize;
    let mut facts = Facts { defs: vec![Vec::new(); n], uses: vec![0; n], live: live.to_vec(), preds };
    for &b in &blocks {
        for (at, i) in f.blocks[b].insts.clone().iter_mut().enumerate() {
            i.each_use(&mut |op| if let Op::V(v) = op { facts.uses[*v as usize] += 1 });
            if let Some(d) = i.def() {
                facts.defs[d as usize].push((b, at));
            }
        }
        f.blocks[b].term.clone().each_use(&mut |op| if let Op::V(v) = op { facts.uses[*v as usize] += 1 });
    }
    if let Op::V(l) = limit
        && !facts.defs[l as usize].is_empty()
    {
        return None;
    }

    // The counter goes up by one, once on every trip.
    let [(b, at)] = facts.defs[counter as usize][..] else { return None };
    let by_one = |i: &Inst| matches!(i, Inst::Bin(BinK::Add, _, Op::V(v), Op::C(1)) if *v == counter);
    let up = match &f.blocks[b].insts[at] {
        Inst::Mov(_, Op::V(t)) => matches!(facts.defs[*t as usize][..], [(tb, ta)] if tb == b && ta < at && by_one(&f.blocks[tb].insts[ta])),
        i => by_one(i),
    };
    let in_inner = |b: usize| loops.iter().any(|l| l.0 != head && inside[l.0] && l.1[b]);
    if !up || in_inner(b) || preds[head].iter().any(|&p| inside[p] && !dominates(idom, b, p)) {
        return None;
    }

    // Everything else that lives on has to be a total or a best so far.
    let lives: Vec<V> = (0..n as V).filter(|&v| v != counter && facts.carried(v)).collect();
    let mut handed = Vec::new();
    let mut updates = Vec::new();
    let mut rest = Vec::new();
    for &v in &lives {
        if let Some(ranged) = facts.sum(f, &blocks, v) {
            handed.push((v, Kind::Sum { ranged }));
        } else if let Some((compare, best_first, at)) = facts.best(f, v) {
            updates.push((at, handed.len()));
            handed.push((v, Kind::Best { compare, best_first, with: Vec::new() }));
        } else {
            rest.push(v);
        }
    }
    for v in rest {
        let at = facts.defs[v as usize][0].0;
        let &(_, best) = updates.iter().find(|u| u.0 == at)?;
        if facts.uses[v as usize] != 0 || facts.defs[v as usize].iter().any(|d| d.0 != at) {
            return None;
        }
        if let Kind::Best { with, .. } = &mut handed[best].1 {
            with.push(v);
        }
    }
    let known: Vec<V> = (0..n as V)
        .filter(|&v| v != counter && facts.lives(v))
        .filter(|&v| if facts.defs[v as usize].is_empty() { facts.uses[v as usize] > 0 && Op::V(v) != limit } else { !handed.iter().any(|(h, k)| *h == v && matches!(k, Kind::Sum { .. })) })
        .chain(if let Op::V(l) = limit { (facts.uses[l as usize] > 1).then_some(l) } else { None })
        .collect();
    let heads: Vec<(usize, i64)> = loops
        .iter()
        .filter(|l| inside[l.0])
        .map(|l| {
            let own = |b: &usize| l.1[*b] && !loops.iter().any(|k| k.0 != l.0 && l.1[k.0] && k.1[*b]);
            (l.0, blocks.iter().filter(|b| own(b)).map(|b| f.blocks[*b].insts.len() as i64 + 1).sum())
        })
        .collect();
    let plan = Plan { head, body, inside: inside.to_vec(), innermost: heads.len() == 1, heads, counter, limit, handed, known };
    (lives.len() <= MOST_HANDED && plan.known.len() <= MOST_KNOWN).then_some(plan)
}

/// What the loop does with each register.
struct Facts<'a> {
    defs: Vec<Vec<(usize, usize)>>,
    uses: Vec<u32>,
    live: Vec<u64>,
    preds: &'a [Vec<usize>],
}

impl Facts<'_> {
    fn lives(&self, v: V) -> bool {
        self.live[v as usize / 64] >> (v % 64) & 1 != 0
    }

    /// Set by a trip and needed after it.
    fn carried(&self, v: V) -> bool {
        self.lives(v) && !self.defs[v as usize].is_empty()
    }

    /// Set in one place, and nothing outside this trip sees it.
    fn passing(&self, v: V) -> bool {
        self.defs[v as usize].len() == 1 && !self.lives(v)
    }

    /// Follows the value that the instruction at `(b, at)` gives the total `c` back to `c` itself, over
    /// additions only. Adds the places it passes to `fine`, and the totals in between to `totals`.
    fn chain(&self, f: &Func, c: V, (b, at): (usize, usize), fine: &mut Vec<(usize, usize)>, totals: &mut Vec<V>) -> Option<()> {
        fine.push((b, at));
        let from = match f.blocks[b].insts[at] {
            Inst::Bin(BinK::Add, _, x, y) if x == Op::V(c) || y == Op::V(c) => return Some(()),
            Inst::Bin(BinK::Sub, _, x, _) if x == Op::V(c) => return Some(()),
            Inst::Bin(BinK::Add, _, x, y) => [Some(x), Some(y)],
            Inst::Bin(BinK::Sub, _, x, _) => [Some(x), None],
            Inst::Mov(_, x) => [Some(x), None],
            _ => return None,
        };
        for op in from.into_iter().flatten() {
            let Op::V(t) = op else { continue };
            if t == c || !self.passing(t) || !self.unchanged(f, c, t, (b, at)) {
                continue;
            }
            let (places, known) = (fine.len(), totals.len());
            totals.push(t);
            if self.chain(f, c, self.defs[t as usize][0], fine, totals).is_some() {
                return Some(());
            }
            fine.truncate(places);
            totals.truncate(known);
        }
        None
    }

    /// Whether the only way from where `t` is set to `(b, at)` does not set `c`, except to `t`.
    fn unchanged(&self, f: &Func, c: V, t: V, (mut b, at): (usize, usize)) -> bool {
        let mut end = at;
        for _ in 0..f.blocks.len() {
            for i in f.blocks[b].insts[..end].iter().rev() {
                if i.def() == Some(t) {
                    return true;
                }
                if i.def() == Some(c) && !matches!(i, Inst::Mov(_, x) if *x == Op::V(t)) {
                    return false;
                }
            }
            let [before] = self.preds[b][..] else { return false };
            b = before;
            end = f.blocks[b].insts.len();
        }
        false
    }

    /// Whether every change of `c` adds something that does not depend on it, and only overflow checks look
    /// at it. Gives the registers that hold the total, or none if there are no such checks.
    fn sum(&self, f: &Func, blocks: &[usize], c: V) -> Option<Vec<V>> {
        // The total and what it is about to be, then all that is calculated from those.
        let mut tainted = vec![c];
        let mut fine: Vec<(usize, usize)> = Vec::new();
        for &place in &self.defs[c as usize] {
            self.chain(f, c, place, &mut fine, &mut tainted)?;
        }
        let totals = tainted.len();
        let mut ranged = false;
        let mut done = 0;
        while done < tainted.len() {
            let v = Op::V(tainted[done]);
            done += 1;
            for &b in blocks {
                let block = &f.blocks[b];
                for (at, i) in block.insts.iter().enumerate() {
                    let mut reads = false;
                    i.clone().each_use(&mut |op| reads |= *op == v);
                    if !reads || fine.contains(&(b, at)) {
                        continue;
                    }
                    let Inst::Bin(k, d, ..) = i else { return None };
                    if !self.passing(*d) || matches!(k, BinK::SDiv | BinK::UDiv | BinK::SRem | BinK::URem) {
                        return None;
                    }
                    if !tainted.contains(d) {
                        tainted.push(*d);
                    }
                }
                let mut reads = false;
                block.term.clone().each_use(&mut |op| reads |= *op == v);
                if reads {
                    if !block.term.targets().iter().any(|&t| matches!(f.blocks[t].term, Term::Trap)) {
                        return None;
                    }
                    ranged = true;
                }
            }
        }
        // What is added has nothing to do with the total: `t + t` doubles it.
        let one = fine.iter().all(|&(b, at)| {
            let mut found = 0;
            f.blocks[b].insts[at].clone().each_use(&mut |op| found += matches!(op, Op::V(v) if tainted.contains(v)) as u32);
            found == 1
        });
        tainted.truncate(if ranged { totals } else { 0 });
        one.then_some(tainted)
    }

    /// `if v > c { c = v }`: the comparison, whether `c` is its first side, and the block that sets it.
    /// Only where an equal value does not replace the first one.
    fn best(&self, f: &Func, c: V) -> Option<(BinK, bool, usize)> {
        let [(b, at)] = self.defs[c as usize][..] else { return None };
        let Inst::Mov(_, new) = f.blocks[b].insts[at] else { return None };
        let [from] = self.preds[b][..] else { return None };
        let Term::Br(Op::V(asked), yes, no) = f.blocks[from].term else { return None };
        if self.uses[c as usize] != 1 || new == Op::V(c) || yes == no || self.uses[asked as usize] != 1 || !self.passing(asked) {
            return None;
        }
        let (cb, ca) = self.defs[asked as usize][0];
        let Inst::Bin(k, _, x, y) = f.blocks[cb].insts[ca] else { return None };
        let best_first = x == Op::V(c);
        // The value may be stored from a copy of the one that was compared.
        let asked_for = if best_first { y } else { x };
        let copied = |op: Op| {
            let Op::V(t) = op else { return false };
            self.passing(t) && {
                let (tb, ta) = self.defs[t as usize][0];
                matches!(f.blocks[tb].insts[ta], Inst::Mov(_, of) if of == asked_for)
                    && (tb == b && ta < at || tb == from && !f.blocks[from].insts[ta..].iter().any(|i| i.def().is_some_and(|d| Op::V(d) == asked_for)))
            }
        };
        let new = if new != asked_for && copied(new) { asked_for } else { new };
        if cb != from || !(best_first && y == new || y == Op::V(c) && x == new) {
            return None;
        }
        let changes = |i: &Inst| i.def().is_some_and(|d| Op::V(d) == new || d == c);
        if f.blocks[from].insts[ca..].iter().any(changes) || f.blocks[b].insts[..at].iter().any(changes) {
            return None;
        }
        match (k, yes == b) {
            (BinK::Lt | BinK::FLt | BinK::ULt, true) => Some((k, best_first, b)),
            // not (new <= c) is c < new
            (BinK::Le, false) => Some((BinK::Lt, !best_first, b)),
            _ => None,
        }
    }
}

/// Writes instructions into one block after another.
struct Writer {
    regs: V,
    insts: Vec<Inst>,
}

impl Writer {
    fn reg(&mut self) -> V {
        self.regs += 1;
        self.regs - 1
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

    fn store(&mut self, at: Op, offset: i64, v: Op) {
        self.insts.push(Inst::Store(at, offset, v, 8));
    }

    fn block(&mut self, term: Term) -> Block {
        Block { insts: std::mem::take(&mut self.insts), term }
    }
}

/// The function that does one slice: `(area, slot, _)`.
fn slice(f: &Func, p: &Plan, go_on: usize) -> Func {
    const PARAMS: V = 3;
    let (area, slot) = (Op::V(0), Op::V(1));
    let new = |v: V| v + PARAMS;
    let mut w = Writer { regs: f.nvregs + PARAMS, insts: Vec::new() };
    let handed = p.slots();
    let ranged: Vec<V> = p.handed.iter().flat_map(|h| if let Kind::Sum { ranged } = &h.1 { &ranged[..] } else { &[] }).copied().collect();
    let (left, high, state, next) = (w.reg(), w.reg(), w.reg(), w.reg());
    let kept: Vec<V> = handed.iter().map(|_| w.reg()).collect();

    let inside: Vec<usize> = (0..f.blocks.len()).filter(|b| p.inside[*b]).collect();
    // Block 0 is the start, 1 the end, 2 and 3 say how it ended; then the loop, then what loops begin with.
    const STOP: usize = 2;
    const DONE: usize = 3;
    let place = |b: usize| inside.iter().position(|&x| x == b).map(|i| i + 4);
    let mut blocks = Vec::new();

    for (i, &v) in p.known.iter().enumerate() {
        w.insts.push(Inst::Load(new(v), area, i as i64 * 8, 8));
    }
    for (v, kind) in &p.handed {
        if let Kind::Sum { .. } = kind {
            w.insts.push(Inst::Mov(new(*v), Op::C(0)));
        }
    }
    w.insts.push(Inst::Load(new(p.counter), slot, NEXT, 8));
    let end = w.load(slot, END);
    w.insts.extend([Inst::Mov(left, Op::C(LOOK)), Inst::Mov(high, Op::C(0)), Inst::Mov(next, Op::V(new(p.counter)))]);
    for (&v, &k) in handed.iter().zip(&kept) {
        w.insts.push(Inst::Mov(k, Op::V(new(v))));
    }
    blocks.push(w.block(Term::Jmp(place(p.head).unwrap())));

    w.store(slot, NEXT, Op::V(next));
    for (i, &k) in kept.iter().enumerate() {
        w.store(slot, HANDED + i as i64 * 8, Op::V(k));
    }
    let steps = w.load(slot, STEPS);
    let used = w.bin(BinK::Sub, Op::C(LOOK), Op::V(left));
    let steps = w.bin(BinK::Add, steps, used);
    w.store(slot, STEPS, steps);
    w.store(slot, STATE, Op::V(state));
    blocks.push(w.block(Term::Ret(Op::C(0))));
    for s in [STOPPED, FINISHED] {
        w.insts.push(Inst::Mov(state, Op::C(s)));
        blocks.push(w.block(Term::Jmp(1)));
    }

    for &b in &inside {
        let mut block = f.blocks[b].clone();
        let mut insts = Vec::new();
        for mut i in std::mem::take(&mut block.insts) {
            i.each_use(&mut |op| if let Op::V(v) = op { *v = new(*v) });
            let d = i.def();
            let adds = matches!(i, Inst::Bin(..));
            if let Some(d) = d {
                i.set_def(new(d));
            }
            insts.push(i);
            // How far the total ever was from 0.
            if let Some(d) = d.filter(|d| ranged.contains(d) && adds) {
                w.insts.clear();
                let sign = w.bin(BinK::Sar, Op::V(new(d)), Op::C(63));
                let size = w.bin(BinK::Xor, Op::V(new(d)), sign);
                insts.append(&mut w.insts);
                insts.push(Inst::Bin(BinK::Or, high, Op::V(high), size));
            }
        }
        block.insts = insts;
        block.term.each_use(&mut |op| if let Op::V(v) = op { *v = new(*v) });
        block.term.each_target(&mut |t| *t = place(*t).unwrap_or(STOP));
        blocks.push(block);
    }

    // The start of the loop itself: a good moment to remember, if no total got too far.
    let at = place(p.head).unwrap();
    let fits = w.bin(BinK::ULt, Op::V(high), Op::C(1 << 61));
    blocks[at] = w.block(Term::Br(fits, blocks.len(), STOP));
    w.insts.push(Inst::Mov(next, Op::V(new(p.counter))));
    for (&v, &k) in handed.iter().zip(&kept) {
        w.insts.push(Inst::Mov(k, Op::V(new(v))));
    }
    let more = w.bin(BinK::Lt, Op::V(new(p.counter)), end);
    blocks.push(w.block(Term::Br(more, place(p.body).unwrap(), DONE)));

    // Every loop counts its steps, and now and then looks whether the work is still wanted.
    for &(head, steps) in &p.heads {
        let at = place(head).unwrap();
        let first = blocks.len();
        w.insts.push(Inst::Bin(BinK::Sub, left, Op::V(left), Op::C(steps)));
        let over = w.bin(BinK::Lt, Op::V(left), Op::C(0));
        let counting = w.block(Term::Br(over, first, first + 1));
        let real = std::mem::replace(&mut blocks[at], counting);
        let (wanted, before) = (w.reg(), w.reg());
        w.insts.extend([Inst::Mov(before, Op::V(left)), Inst::Mov(left, Op::C(LOOK)), Inst::Call(Some(wanted), go_on, vec![slot, Op::V(before)])]);
        blocks.push(w.block(Term::Br(Op::V(wanted), first + 1, STOP)));
        blocks.push(real);
    }
    Func { name: format!("{}$slice", f.name), params: PARAMS, nvregs: w.regs, blocks }
}

/// Puts the work of the slices in front of the loop.
fn share(f: &mut Func, p: &Plan, copy: usize, driver: usize, area: u32, word: Option<u32>) {
    let mut w = Writer { regs: f.nvregs, insts: Vec::new() };
    let first = f.blocks.len();
    let (look, enough, go, slot_at, check, merge) = (first, first + 1, first + 2, first + 3, first + 4, first + 5);
    let less = merge + 1;
    for (b, block) in f.blocks.iter_mut().enumerate() {
        if !p.inside[b] {
            block.term.each_target(&mut |t| if *t == p.head { *t = look });
        }
    }
    let counter = Op::V(p.counter);

    let busy = w.reg();
    w.insts.push(Inst::Bss(busy, BUSY));
    let busy = w.load(Op::V(busy), 0);
    let free = w.bin(BinK::Eq, busy, Op::C(0));
    f.blocks.push(w.block(Term::Br(free, enough, p.head)));

    let trips = w.bin(BinK::Sub, p.limit, counter);
    let word = word.map(|at| {
        let d = w.reg();
        w.insts.push(Inst::Bss(d, at));
        Op::V(d)
    });
    let needed = match word {
        Some(at) => w.load(at, 0),
        None => Op::C(ENOUGH / p.heads[0].1 + 1),
    };
    let worth = w.bin(BinK::Lt, needed, trips);
    f.blocks.push(w.block(Term::Br(worth, go, if word.is_some() { less } else { p.head })));

    let at = w.reg();
    w.insts.push(Inst::Bss(at, area));
    for (i, &v) in p.known.iter().enumerate() {
        w.store(Op::V(at), i as i64 * 8, Op::V(v));
    }
    let (code, slots, slot) = (w.reg(), w.reg(), w.reg());
    w.insts.push(Inst::FuncAddr(code, copy));
    w.insts.push(Inst::Call(Some(slots), driver, vec![Op::V(code), Op::V(at), counter, p.limit, word.unwrap_or(Op::C(0))]));
    w.insts.push(Inst::Bin(BinK::Add, slot, Op::V(at), Op::C(SLOTS)));
    f.blocks.push(w.block(Term::Jmp(slot_at)));

    let none = w.bin(BinK::Eq, Op::V(slots), Op::C(0));
    f.blocks.push(w.block(Term::Br(none, p.head, check)));

    // A slice that never ran adds nothing. No order of adding up may have been able to overflow.
    let state = w.load(Op::V(slot), STATE);
    let mut good = w.bin(BinK::Ne, state, Op::C(0));
    for (v, kind) in &p.handed {
        if matches!(kind, Kind::Sum { ranged } if !ranged.is_empty()) {
            let up = w.bin(BinK::Add, Op::V(*v), Op::C(1 << 62));
            let fits = w.bin(BinK::ULt, up, Op::C(i64::MIN));
            good = w.bin(BinK::And, good, fits);
        }
    }
    f.blocks.push(w.block(Term::Br(good, merge, p.head)));

    // `less` has its place already, so the merging starts with a jump over it.
    f.blocks.push(Block { insts: Vec::new(), term: Term::Jmp(less + 1) });
    match word {
        // Ask again some time: what is inside may have become more work.
        Some(at) => {
            let part = w.bin(BinK::Sar, needed, Op::C(6));
            let lower = w.bin(BinK::Sub, needed, part);
            w.store(at, 0, lower);
        }
        None => {}
    }
    f.blocks.push(w.block(Term::Jmp(p.head)));

    w.insts.push(Inst::Load(p.counter, Op::V(slot), NEXT, 8));
    let mut offset = HANDED;
    for (v, kind) in &p.handed {
        let theirs = w.load(Op::V(slot), offset);
        offset += 8;
        match kind {
            Kind::Sum { .. } => w.insts.push(Inst::Bin(BinK::Add, *v, Op::V(*v), theirs)),
            Kind::Best { compare, best_first, with } => {
                let better = if *best_first { w.bin(*compare, Op::V(*v), theirs) } else { w.bin(*compare, theirs, Op::V(*v)) };
                let here = f.blocks.len();
                f.blocks.push(w.block(Term::Br(better, here + 1, here + 2)));
                w.insts.push(Inst::Mov(*v, theirs));
                for &v in with {
                    w.insts.push(Inst::Load(v, Op::V(slot), offset, 8));
                    offset += 8;
                }
                f.blocks.push(w.block(Term::Jmp(here + 2)));
            }
        }
    }
    let whole = w.bin(BinK::Eq, state, Op::C(FINISHED));
    w.insts.push(Inst::Bin(BinK::Add, slot, Op::V(slot), Op::C(SLOT)));
    w.insts.push(Inst::Bin(BinK::Sub, slots, Op::V(slots), Op::C(1)));
    f.blocks.push(w.block(Term::Br(whole, slot_at, p.head)));
    f.nvregs = w.regs;
}

#[cfg(test)]
mod tests {
    use crate::compile::{Target, compile};

    /// What tests/hypo.rs runs, with the number of loops that go on all cores.
    #[test]
    fn the_right_loops_are_shared() {
        crate::opt::set_level(3);
        crate::opt::set_hypo(crate::hypo::Parts(crate::hypo::Parts::THREADS));
        for part in include_str!("../tests/cores.txt").split("//// ").filter(|p| !p.trim().is_empty()) {
            let m = compile(part.split_once('\n').unwrap().1, std::path::Path::new("t.bt"), Target::LinuxX64).unwrap();
            let shared = m.funcs.iter().filter(|f| f.name.ends_with("$slice")).count();
            let want = part.split([':', '\n']).nth(1).unwrap().trim();
            assert_eq!(format!("{shared} shared"), want, "{part}");
        }
    }
}
