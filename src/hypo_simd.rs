//! Hyper-O, part 2: innermost loops that calculate the elements of lists, or a total of them, for several
//! trips at a time.
//!
//! In front of such a loop goes one `Inst::Lanes`: it does as many whole batches of trips as it can and says
//! how many trips that was. The loop as it was does the rest. A batch in which a whole number overflows is
//! left out, before anything of it is stored, so the loop as it was meets the overflow and stops there.
//!
//! A sum is added up in several parts, so what the loop had after each trip is never seen, and an overflow in
//! the middle would be missed. Instead no overflow is possible: the sum starts within 2^62, there are at most
//! `MOST_TRIPS`, and a batch with a number outside of 2^40 is left out. Sums of decimals are left alone,
//! because another order gives another result.
//!
//! An `if` becomes a choice between two results. That is right only for what cannot stop or be seen, so an
//! overflow counts only where the loop would have calculated it, and nothing is loaded or stored in an `if`.
//!
//! This runs on the way to machine code only: nothing else ever sees `Lanes`.

use crate::ir::*;
use crate::native::overflow_check;
use crate::opt3::{dominators, natural_loops};
use std::collections::BTreeMap;

/// Pointers a back end has registers for.
const POINTERS: usize = 4;
/// Longer loops gain less, and would need more registers than there are.
const MOST_OPS: usize = 40;
/// Choices that turn out to be unused are counted here but not above.
const MOST_READ: usize = 400;
/// Trips between two looks at how big the sums are.
const MOST_TRIPS: i64 = 1 << 22;
/// Numbers in a sum are below this. With `MOST_TRIPS` they stay below 2^62.
const SMALL: i64 = 1 << 40;

/// What a register holds on one trip.
#[derive(Clone, Copy, PartialEq)]
enum Val {
    /// The counter times the first, and the second more.
    Line(i64, i64),
    /// Not changed by the loop.
    Steady(Op),
    /// Element `counter` of the list whose elements start in this register.
    Address(V),
    /// The same for a register that may hold any address.
    Place(V),
    /// Where the next element goes: this register, which goes up by one element on each trip.
    Walk(V),
    /// The result of this lane operation.
    Lane(usize),
    /// Whether this comparison is true, or with `true`, whether it is not.
    Mask(usize, bool),
    /// What the loop left in this register on the trip before.
    Total(V),
    /// The same with a lane operation joined to it.
    Grown(V, Join, usize),
    /// Whether that lane operation would replace the total.
    Against(V, Join, usize),
}

/// On which trips the block that is read runs.
#[derive(Clone, Copy, PartialEq)]
enum When {
    Always,
    /// Where this comparison is true.
    Mask(usize),
    Unknown,
}

/// A loop as lane operations.
struct Found {
    counter: V,
    limit: Op,
    pointers: Vec<Val>,
    same: Vec<Op>,
    lines: Vec<(i64, i64)>,
    totals: Vec<(V, Join)>,
    lanes: Lanes,
}

/// From how many trips on batches are faster than the loop, if it has a total and if it looks for the most
/// or least whole number. Measured; less than a batch means always.
#[derive(Clone, Copy)]
pub struct Worth {
    pub total: i64,
    pub whole: i64,
}

/// `regs` are the vector registers that may be used.
pub fn run(f: &mut Func, regs: &[u8], worth: Worth) {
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
    let mut live = None;
    for (header, body) in &loops {
        if loops.iter().any(|l| l.0 != *header && body[l.0]) || !counts_up(f, *header) {
            continue;
        }
        // What is put in front of a loop changes nothing about the blocks that were there.
        let live = live.get_or_insert_with(|| live_in(f));
        let Some(found) = Reader::read(f, *header, body, &uses, &elements, live) else { continue };
        let Some(trips) = plan(&found.lanes, regs).map(|p| p.trips) else { continue };
        let whole = |t: &(V, Join)| matches!(t.1, Join::Most(BinK::Lt) | Join::Least(BinK::Lt));
        let least = match &found.totals[..] {
            [] => 0,
            all if all.iter().any(whole) => worth.whole,
            _ => worth.total,
        };
        put_in_front(f, *header, body, found, least.max(trips as i64));
    }
}

fn counts_up(f: &Func, header: usize) -> bool {
    matches!(f.blocks[header].insts[..], [Inst::Bin(BinK::Lt, _, Op::V(_), _)])
}

fn count(op: &Op, uses: &mut [u32]) {
    if let Op::V(v) = op {
        uses[*v as usize] += 1;
    }
}

/// Instructions that are being written, with new registers for their results.
struct Writer<'a> {
    regs: &'a mut V,
    insts: Vec<Inst>,
}

impl Writer<'_> {
    fn reg(&mut self) -> V {
        *self.regs += 1;
        *self.regs - 1
    }
    fn bin(&mut self, k: BinK, a: Op, b: Op) -> Op {
        let d = self.reg();
        self.insts.push(Inst::Bin(k, d, a, b));
        Op::V(d)
    }
    /// `a` where `test` is 1, and `b` where it is 0.
    fn pick(&mut self, test: Op, a: Op, b: Op) -> Op {
        let all = self.bin(BinK::Sub, Op::C(0), test);
        let both = self.bin(BinK::Xor, a, b);
        let some = self.bin(BinK::And, both, all);
        self.bin(BinK::Xor, some, b)
    }
    fn join(&mut self, j: Join, a: Op, b: Op) -> Op {
        match j {
            Join::Bin(BinK::Sub) => self.bin(BinK::Add, a, b),
            Join::Bin(k) => self.bin(k, a, b),
            Join::Most(k) => {
                let test = self.bin(k, a, b);
                self.pick(test, b, a)
            }
            Join::Least(k) => {
                let test = self.bin(k, b, a);
                self.pick(test, b, a)
            }
        }
    }
}

fn is_sum(j: Join) -> bool {
    matches!(j, Join::Bin(BinK::Add | BinK::Sub))
}

fn is_decimal(j: Join) -> bool {
    matches!(j, Join::Most(BinK::FLt) | Join::Least(BinK::FLt))
}

/// Puts the batches in front of the loop, behind tests of everything they rely on.
fn put_in_front(f: &mut Func, header: usize, body: &[bool], found: Found, trips: i64) {
    let Found { counter, limit, pointers, same, lines, totals, mut lanes } = found;
    let front = f.blocks.len();
    for (b, block) in f.blocks.iter_mut().enumerate() {
        if !body.get(b).copied().unwrap_or(false) {
            block.term.each_target(&mut |t| {
                if *t == header {
                    *t = front;
                }
            });
        }
    }
    let mut w = Writer { regs: &mut f.nvregs, insts: Vec::new() };
    let mut blocks = Vec::new();
    let now = Op::V(counter);

    // A short loop does not pay for getting ready.
    let mut left = w.bin(BinK::Sub, limit, now);
    let enough = w.bin(BinK::Le, Op::C(trips), left);
    let summed = totals.iter().any(|t| is_sum(t.1));
    blocks.push(Block { insts: std::mem::take(&mut w.insts), term: Term::Br(enough, front + 1, header) });

    let mut tests = Vec::new();
    if !lines.is_empty() {
        tests.push(w.bin(BinK::Le, Op::C(0), now));
        tests.push(w.bin(BinK::Le, limit, Op::C(1 << 31)));
    }
    for (v, _) in totals.iter().filter(|t| is_sum(t.1)) {
        let up = w.bin(BinK::Add, Op::V(*v), Op::C(1 << 62));
        tests.push(w.bin(BinK::Le, Op::C(0), up));
    }
    let capped = summed.then(|| {
        let more = w.bin(BinK::Lt, Op::C(MOST_TRIPS), left);
        left = w.pick(more, Op::C(MOST_TRIPS), left);
        more
    });
    let scaled = pointers.iter().any(|p| matches!(p, Val::Address(_) | Val::Place(_))).then(|| w.bin(BinK::Shl, now, Op::C(3)));
    let at: Vec<Op> = pointers.iter().map(|p| match p {
        Val::Address(base) | Val::Place(base) => w.bin(BinK::Add, Op::V(*base), scaled.unwrap()),
        Val::Walk(v) => Op::V(*v),
        _ => unreachable!("not a pointer"),
    }).collect();
    // Two lists are the same or apart, and on one trip only one element of each is used. Of other addresses
    // that is not known: a later trip may read what an earlier one stored, as when a list grows from itself.
    let stores = |n: usize| lanes.ops.iter().any(|o| matches!(o, LaneOp::Store(p, _) if *p == n));
    let mut ends: Option<Vec<Op>> = None;
    for n in 0..at.len() {
        for m in n + 1..at.len() {
            let lists = matches!((pointers[n], pointers[m]), (Val::Address(_), Val::Address(_)));
            if lists || !stores(n) && !stores(m) {
                continue;
            }
            let ends = ends.get_or_insert_with(|| {
                tests.push(w.bin(BinK::Le, left, Op::C(1 << 48)));
                let bytes = w.bin(BinK::Shl, left, Op::C(3));
                at.iter().map(|a| w.bin(BinK::Add, *a, bytes)).collect()
            });
            let (before, behind) = (w.bin(BinK::Le, ends[n], at[m]), w.bin(BinK::Le, ends[m], at[n]));
            tests.push(w.bin(BinK::Or, before, behind));
        }
    }
    if let Some(all) = tests.into_iter().reduce(|a, b| w.bin(BinK::And, a, b)) {
        blocks.push(Block { insts: std::mem::take(&mut w.insts), term: Term::Br(all, front + 2, header) });
    }

    lanes.args = [left].into_iter().chain(at.iter().copied()).chain(same).collect();
    for &(by, more) in &lines {
        let first = w.bin(BinK::Mul, now, Op::C(by));
        let first = w.bin(BinK::Add, first, Op::C(more));
        lanes.args.push(w.bin(BinK::Add, first, Op::C(by)));
        lanes.args.push(first);
    }
    let done = w.reg();
    w.insts.push(Inst::Lanes(done, Box::new(lanes)));
    let done = Op::V(done);
    let parts: Vec<Op> = (0..2 * totals.len()).map(|n| {
        let d = w.reg();
        w.insts.push(Inst::Lane(d, 1 + n));
        Op::V(d)
    }).collect();
    let mut lost = Vec::new();
    let ends: Vec<Op> = totals.iter().zip(parts.chunks(2)).map(|(&(v, j), part)| {
        let both = w.join(j, part[0], part[1]);
        if !matches!(j, Join::Bin(_)) {
            if is_decimal(j) {
                // There are two zeros, and which one came first is not known. If the loop started with one, it
                // is still that one.
                let (zero, new) = (w.bin(BinK::FEq, both, Op::C(0)), w.bin(BinK::FNe, both, Op::V(v)));
                lost.push(w.bin(BinK::And, zero, new));
            }
            return both;
        }
        w.join(j, Op::V(v), both)
    }).collect();
    if let Some(any) = lost.into_iter().reduce(|a, b| w.bin(BinK::Or, a, b)) {
        let next = front + blocks.len() + 1;
        blocks.push(Block { insts: std::mem::take(&mut w.insts), term: Term::Br(any, header, next) });
    }
    for ((v, _), end) in totals.iter().zip(ends) {
        w.insts.push(Inst::Mov(*v, end));
    }
    w.insts.push(Inst::Bin(BinK::Add, counter, now, done));
    for p in &pointers {
        if let Val::Walk(v) = p {
            let bytes = w.bin(BinK::Shl, done, Op::C(3));
            w.insts.push(Inst::Bin(BinK::Add, *v, Op::V(*v), bytes));
        }
    }
    let term = match capped {
        Some(more) => {
            let some = w.bin(BinK::Lt, Op::C(0), done);
            Term::Br(w.bin(BinK::And, more, some), front, header)
        }
        None => Term::Jmp(header),
    };
    blocks.push(Block { insts: w.insts, term });
    f.blocks.extend(blocks);
}

/// Follows one trip through the loop.
struct Reader<'a> {
    f: &'a Func,
    uses: &'a [u32],
    elements: &'a [bool],
    body: &'a [bool],
    header: usize,
    /// How often the loop writes each register.
    written: Vec<u32>,
    vals: BTreeMap<V, Val>,
    ops: Vec<LaneOp>,
    pointers: Vec<Val>,
    same: Vec<Op>,
    lines: Vec<(i64, i64)>,
    when: When,
    stored: bool,
    /// Blocks that were read.
    seen: usize,
    /// Steps that finding where the ways meet again may still take.
    fuel: usize,
}

impl<'a> Reader<'a> {
    fn read(f: &'a Func, header: usize, body: &'a [bool], uses: &'a [u32], elements: &'a [bool], live: &[Vec<u64>]) -> Option<Found> {
        let mut written = vec![0; f.nvregs as usize];
        let members = || (0..body.len()).filter(|b| body[*b]);
        for d in members().flat_map(|b| &f.blocks[b].insts).filter_map(Inst::def) {
            written[d as usize] += 1;
        }
        let [Inst::Bin(BinK::Lt, test, Op::V(counter), limit)] = f.blocks[header].insts[..] else { return None };
        let Term::Br(Op::V(t), first, leave) = f.blocks[header].term else { return None };
        let steady = !matches!(limit, Op::V(v) if written[v as usize] > 0);
        if t != test || !body[first] || body[leave] || !steady || first == header || written[counter as usize] != 1 {
            return None;
        }
        // Blocks that were put in front of other loops have newer registers, which nothing here reads.
        let is_live = |v: V| live[header].get(v as usize / 64).is_some_and(|w| w >> (v % 64) & 1 != 0);
        let mut vals = BTreeMap::from([(counter, Val::Line(1, 0))]);
        let mut totals = Vec::new();
        for v in (0..f.nvregs).filter(|v| *v != counter && written[*v as usize] > 0) {
            if is_live(v) {
                let stores = |i: &Inst| matches!(i, Inst::Store(Op::V(p), 0, _, 8) if *p == v);
                if written[v as usize] == 1 && members().any(|b| f.blocks[b].insts.iter().any(stores)) {
                    vals.insert(v, Val::Walk(v));
                } else {
                    vals.insert(v, Val::Total(v));
                    totals.push(v);
                }
            }
        }
        let mut r = Reader {
            f,
            uses,
            elements,
            body,
            header,
            written,
            vals,
            ops: Vec::new(),
            pointers: Vec::new(),
            same: Vec::new(),
            lines: Vec::new(),
            when: When::Always,
            stored: false,
            seen: 1,
            fuel: 1000,
        };
        r.walk(first, header)?;
        // All of the counter and the walks have to have gone up, and on every trip.
        if r.seen != members().count() || r.vals.contains_key(&counter) || r.vals.values().any(|v| matches!(v, Val::Walk(_))) {
            return None;
        }
        let mut grown = Vec::new();
        for v in totals {
            match r.vals.get(&v)? {
                Val::Total(t) if *t == v => {}
                Val::Grown(t, j, x) if *t == v => {
                    let (j, x) = (*j, *x);
                    if is_sum(j) && !r.small(x) {
                        let by = r.steady(Op::C(SMALL));
                        r.ops.push(LaneOp::Range(x, by));
                    }
                    r.ops.push(LaneOp::Join(grown.len(), x));
                    grown.push((v, j));
                }
                _ => return None,
            }
        }
        // If the zero of a decimal is not sure, the loop as it was starts over.
        if r.stored && grown.iter().any(|t| is_decimal(t.1)) {
            return None;
        }
        r.tidy();
        let works = r.stored || r.ops.iter().any(|o| matches!(o, LaneOp::Load(_) | LaneOp::Line(..)));
        if !works || !r.stored && grown.is_empty() || r.ops.len() > MOST_OPS || r.pointers.len() > POINTERS {
            return None;
        }
        let totals = grown.iter().map(|&(v, j)| {
            let start = match j {
                Join::Bin(BinK::And) => Op::C(-1),
                Join::Bin(_) => Op::C(0),
                Join::Most(_) | Join::Least(_) => Op::V(v),
            };
            r.same.push(start);
            (j, r.same.len() - 1)
        }).collect();
        let lanes = Lanes { args: Vec::new(), pointers: r.pointers.len(), lines: r.lines.len(), ops: r.ops, totals };
        Some(Found { counter, limit, pointers: r.pointers, same: r.same, lines: r.lines, totals: grown, lanes })
    }

    /// Takes out what nothing needs, such as a choice for a register that is not read again.
    fn tidy(&mut self) {
        let mut needed = vec![false; self.ops.len()];
        for n in (0..self.ops.len()).rev() {
            if matches!(self.ops[n], LaneOp::Check(_) | LaneOp::Range(..) | LaneOp::Store(..) | LaneOp::Join(..)) {
                needed[n] = true;
            }
            if needed[n] {
                operands(&mut self.ops[n], &mut |a| needed[*a] = true);
            }
        }
        let mut to = vec![0; self.ops.len()];
        let mut ops = Vec::new();
        for (n, mut op) in std::mem::take(&mut self.ops).into_iter().enumerate() {
            if needed[n] {
                operands(&mut op, &mut |a| *a = to[*a]);
                to[n] = ops.len();
                ops.push(op);
            }
        }
        // The back ends count the lines that are left.
        let mut lines = Vec::new();
        for op in &mut ops {
            if let LaneOp::Line(n, _) = op {
                lines.push(self.lines[*n]);
                *n = lines.len() - 1;
            }
        }
        self.lines = lines;
        self.ops = ops;
    }

    /// Whether this number is sure to be within `SMALL`.
    fn small(&self, x: usize) -> bool {
        match self.ops[x] {
            LaneOp::Same(n) => matches!(self.same[n], Op::C(c) if (-SMALL..SMALL).contains(&c)),
            LaneOp::Cmp(..) => true,
            LaneOp::Shift(BinK::Shr, _, by) => by >= 24,
            LaneOp::Bin(BinK::And, a, b) => {
                let bits = |x: usize| matches!(self.ops[x], LaneOp::Same(n) if matches!(self.same[n], Op::C(c) if (0..SMALL).contains(&c)));
                // A number and a comparison give the number or 0.
                let some = |x: usize, m: usize| matches!(self.ops[m], LaneOp::Cmp(..)) && self.small(x);
                bits(a) || bits(b) || some(a, b) || some(b, a)
            }
            LaneOp::Pick(_, a, b) => self.small(a) && self.small(b),
            _ => false,
        }
    }

    /// The block behind this one on a trip that does not stop: where its ways meet, if it has two.
    fn behind(&mut self, b: usize) -> Option<usize> {
        self.fuel = self.fuel.checked_sub(1)?;
        let next = match self.f.blocks[b].term {
            Term::Jmp(t) => t,
            Term::Br(_, good, bad) if self.stops(bad) => good,
            Term::Br(_, x, y) => self.meet(x, y)?,
            _ => return None,
        };
        self.body[next].then_some(next)
    }

    fn stops(&self, b: usize) -> bool {
        !self.body.get(b).copied().unwrap_or(false) && matches!(self.f.blocks[b].term, Term::Trap)
    }

    fn meet(&mut self, x: usize, y: usize) -> Option<usize> {
        if !self.body[x] || !self.body[y] {
            return None;
        }
        let (mut way, mut b) = (vec![x], x);
        while b != self.header {
            b = self.behind(b)?;
            way.push(b);
        }
        b = y;
        while !way.contains(&b) {
            b = self.behind(b)?;
        }
        (b != self.header).then_some(b)
    }

    /// Reads from block `b` up to `end`.
    fn walk(&mut self, mut b: usize, end: usize) -> Option<()> {
        while b != end {
            if b == self.header {
                return None;
            }
            self.seen += 1;
            let next = self.behind(b)?;
            let block = &self.f.blocks[b];
            match block.term {
                Term::Br(test, x, y) if !self.stops(y) => {
                    self.insts(&block.insts, 0)?;
                    let test = self.val(test)?;
                    self.ways(test, x, y, next)?;
                }
                Term::Br(..) => {
                    let checked = match overflow_check(block, self.uses) {
                        Some(n) => n - 1,
                        None => self.product_check(block)?,
                    };
                    let plain = block.insts.len() - checked;
                    self.insts(&block.insts[..plain], checked)?;
                    // What only the test uses is not kept.
                    for d in block.insts[plain..].iter().filter_map(Inst::def) {
                        self.vals.remove(&d);
                    }
                    if checked == 3 {
                        self.product(&block.insts[plain - 1..])?;
                    }
                }
                _ => self.insts(&block.insts, 0)?,
            }
            b = next;
        }
        Some(())
    }

    /// Whether the block ends with the test that a product did not overflow, which has 3 instructions behind
    /// the product. An addition has 1 or 4.
    fn product_check(&self, block: &Block) -> Option<usize> {
        let n = block.insts.len();
        let [Inst::Bin(BinK::MulH, h, ..), Inst::Bin(BinK::Sar, g, _, Op::C(63)), Inst::Bin(BinK::Eq, t, Op::V(p), Op::V(q))] = block.insts.get(n.checked_sub(4)? + 1..)? else {
            return None;
        };
        let once = [h, g, t].into_iter().all(|v| self.uses[*v as usize] == 1);
        (once && (p, q) == (h, g) && block.term.targets().len() == 2 && matches!(block.term, Term::Br(Op::V(v), ..) if v == *t)).then_some(3)
    }

    /// Those 4 instructions: right if the product is a line, because a line is never near an overflow.
    fn product(&self, insts: &[Inst]) -> Option<()> {
        let [product, Inst::Bin(BinK::MulH, _, x, Op::C(by)), Inst::Bin(BinK::Sar, _, Op::V(r), _), _] = insts else { return None };
        if product.def() != Some(*r) {
            return None;
        }
        let Val::Line(a, b) = self.val(*x)? else { return None };
        (self.vals.get(r) == Some(&line(a.checked_mul(*by)?, b.checked_mul(*by)?)?)).then_some(())
    }

    fn val(&self, op: Op) -> Option<Val> {
        match op {
            Op::V(v) if self.written[v as usize] > 0 => self.vals.get(&v).copied(),
            _ => Some(Val::Steady(op)),
        }
    }

    /// An operation whose result depends on nothing else, so it is there only once.
    fn op(&mut self, op: LaneOp) -> usize {
        self.ops.iter().position(|o| *o == op).unwrap_or_else(|| {
            self.ops.push(op);
            self.ops.len() - 1
        })
    }

    fn steady(&mut self, op: Op) -> usize {
        let n = self.same.iter().position(|s| *s == op).unwrap_or_else(|| {
            self.same.push(op);
            self.same.len() - 1
        });
        self.op(LaneOp::Same(n))
    }

    /// The operation that gives this value.
    fn lane(&mut self, v: Val) -> Option<usize> {
        Some(match v {
            Val::Lane(n) => n,
            Val::Steady(op) => self.steady(op),
            Val::Line(a, b) => {
                let n = self.lines.iter().position(|l| *l == (a, b)).unwrap_or_else(|| {
                    self.lines.push((a, b));
                    self.lines.len() - 1
                });
                let two = self.steady(Op::C(2 * a));
                let LaneOp::Same(two) = self.ops[two] else { unreachable!("a steady value") };
                self.op(LaneOp::Line(n, two))
            }
            Val::Mask(m, not) => {
                let one = self.steady(Op::C(1));
                let is = self.op(LaneOp::Bin(BinK::And, m, one));
                if not { self.op(LaneOp::Bin(BinK::Xor, is, one)) } else { is }
            }
            _ => return None,
        })
    }

    fn pointer(&mut self, p: Val) -> usize {
        self.pointers.iter().position(|q| *q == p).unwrap_or_else(|| {
            self.pointers.push(p);
            self.pointers.len() - 1
        })
    }

    /// `insts` without the test at the end of a block. The last of them is `checked` if that is not 0.
    fn insts(&mut self, insts: &[Inst], checked: usize) -> Option<()> {
        for (n, inst) in insts.iter().enumerate() {
            if self.ops.len() > MOST_READ {
                return None;
            }
            let (d, made) = match *inst {
                Inst::Bin(BinK::Add, d, Op::V(v), Op::C(by)) if d == v && matches!((self.vals.get(&v), by), (Some(Val::Line(1, 0)), 1) | (Some(Val::Walk(_)), 8)) => {
                    // The end of a trip for this register: nothing may read it from here on.
                    if self.when != When::Always || checked > 0 {
                        return None;
                    }
                    self.vals.remove(&v);
                    continue;
                }
                Inst::Mov(d, op) => (d, self.val(op)?),
                Inst::Load(d, at, 0, 8) => {
                    // A list may have two names, so what was stored on this trip may be read again.
                    let at = self.val(at)?;
                    if self.stored || !matches!(at, Val::Address(_) | Val::Place(_)) {
                        return None;
                    }
                    let load = LaneOp::Load(self.pointer(at));
                    if self.when != When::Always && !self.ops.contains(&load) {
                        return None;
                    }
                    (d, Val::Lane(self.op(load)))
                }
                Inst::Store(at, 0, v, 8) => {
                    let (at, v) = (self.val(at)?, self.val(v)?);
                    if self.when != When::Always || !matches!(at, Val::Address(_) | Val::Place(_) | Val::Walk(_)) {
                        return None;
                    }
                    let v = self.lane(v)?;
                    self.stored = true;
                    let p = self.pointer(at);
                    self.ops.push(LaneOp::Store(p, v));
                    continue;
                }
                Inst::Un(k, d, a) => {
                    let a = self.val(a)?;
                    let a = self.lane(a)?;
                    let sign = match k {
                        UnK::FSqrt => None,
                        UnK::FNeg => Some((BinK::Xor, i64::MIN)),
                        UnK::FAbs => Some((BinK::And, i64::MAX)),
                        UnK::Not => Some((BinK::Xor, -1)),
                        _ => return None,
                    };
                    let op = match sign {
                        Some((k, c)) => LaneOp::Bin(k, a, self.steady(Op::C(c))),
                        None => LaneOp::Sqrt(a),
                    };
                    (d, Val::Lane(self.op(op)))
                }
                Inst::Bin(k, d, a, b) => {
                    let (a, b) = (self.val(a)?, self.val(b)?);
                    (d, self.bin(k, a, b, checked > 0 && n + 1 == insts.len())?)
                }
                _ => return None,
            };
            self.vals.insert(d, made);
        }
        Some(())
    }

    fn bin(&mut self, k: BinK, a: Val, b: Val, checked: bool) -> Option<Val> {
        use BinK::*;
        // Lines first. What is not one after all goes on as a calculation.
        let found = match (k, a, b) {
            (Shl, Val::Line(a, b), Val::Steady(Op::C(by @ 0..=30))) => line(a << by, b << by),
            (Mul, Val::Line(a, b), Val::Steady(Op::C(by))) => a.checked_mul(by).zip(b.checked_mul(by)).and_then(|(a, b)| line(a, b)),
            (Add, Val::Line(a, b), Val::Line(c, d)) => line(a + c, b + d),
            (Add, Val::Line(a, b), Val::Steady(Op::C(c))) | (Add, Val::Steady(Op::C(c)), Val::Line(a, b)) => b.checked_add(c).and_then(|b| line(a, b)),
            (Sub, Val::Line(a, b), Val::Steady(Op::C(c))) => b.checked_sub(c).and_then(|b| line(a, b)),
            (Add, Val::Steady(Op::V(base)), Val::Line(8, 0)) | (Add, Val::Line(8, 0), Val::Steady(Op::V(base))) => {
                Some(if self.elements[base as usize] { Val::Address(base) } else { Val::Place(base) })
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        Some(match (k, a, b) {
            (Add | Sub | And | Or | Xor, Val::Total(v), x) | (Add | And | Or | Xor, x, Val::Total(v)) => Val::Grown(v, Join::Bin(k), self.lane(x)?),
            (Lt | Le | FLt, Val::Total(v), x) => Val::Against(v, Join::Most(if k == FLt { FLt } else { Lt }), self.lane(x)?),
            (Lt | Le | FLt, x, Val::Total(v)) => Val::Against(v, Join::Least(if k == FLt { FLt } else { Lt }), self.lane(x)?),
            (Lt | Le | Eq | Ne | FLt | FLe | FEq | FNe, x, y) => {
                let (x, y) = (self.lane(x)?, self.lane(y)?);
                let (op, not) = match k {
                    Le => (LaneOp::Cmp(Lt, y, x), true),
                    Ne => (LaneOp::Cmp(Eq, x, y), true),
                    FNe => (LaneOp::Cmp(FEq, x, y), true),
                    _ => (LaneOp::Cmp(k, x, y), false),
                };
                Val::Mask(self.op(op), not)
            }
            (Shl | Shr, x, Val::Steady(Op::C(by @ 1..=63))) => {
                let x = self.lane(x)?;
                Val::Lane(self.op(LaneOp::Shift(k, x, by as u8)))
            }
            (Add | Sub | And | Or | Xor | FAdd | FSub | FMul | FDiv, x, y) => {
                let (x, y) = (self.lane(x)?, self.lane(y)?);
                let r = self.op(LaneOp::Bin(k, x, y));
                if checked {
                    // Negative where it overflowed.
                    let (p, q) = if k == Add { ((x, r), (y, r)) } else { ((x, y), (x, r)) };
                    let (p, q) = (self.op(LaneOp::Bin(Xor, p.0, p.1)), self.op(LaneOp::Bin(Xor, q.0, q.1)));
                    self.ops.push(LaneOp::Bin(And, p, q));
                    match self.when {
                        When::Always => {}
                        When::Mask(m) => self.ops.push(LaneOp::Bin(And, self.ops.len() - 1, m)),
                        When::Unknown => return None,
                    }
                    self.ops.push(LaneOp::Check(self.ops.len() - 1));
                }
                Val::Lane(r)
            }
            _ => return None,
        })
    }

    /// The operation that is set where the comparison is true, or where it is not.
    fn mask(&mut self, m: usize, not: bool) -> usize {
        if !not {
            return m;
        }
        let all = self.steady(Op::C(-1));
        self.op(LaneOp::Bin(BinK::Xor, m, all))
    }

    /// Reads both ways of an `if` up to where they meet, and chooses between what they leave.
    fn ways(&mut self, test: Val, x: usize, y: usize, meet: usize) -> Option<()> {
        let outer = self.when;
        let before = self.vals.clone();
        let mut left = [None, None];
        for (n, way) in [x, y].into_iter().enumerate() {
            self.when = match (test, outer) {
                (Val::Mask(m, not), When::Always) => When::Mask(self.mask(m, not != (n == 1))),
                (Val::Mask(m, not), When::Mask(all)) => {
                    let m = self.mask(m, not != (n == 1));
                    When::Mask(self.op(LaneOp::Bin(BinK::And, all, m)))
                }
                (Val::Mask(..), When::Unknown) | (Val::Against(..), _) => When::Unknown,
                _ => return None,
            };
            self.walk(way, meet)?;
            left[n] = Some(std::mem::replace(&mut self.vals, before.clone()));
        }
        self.when = outer;
        let [Some(xs), Some(ys)] = left else { return None };
        self.vals.clear();
        for (v, a) in xs {
            if let Some(b) = ys.get(&v)
                && let Some(both) = if a == *b { Some(a) } else { self.choose(test, a, *b) }
            {
                self.vals.insert(v, both);
            }
        }
        Some(())
    }

    /// `a` where `test` is true, and `b` where it is not.
    fn choose(&mut self, test: Val, a: Val, b: Val) -> Option<Val> {
        let (m, not) = match test {
            Val::Mask(m, not) => (m, not),
            Val::Against(v, j, x) => return (b == Val::Total(v) && self.lane(a)? == x).then_some(Val::Grown(v, j, x)),
            _ => return None,
        };
        // Adding 0 changes nothing.
        let harmless = |j: Join| matches!(j, Join::Bin(BinK::Add | BinK::Sub | BinK::Or | BinK::Xor));
        Some(match (a, b) {
            (Val::Grown(v, j, x), Val::Total(t)) | (Val::Total(t), Val::Grown(v, j, x)) if v == t && harmless(j) => {
                let not = not != matches!(a, Val::Total(_));
                let one = matches!(self.ops[x], LaneOp::Same(n) if self.same[n] == Op::C(1));
                if one && !not && j == Join::Bin(BinK::Add) {
                    // All bits are the number -1.
                    return Some(Val::Grown(v, Join::Bin(BinK::Sub), m));
                }
                let m = self.mask(m, not);
                Val::Grown(v, j, self.op(LaneOp::Bin(BinK::And, x, m)))
            }
            (Val::Grown(v, j, x), Val::Grown(w, k, y)) if v == w && j == k && matches!(j, Join::Bin(_)) => {
                let (x, y) = if not { (y, x) } else { (x, y) };
                Val::Grown(v, j, self.op(LaneOp::Pick(m, x, y)))
            }
            // As `and` and `or` do it.
            (Val::Mask(x, no_x), Val::Mask(y, no_y)) => {
                let (x, y) = (self.mask(x, no_x), self.mask(y, no_y));
                let (x, y) = if not { (y, x) } else { (x, y) };
                Val::Mask(self.op(LaneOp::Pick(m, x, y)), false)
            }
            _ => {
                let (a, b) = (self.lane(a)?, self.lane(b)?);
                let (a, b) = if not { (b, a) } else { (a, b) };
                Val::Lane(self.op(LaneOp::Pick(m, a, b)))
            }
        })
    }
}

/// The counter is at most 2^31 where there are lines, so with these limits a line never comes near an overflow.
fn line(by: i64, more: i64) -> Option<Val> {
    const LIMIT: i64 = 1 << 31;
    ((1..LIMIT).contains(&by) && (-LIMIT..LIMIT).contains(&more)).then_some(Val::Line(by, more))
}

/// The operations that this one uses.
fn operands(op: &mut LaneOp, with: &mut dyn FnMut(&mut usize)) {
    match op {
        LaneOp::Load(_) | LaneOp::Same(_) | LaneOp::Line(..) => {}
        LaneOp::Shift(_, a, _) | LaneOp::Sqrt(a) | LaneOp::Check(a) | LaneOp::Store(_, a) | LaneOp::Join(_, a) => with(a),
        LaneOp::Bin(_, a, b) | LaneOp::Cmp(_, a, b) | LaneOp::Range(a, b) => {
            with(a);
            with(b);
        }
        LaneOp::Pick(m, a, b) => {
            with(m);
            with(a);
            with(b);
        }
    }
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
    /// For decimals: `d` becomes `a` where `a` is more, or where it is less. May change `m`.
    Best { most: bool, d: u8, a: u8, m: u8 },
    /// Leave the batch if either number in `a` is negative. May change `a`.
    Check { a: u8 },
}

/// A line in registers: what it holds now, and what is added for the next two trips.
pub struct Running {
    pub now: u8,
    pub by: u8,
}

pub struct Plan {
    /// Registers to fill once with an argument that stays the same, counted behind the pointers.
    pub same: Vec<(u8, usize)>,
    pub lines: Vec<Running>,
    pub steps: Vec<Step>,
    /// For each total, the registers that hold its parts, two in each.
    pub totals: Vec<(Join, Vec<u8>)>,
    /// Brings the parts of each total together in its first register.
    pub finish: Vec<Step>,
    /// How many trips one batch is.
    pub trips: u32,
    /// For `Cmp` and `Pick`, if there are any.
    pub scratch: [u8; 2],
    /// One more, if there are lines or totals.
    pub spare: u8,
    mask: u8,
}

impl Plan {
    /// Joins the numbers in `x` to the part of a total in `to`. Two parts are joined like this as well.
    pub fn join(&self, j: Join, to: u8, x: u8, parts: bool) -> Vec<Step> {
        let m = self.mask;
        match j {
            Join::Bin(BinK::Sub) if parts => vec![Step::Bin { k: BinK::Add, d: to, a: to, b: x }],
            Join::Bin(k) => vec![Step::Bin { k, d: to, a: to, b: x }],
            Join::Most(BinK::FLt) => vec![Step::Best { most: true, d: to, a: x, m }],
            Join::Least(BinK::FLt) => vec![Step::Best { most: false, d: to, a: x, m }],
            Join::Most(k) => vec![Step::Cmp { k, d: m, a: to, b: x }, Step::Pick { d: to, a: x, m }],
            Join::Least(k) => vec![Step::Cmp { k, d: m, a: x, b: to }, Step::Pick { d: to, a: x, m }],
        }
    }
}

/// Gives out registers, for the biggest batch they are enough for.
pub fn plan(lanes: &Lanes, regs: &[u8]) -> Option<Plan> {
    [4, 2, 1].into_iter().find_map(|copies| plan_for(lanes, regs, copies))
}

fn plan_for(lanes: &Lanes, regs: &[u8], copies: u32) -> Option<Plan> {
    let ops = &lanes.ops;
    let mut free: Vec<u8> = regs.iter().rev().copied().collect();
    let mut p = Plan { same: vec![], lines: vec![], steps: vec![], totals: vec![], finish: vec![], trips: copies * 2, scratch: [0; 2], spare: 0, mask: 0 };
    // The first part of each total is where the `Lane` instructions find it, so it is among the first registers.
    for &(j, start) in &lanes.totals {
        let r = free.pop()?;
        p.same.push((r, start));
        p.totals.push((j, vec![r]));
    }
    for (total, &(_, start)) in p.totals.iter_mut().zip(&lanes.totals) {
        for _ in 1..copies {
            let r = free.pop()?;
            p.same.push((r, start));
            total.1.push(r);
        }
    }
    let replaces = lanes.totals.iter().any(|t| !matches!(t.0, Join::Bin(_)));
    if replaces || ops.iter().any(|o| matches!(o, LaneOp::Cmp(..) | LaneOp::Pick(..))) {
        p.scratch = [free.pop()?, free.pop()?];
    }
    if replaces {
        p.mask = free.pop()?;
    }
    if !lanes.totals.is_empty() || lanes.lines > 0 {
        p.spare = free.pop()?;
    }
    // Nothing of a batch may be kept before all of its checks are done.
    let late = ops.iter().any(|o| matches!(o, LaneOp::Check(_) | LaneOp::Range(..)));
    let mut last = vec![0; ops.len()];
    for (n, op) in ops.iter().enumerate() {
        let until = if matches!(op, LaneOp::Store(..)) || late && matches!(op, LaneOp::Join(..)) { usize::MAX } else { n };
        operands(&mut op.clone(), &mut |a| last[*a] = until.max(last[*a]));
    }
    let mut reg = vec![None; ops.len()];
    let mut by = Vec::new();
    for (n, op) in ops.iter().enumerate() {
        match *op {
            LaneOp::Same(arg) => {
                let r = free.pop()?;
                reg[n] = Some(r);
                p.same.push((r, arg));
                last[n] = usize::MAX;
            }
            LaneOp::Line(line, two) => {
                let run = Running { now: free.pop()?, by: free.pop()? };
                p.same.push((run.by, two));
                by.push((line, run));
            }
            _ => {}
        }
    }
    by.sort_by_key(|l| l.0);
    p.lines = by.into_iter().map(|l| l.1).collect();
    let (mut kept, mut bad, mut far) = (Vec::new(), None, None);
    for copy in 0..copies {
        let offset = copy * 16;
        for (n, op) in ops.iter().enumerate() {
            let mut used = Vec::new();
            operands(&mut op.clone(), &mut |a| used.push(*a));
            let mut made = None;
            match *op {
                LaneOp::Same(_) => continue,
                LaneOp::Load(pointer) => {
                    let d = *made.insert(free.pop()?);
                    p.steps.push(Step::Load { d, pointer, offset });
                }
                LaneOp::Line(line, _) => {
                    let d = *made.insert(free.pop()?);
                    let Running { now, by } = p.lines[line];
                    p.steps.push(Step::Mov { d, a: now });
                    p.steps.push(Step::Bin { k: BinK::Add, d: now, a: now, b: by });
                }
                LaneOp::Bin(k, a, b) => {
                    let d = *made.insert(free.pop()?);
                    p.steps.push(Step::Bin { k, d, a: reg[a]?, b: reg[b]? });
                }
                LaneOp::Cmp(k, a, b) => {
                    let d = *made.insert(free.pop()?);
                    p.steps.push(Step::Cmp { k, d, a: reg[a]?, b: reg[b]? });
                }
                LaneOp::Pick(m, a, b) => {
                    let d = *made.insert(free.pop()?);
                    p.steps.push(Step::Mov { d, a: reg[b]? });
                    p.steps.push(Step::Pick { d, a: reg[a]?, m: reg[m]? });
                }
                LaneOp::Shift(k, a, by) => {
                    let d = *made.insert(free.pop()?);
                    p.steps.push(Step::Shift { k, d, a: reg[a]?, by });
                }
                LaneOp::Sqrt(a) => {
                    let d = *made.insert(free.pop()?);
                    p.steps.push(Step::Sqrt { d, a: reg[a]? });
                }
                LaneOp::Check(a) => match bad {
                    // If nothing else needs `a`, its register can collect the others.
                    None if last[a] == n => {
                        bad = reg[a].take();
                        used.clear();
                    }
                    None => {
                        let d = free.pop()?;
                        p.steps.push(Step::Mov { d, a: reg[a]? });
                        bad = Some(d);
                    }
                    Some(all) => p.steps.push(Step::Bin { k: BinK::Or, d: all, a: all, b: reg[a]? }),
                },
                LaneOp::Range(a, by) => {
                    let d = free.pop()?;
                    p.steps.push(Step::Bin { k: BinK::Add, d, a: reg[a]?, b: reg[by]? });
                    match far {
                        None => far = Some(d),
                        Some(all) => {
                            p.steps.push(Step::Bin { k: BinK::Or, d: all, a: all, b: d });
                            free.push(d);
                        }
                    }
                }
                LaneOp::Store(pointer, a) => kept.push(Step::Store { s: reg[a]?, pointer, offset }),
                LaneOp::Join(total, a) => {
                    let (j, ref parts) = p.totals[total];
                    let steps = p.join(j, parts[copy as usize], reg[a]?, false);
                    if late { kept.extend(steps) } else { p.steps.extend(steps) }
                }
            }
            if made.is_some() {
                reg[n] = made;
            }
            // A result nothing reads gives its register back at once.
            let unread = made.is_some() && last[n] == 0;
            for v in used.into_iter().chain(unread.then_some(n)) {
                if (last[v] == n || v == n)
                    && let Some(r) = reg[v].take()
                {
                    free.push(r);
                }
            }
        }
    }
    if let Some(a) = far {
        // Numbers within the range are now 0 to 2^41. If any is not, make a negative number of it.
        let d = free.pop()?;
        p.steps.push(Step::Shift { k: BinK::Shr, d: a, a, by: 41 });
        p.steps.push(Step::Bin { k: BinK::Xor, d, a, b: a });
        p.steps.push(Step::Bin { k: BinK::Sub, d, a: d, b: a });
        match bad {
            None => bad = Some(d),
            Some(all) => p.steps.push(Step::Bin { k: BinK::Or, d: all, a: all, b: d }),
        }
    }
    if let Some(a) = bad {
        p.steps.push(Step::Check { a });
    }
    p.steps.extend(kept);
    for (j, parts) in &p.totals {
        let joined: Vec<Step> = parts[1..].iter().flat_map(|x| p.join(*j, parts[0], *x, true)).collect();
        p.finish.extend(joined);
    }
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{Target, compile};

    /// Each program of `tests/totals.txt` says how many loops get batches, with the copies that other parts make.
    #[test]
    fn the_right_loops_get_batches() {
        crate::opt::set_level(3);
        crate::opt::set_hypo(crate::hypo::Parts(crate::hypo::Parts::DEEP | crate::hypo::Parts::SIMD));
        let registers: Vec<u8> = (0..24).collect();
        let mut wrong = Vec::new();
        for part in include_str!("../tests/totals.txt").split("//// ").filter(|p| !p.trim().is_empty()) {
            let (head, source) = part.split_once('\n').unwrap();
            let m = compile(source, std::path::Path::new("t.bt"), Target::LinuxX64).unwrap();
            for count in [24, 16] {
                let fast = m.funcs.iter().filter(|f| !f.name.starts_with("__")).cloned().map(|mut f| {
                    run(&mut f, &registers[..count], Worth { total: 0, whole: 0 });
                    f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(i, Inst::Lanes(..))).count()
                });
                let fast = fast.sum::<usize>();
                if format!("{fast} fast") != head.split(": ").nth(1).unwrap() {
                    wrong.push(format!("{head}, but {fast} with {count} registers"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Nothing reads the first line of this loop, so the second has to move up to its registers.
    #[test]
    fn an_unused_line_leaves_nothing_behind() {
        crate::opt::set_level(3);
        crate::opt::set_hypo(crate::hypo::Parts(crate::hypo::Parts::DEEP | crate::hypo::Parts::SIMD));
        let source = "fn f(ys: [int], n: int) -> int {\nif n > 99 { return f(ys, 99) }\nfor i in 0..len(ys) { ys[i] = i * 3 - 7 }\nn\n}\nprint! f([1], 2)\n";
        let m = compile(source, std::path::Path::new("t.bt"), Target::LinuxX64).unwrap();
        let mut f = m.funcs.into_iter().find(|f| f.name == "f").unwrap();
        for header in (0..f.blocks.len()).filter(|b| counts_up(&f, *b)).collect::<Vec<_>>() {
            let (Inst::Bin(_, _, counter, _), Term::Br(_, first, _)) = (f.blocks[header].insts[0].clone(), f.blocks[header].term.clone()) else { unreachable!() };
            let d = f.nvregs;
            f.nvregs += 2;
            f.blocks[first].insts.splice(0..0, [Inst::Bin(BinK::Mul, d, counter, Op::C(5)), Inst::Bin(BinK::Xor, d + 1, Op::V(d), Op::C(1))]);
        }
        run(&mut f, &(0..24).collect::<Vec<u8>>(), Worth { total: 0, whole: 0 });
        let lanes: Vec<&Lanes> = f.blocks.iter().flat_map(|b| &b.insts).filter_map(|i| if let Inst::Lanes(_, l) = i { Some(&**l) } else { None }).collect();
        assert_eq!(lanes.len(), 1);
        let used: Vec<usize> = lanes[0].ops.iter().filter_map(|o| if let LaneOp::Line(n, _) = o { Some(*n) } else { None }).collect();
        assert_eq!((used, lanes[0].lines), (vec![0], 1));
    }
}
