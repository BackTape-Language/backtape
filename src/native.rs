//! What the two code generators and the three object writers share, including register allocation.

use crate::compile::Target;
use crate::ir::*;

/// The BSS slot holding the lowest stack address the main thread may recurse to.
pub const STACK_FLOOR: u32 = 10 * 8;
/// Whether the processor has AVX2: 0 not asked yet, 1 no, 2 yes. This word is kept free for it: the runtime does
/// not use it, and programs cannot name `__global`.
#[cfg(feature = "hypo")]
pub const HAS_AVX2: u32 = 12 * 8;
/// Where a Python module keeps the low end of its own stack (word 2 of its state, after the 24576
/// words the runtime uses). Windows wants it in the thread block while code runs on that stack.
pub const MODULE_STACK_LOW: u32 = (24576 + 2) * 8;

/// How far below its starting point the main stack may grow.
pub fn stack_budget(target: Target) -> i64 {
    match target {
        // Linux gives 8 MB unless told otherwise.
        Target::LinuxX64 | Target::LinuxArm => 7 << 20,
        _ => 62 << 20,
    }
}

/// Where code refers to something whose address is only known once the file is laid out.
#[derive(Clone, Copy, Debug)]
pub enum Sym {
    Data(u32),
    Bss(u32),
    /// The slot that will hold the address of an imported function.
    Import(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Reloc {
    pub at: usize,
    pub sym: Sym,
}

pub struct Code {
    pub text: Vec<u8>,
    pub relocs: Vec<Reloc>,
    /// Where each function starts in `text`.
    pub starts: Vec<usize>,
}

/// Load addresses chosen by an object writer.
pub struct Layout {
    pub text: u64,
    pub data: u64,
    pub bss: u64,
    /// Address of each import's slot.
    pub imports: Vec<u64>,
}

impl Layout {
    pub fn address(&self, s: Sym) -> u64 {
        match s {
            Sym::Data(o) => self.data + o as u64,
            Sym::Bss(o) => self.bss + o as u64,
            Sym::Import(i) => self.imports[i],
        }
    }
}

/// Where the C calling convention wants one argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Int(usize),
    Float(usize),
    Stack(usize),
}

/// What the code generators need to know of each import's floats.
pub fn floats(module: &Module) -> Vec<(u32, bool)> {
    module.imports.iter().map(|i| (i.float_params, i.float_ret)).collect()
}

/// Places `n` arguments. `positional` is Windows, where the position picks the register of either
/// kind; elsewhere whole numbers and floats are counted separately.
pub fn places(n: usize, floats: u32, int_regs: usize, float_regs: usize, positional: bool) -> Vec<Place> {
    let (mut ints, mut fps, mut stack) = (0, 0, 0);
    (0..n)
        .map(|i| {
            let float = i < 32 && floats >> i & 1 != 0;
            let (next, limit) = if float { (&mut fps, float_regs) } else { (&mut ints, int_regs) };
            let k = if positional { i } else { *next };
            if k < limit {
                *next += 1;
                if float { Place::Float(k) } else { Place::Int(k) }
            } else {
                stack += 1;
                Place::Stack(stack - 1)
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Loc {
    Reg(u8),
    /// A floating-point register.
    Fp(u8),
    Spill(u32),
}

/// The registers a back end offers, caller-saved and callee-saved.
pub struct Regs {
    pub caller: &'static [u8],
    pub callee: &'static [u8],
    pub fp_caller: &'static [u8],
    pub fp_callee: &'static [u8],
    /// Whether `Inst::Lanes` also uses the caller-saved registers for whole numbers.
    pub lanes_change_ints: bool,
}

pub struct Alloc {
    pub loc: Vec<Loc>,
    pub spills: u32,
    /// Callee-saved registers the function uses, to be saved on entry.
    pub saved: Vec<u8>,
    pub fp_saved: Vec<u8>,
    /// Block emission order.
    pub order: Vec<usize>,
    pub uses: Vec<u32>,
}

/// Reverse postorder: a block comes before what it leads to, loops stay together.
fn block_order(f: &Func) -> Vec<usize> {
    let mut seen = vec![false; f.blocks.len()];
    let mut post = Vec::new();
    let mut stack = vec![(0usize, f.blocks[0].term.targets())];
    seen[0] = true;
    while let Some((b, mut next)) = stack.pop() {
        // Visit the last target first so the first one ends up right after this block.
        match next.next_back() {
            Some(t) => {
                stack.push((b, next));
                if !seen[t] {
                    seen[t] = true;
                    stack.push((t, f.blocks[t].term.targets()));
                }
            }
            None => post.push(b),
        }
    }
    post.reverse();
    post
}

/// How deeply each block sits inside loops.
fn loop_depth(f: &Func, order: &[usize]) -> Vec<u32> {
    let mut pos = vec![usize::MAX; f.blocks.len()];
    for (i, &b) in order.iter().enumerate() {
        pos[b] = i;
    }
    // Difference array over positions: a jump backwards marks everything in between.
    let mut delta = vec![0i32; order.len() + 1];
    for (i, &b) in order.iter().enumerate() {
        for t in f.blocks[b].term.targets() {
            if pos[t] <= i {
                delta[pos[t]] += 1;
                delta[i + 1] -= 1;
            }
        }
    }
    let mut depth = vec![0; f.blocks.len()];
    let mut d = 0;
    for (i, &b) in order.iter().enumerate() {
        d += delta[i];
        depth[b] = d as u32;
    }
    depth
}

/// For each block, the registers whose value it or what follows still reads.
pub fn live_in(f: &mut Func) -> Vec<Vec<u64>> {
    let words = (f.nvregs as usize).div_ceil(64).max(1);
    // What each block reads before it writes it, and what it does not write. Then blocks need no second look.
    let mut live = vec![vec![0u64; words]; f.blocks.len()];
    let mut kept = vec![vec![!0u64; words]; f.blocks.len()];
    for ((block, live), kept) in f.blocks.iter_mut().zip(&mut live).zip(&mut kept) {
        let read = |live: &mut Vec<u64>, op: &Op| {
            if let Op::V(v) = op {
                live[*v as usize / 64] |= 1 << (v % 64);
            }
        };
        block.term.each_use(&mut |op| read(live, op));
        for i in block.insts.iter_mut().rev() {
            if let Some(d) = i.def() {
                live[d as usize / 64] &= !(1 << (d % 64));
                kept[d as usize / 64] &= !(1 << (d % 64));
            }
            i.each_use(&mut |op| read(live, op));
        }
    }
    // From the end of the program to its start, which is the way this travels: then a few rounds are enough. Blocks that
    // nothing reaches come last, and only they read what they find in each other.
    let mut order = block_order(f);
    order.reverse();
    let mut reached = vec![false; f.blocks.len()];
    order.iter().for_each(|&b| reached[b] = true);
    order.extend((0..f.blocks.len()).rev().filter(|&b| !reached[b]));
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut now = std::mem::take(&mut live[b]);
            for t in f.blocks[b].term.targets().filter(|t| *t != b) {
                for ((now, next), kept) in now.iter_mut().zip(&live[t]).zip(&kept[b]) {
                    let new = *now | next & kept;
                    changed |= new != *now;
                    *now = new;
                }
            }
            live[b] = now;
        }
    }
    live
}

type Ranges = Vec<(u32, u32)>;

fn overlaps(taken: &Ranges, want: &Ranges) -> bool {
    want.iter().any(|&(s, e)| {
        let i = taken.partition_point(|r| r.1 <= s);
        i < taken.len() && taken[i].0 < e
    })
}

fn occupy(taken: &mut Ranges, add: &Ranges) {
    for &r in add {
        let i = taken.partition_point(|t| t.0 < r.0);
        taken.insert(i, r);
    }
}

fn used(i: &mut Inst) -> Vec<V> {
    let mut out = Vec::new();
    i.each_use(&mut |op| {
        if let Op::V(v) = op {
            out.push(*v);
        }
    });
    out
}

/// Which values are mostly handled by floating-point instructions.
fn float_values(f: &mut Func) -> Vec<bool> {
    let mut votes = vec![0i32; f.nvregs as usize];
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        let (def_float, use_float) = match i {
            Inst::Bin(k, ..) => {
                use BinK::*;
                let arithmetic = matches!(k, FAdd | FSub | FMul | FDiv);
                (Some(arithmetic), Some(arithmetic || matches!(k, FEq | FNe | FLt | FLe)))
            }
            Inst::Un(k, ..) => (Some(*k != UnK::FToI && !matches!(k, UnK::Neg | UnK::Not)), Some(matches!(k, UnK::FToI | UnK::FSqrt | UnK::FFloor))),
            _ => (None, None),
        };
        let weigh = |float: bool| if float { 2 } else { -1 };
        if let (Some(d), Some(float)) = (i.def(), def_float) {
            votes[d as usize] += weigh(float);
        }
        if let Some(float) = use_float {
            for v in used(i) {
                votes[v as usize] += weigh(float);
            }
        }
    }
    // A copy takes after the other side.
    for _ in 0..2 {
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::Mov(d, Op::V(s)) = *i {
                let (d, s) = (d as usize, s as usize);
                if votes[d] == 0 {
                    votes[d] = votes[s].signum();
                } else if votes[s] == 0 {
                    votes[s] = votes[d].signum();
                }
            }
        }
    }
    votes.into_iter().map(|v| v > 0).collect()
}

pub fn allocate(f: &mut Func, regs: &Regs) -> Alloc {
    let float = float_values(f);
    let n = f.nvregs as usize;
    let words = n.div_ceil(64).max(1);
    let order = block_order(f);
    let depth = loop_depth(f, &order);
    let live_in = live_in(f);

    // Live ranges. Instruction i reads at position 2i and writes at 2i+1; ranges are half open.
    let mut ranges: Vec<Ranges> = vec![Vec::new(); n];
    let mut weight = vec![0u64; n];
    let (mut calls, mut fp_calls) = (Vec::new(), Vec::new());
    let mut uses = vec![0u32; n];
    let mut moves: Vec<Vec<V>> = vec![Vec::new(); n];
    let mut start = 2u32;
    let mut starts = Vec::new();
    for &b in &order {
        starts.push(start);
        start += 2 * (f.blocks[b].insts.len() as u32 + 1);
    }
    let mut open = vec![0u32; n];
    for (oi, &b) in order.iter().enumerate() {
        let from = starts[oi];
        let heat = 10u64.pow(depth[b].min(5));
        let block = &mut f.blocks[b];
        let end = from + 2 * (block.insts.len() as u32 + 1);
        // `open[v]` is the end of the range being built while walking backwards.
        let mut live = vec![0u64; words];
        for t in block.term.targets() {
            live.iter_mut().zip(&live_in[t]).for_each(|(a, b)| *a |= b);
        }
        for w in 0..words {
            let mut bits = live[w];
            while bits != 0 {
                open[w * 64 + bits.trailing_zeros() as usize] = end;
                bits &= bits - 1;
            }
        }
        let is_live = |live: &[u64], v: V| live[v as usize / 64] & (1 << (v % 64)) != 0;
        let term_at = end - 2;
        block.term.each_use(&mut |op| {
            if let Op::V(v) = *op {
                uses[v as usize] += 1;
                weight[v as usize] += heat;
                if !is_live(&live, v) {
                    live[v as usize / 64] |= 1 << (v % 64);
                    open[v as usize] = term_at + 1;
                }
            }
        });
        for (idx, i) in block.insts.iter_mut().enumerate().rev() {
            let at = from + 2 * idx as u32;
            if i.is_call() || i.is_lanes() {
                fp_calls.push(at);
                if i.is_call() || regs.lanes_change_ints {
                    calls.push(at);
                }
            }
            if let Inst::Mov(d, Op::V(s)) = *i {
                moves[d as usize].push(s);
                moves[s as usize].push(d);
            }
            if let Some(d) = i.def() {
                let d = d as usize;
                weight[d] += heat;
                if is_live(&live, d as V) {
                    ranges[d].push((at + 1, open[d]));
                    live[d / 64] &= !(1 << (d % 64));
                } else {
                    ranges[d].push((at + 1, at + 2));
                }
            }
            for v in used(i) {
                uses[v as usize] += 1;
                weight[v as usize] += heat;
                if !is_live(&live, v) {
                    live[v as usize / 64] |= 1 << (v % 64);
                    // Its arguments are read one by one while it already fills vector registers.
                    open[v as usize] = if i.is_lanes() { at + 2 } else { at + 1 };
                }
            }
        }
        for w in 0..words {
            let mut bits = live[w];
            while bits != 0 {
                let v = w * 64 + bits.trailing_zeros() as usize;
                ranges[v].push((from, open[v]));
                bits &= bits - 1;
            }
        }
    }
    // Parameters arrive before the first instruction.
    for p in 0..f.params as usize {
        ranges[p].push((0, 2));
    }
    for r in &mut ranges {
        r.sort_unstable();
        let mut out: Ranges = Vec::with_capacity(r.len());
        for &(s, e) in r.iter() {
            match out.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => out.push((s, e)),
            }
        }
        *r = out;
    }
    calls.sort_unstable();
    fp_calls.sort_unstable();
    let crosses = |r: &Ranges, calls: &[u32]| {
        r.iter().any(|&(s, e)| {
            let i = calls.partition_point(|&c| c < s);
            i < calls.len() && calls[i] + 1 < e
        })
    };

    let mut by_weight: Vec<usize> = (0..n).filter(|&v| !ranges[v].is_empty()).collect();
    by_weight.sort_by_key(|&v| (std::cmp::Reverse(weight[v]), v));
    // Integer registers are 0..32 here, floating-point ones 32..64.
    let mut taken: Vec<Ranges> = vec![Vec::new(); 64];
    let mut slots: Vec<Ranges> = Vec::new();
    let mut loc = vec![Loc::Spill(u32::MAX); n];
    let (mut saved, mut fp_saved) = (Vec::new(), Vec::new());
    for v in by_weight {
        let r = &ranges[v];
        let across = crosses(r, if float[v] { &fp_calls } else { &calls });
        let (caller, callee, bank) = if float[v] {
            (regs.fp_caller, regs.fp_callee, 32)
        } else {
            (regs.caller, regs.callee, 0)
        };
        let free = |reg: u8| !overlaps(&taken[bank + reg as usize], r);
        let allowed = |reg: u8| callee.contains(&reg) || (!across && caller.contains(&reg));
        let hint = moves[v].iter().find_map(|&m| match loc[m as usize] {
            Loc::Reg(reg) if !float[v] && allowed(reg) && free(reg) => Some(reg),
            Loc::Fp(reg) if float[v] && allowed(reg) && free(reg) => Some(reg),
            _ => None,
        });
        let reg = hint.or_else(|| {
            let first: &[u8] = if across { &[] } else { caller };
            first.iter().chain(callee).copied().find(|&reg| free(reg))
        });
        loc[v] = match reg {
            Some(reg) => {
                occupy(&mut taken[bank + reg as usize], r);
                let list = if float[v] { &mut fp_saved } else { &mut saved };
                if callee.contains(&reg) && !list.contains(&reg) {
                    list.push(reg);
                }
                if float[v] { Loc::Fp(reg) } else { Loc::Reg(reg) }
            }
            None => {
                let slot = slots.iter().position(|s| !overlaps(s, r)).unwrap_or_else(|| {
                    slots.push(Vec::new());
                    slots.len() - 1
                });
                occupy(&mut slots[slot], r);
                Loc::Spill(slot as u32)
            }
        };
    }
    // A register that is never live but is still written somewhere needs a harmless place for it.
    // Most functions have none, and then no slot is reserved: it would only cost frame space.
    let mut mentioned = vec![false; n];
    mentioned[..f.params as usize].fill(true);
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        for v in used(i).into_iter().chain(i.def()) {
            mentioned[v as usize] = true;
        }
    }
    for b in &mut f.blocks {
        b.term.each_use(&mut |op| {
            if let Op::V(v) = *op {
                mentioned[v as usize] = true;
            }
        });
    }
    let stray = (0..n).any(|v| mentioned[v] && loc[v] == Loc::Spill(u32::MAX));
    let spills = slots.len() as u32 + stray as u32;
    for l in &mut loc {
        if *l == Loc::Spill(u32::MAX) {
            *l = Loc::Spill(spills.saturating_sub(1));
        }
    }
    saved.sort_unstable();
    fp_saved.sort_unstable();
    Alloc { loc, spills, saved, fp_saved, order, uses }
}

/// Blocks that run before a function needs its stack frame, and the blocks where the frame is built.
pub struct Delay {
    /// No call, so no frame: these blocks leave with a bare return.
    pub early: Vec<bool>,
    /// The frame is built at the start of each of these.
    pub entry: Vec<bool>,
}

/// Finds the blocks of `f` that can run without a frame (those from the start that make no call and
/// lead nowhere that comes back), so that `fib(1)` need not build a frame to return its argument.
/// A parameter that the rest reads gets a copy at each frame-building block, so that the early blocks
/// can keep it in a register that needs no saving and the rest can keep it somewhere that survives
/// calls. Gives `None`, and leaves `f` as it was, when the function has no such split.
pub fn delay_frame(f: &mut Func) -> Option<Delay> {
    let n = f.blocks.len();
    let mut preds = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        for t in block.term.targets() {
            preds[t].push(b);
        }
    }
    let calls = |b: usize| f.blocks[b].insts.iter().any(Inst::is_call);
    if !preds[0].is_empty() || calls(0) {
        return None;
    }
    let mut early = vec![false; n];
    early[0] = true;
    let mut grew = true;
    while grew {
        grew = false;
        for b in 1..n {
            if !early[b] && !preds[b].is_empty() && preds[b].iter().all(|&p| early[p]) && !calls(b) {
                early[b] = true;
                grew = true;
            }
        }
    }
    let mut entry = vec![false; n];
    for b in (0..n).filter(|&b| early[b]) {
        for t in f.blocks[b].term.targets() {
            entry[t] |= !early[t];
        }
    }
    // The frame is built once, on the way in: nothing may come back to a block that builds it.
    if !entry.iter().any(|&e| e) || (0..n).any(|b| entry[b] && !preds[b].iter().all(|&p| early[p])) {
        return None;
    }
    // A value made in the early blocks may reach the rest only as a parameter, which gets a copy.
    let params = f.params;
    let mut made = vec![false; f.nvregs as usize];
    for b in (0..n).filter(|&b| early[b]) {
        for i in &f.blocks[b].insts {
            if let Some(d) = i.def() {
                made[d as usize] |= d >= params;
            }
        }
    }
    let mut read_late = vec![false; f.nvregs as usize];
    for b in (0..n).filter(|&b| !early[b]) {
        let block = &mut f.blocks[b];
        let mut note = |op: &mut Op| {
            if let Op::V(v) = *op {
                read_late[v as usize] = true;
            }
        };
        block.insts.iter_mut().for_each(|i| i.each_use(&mut note));
        block.term.each_use(&mut note);
    }
    if (0..made.len()).any(|v| made[v] && read_late[v]) {
        return None;
    }
    for p in (0..params).filter(|&p| read_late[p as usize]) {
        let copy = f.nvregs;
        f.nvregs += 1;
        for b in 0..n {
            if entry[b] {
                f.blocks[b].insts.insert(0, Inst::Mov(copy, Op::V(p)));
            }
        }
        for b in (0..n).filter(|&b| !early[b]) {
            let block = &mut f.blocks[b];
            // The copy itself keeps reading the parameter.
            let first = usize::from(entry[b]);
            let mut rename = |op: &mut Op| {
                if *op == Op::V(p) {
                    *op = Op::V(copy);
                }
            };
            for i in block.insts.iter_mut().skip(first) {
                i.each_use(&mut rename);
                if i.def() == Some(p) {
                    i.set_def(copy);
                }
            }
            block.term.each_use(&mut rename);
        }
    }
    Some(Delay { early, entry })
}

/// How many instructions at the end of `block` are an addition or subtraction followed only by the
/// test that its result did not overflow, whose outcome the block branches on. The first of them is
/// the `Add` or `Sub`; a back end can do it with the machine's own overflow flag and drop the rest.
/// Every shape here is one `arith` in `lower.rs` emits, and each test is true exactly when the signed
/// result is not out of range, which is what the flag says.
pub fn overflow_check(block: &Block, uses: &[u32]) -> Option<usize> {
    let n = block.insts.len();
    let Term::Br(Op::V(t), ..) = &block.term else { return None };
    let Some(Inst::Bin(BinK::Le, d, p, q)) = block.insts.last() else { return None };
    if d != t || uses[*t as usize] != 1 || n < 2 {
        return None;
    }
    let single = |v: &V| uses[*v as usize] == 1;
    // `a + c` and `a - c`: one comparison of the input with the result.
    if let Inst::Bin(k @ (BinK::Add | BinK::Sub), r, a @ Op::V(av), Op::C(c)) = &block.insts[n - 2] {
        let (r_op, c_neg) = (Op::V(*r), *c < 0);
        let expect = match (k, c_neg) {
            (BinK::Add, false) | (BinK::Sub, true) => (*a, r_op),
            _ => (r_op, *a),
        };
        if av != r && (*p, *q) == expect {
            return Some(2);
        }
    }
    // Two variables: the sign of `(a ^ r) & (b ^ r)` for a sum, `(a ^ b) & (a ^ r)` for a difference.
    if n >= 5
        && let [Inst::Bin(k @ (BinK::Add | BinK::Sub), r, a, b), Inst::Bin(BinK::Xor, x, xa, xb), Inst::Bin(BinK::Xor, y, ya, yb), Inst::Bin(BinK::And, w, Op::V(wx), Op::V(wy)), _] =
            &block.insts[n - 5..]
        && !matches!(b, Op::C(_))
        && (*p, *q) == (Op::C(0), Op::V(*w))
        && (wx, wy) == (x, y)
        && [x, y, w].into_iter().all(single)
        && *a != Op::V(*r)
        && *b != Op::V(*r)
    {
        let r_op = Op::V(*r);
        let shape = if *k == BinK::Add { ((xa, xb), (ya, yb)) == ((a, &r_op), (b, &r_op)) } else { ((xa, xb), (ya, yb)) == ((a, b), (a, &r_op)) };
        if shape {
            return Some(5);
        }
    }
    None
}

/// Whether a block ends in `p = x * y` and a branch that is taken if that did not overflow: how many instructions
/// it is, `p`, `x` and `y`. A constant `y` may have become a shift and an addition.
#[cfg(feature = "hypo")]
pub fn product_check(block: &Block, uses: &[u32]) -> Option<(usize, V, Op, Op)> {
    let Term::Br(Op::V(t), ..) = &block.term else { return None };
    let [before @ .., Inst::Bin(BinK::MulH, high, x, y), Inst::Bin(BinK::Sar, sign, Op::V(p), Op::C(63)), Inst::Bin(BinK::Eq, same, Op::V(l), Op::V(r))] = &block.insts[..]
    else {
        return None;
    };
    let single = |v: &V| uses[*v as usize] == 1;
    if same != t || (l, r) != (high, sign) || ![high, sign, same].into_iter().all(single) || [*x, *y].contains(&Op::V(*p)) {
        return None;
    }
    let made = match (before, y) {
        ([.., Inst::Bin(BinK::Mul, d, a, b)], _) if d == p && (a, b) == (x, y) => 1,
        ([.., Inst::Bin(BinK::Shl, d, a, Op::C(by))], Op::C(c)) if d == p && a == x && (1..62).contains(by) && *c == 1 << by => 1,
        ([.., Inst::Bin(BinK::Shl, s, a, Op::C(by)), Inst::Bin(k @ (BinK::Add | BinK::Sub), d, Op::V(b), e)], Op::C(c))
            if d == p && a == x && e == x && s == b && *x != Op::V(*s) && single(s) && (1..62).contains(by) && *c == (1 << by) + if *k == BinK::Add { 1 } else { -1 } =>
        {
            2
        }
        _ => return None,
    };
    Some((made + 3, *p, *x, *y))
}

/// The address and the index, if `insts` start with the load or the store of one element of eight bytes, and nothing
/// else needs the address of that element.
#[cfg(feature = "hypo")]
pub fn element(insts: &[Inst], uses: &[u32]) -> Option<(Op, Op)> {
    let [Inst::Bin(BinK::Shl, t, index @ Op::V(_), Op::C(3)), Inst::Bin(BinK::Add, u, Op::V(a), Op::V(b)), last, ..] = insts else { return None };
    let base = if b == t { a } else { b };
    if a == b || (a != t && b != t) || uses[*t as usize] != 1 || uses[*u as usize] != 1 {
        return None;
    }
    match last {
        Inst::Load(_, Op::V(p), 0, 8) if p == u => {}
        Inst::Store(Op::V(p), 0, v, 8) if p == u && *v != Op::V(*u) => {}
        _ => return None,
    }
    Some((Op::V(*base), *index))
}

/// The result, the base, the index and the shift, if `insts` start with `base + (index << shift)` and nothing else needs
/// the shifted number.
#[cfg(feature = "hypo")]
pub fn scaled(insts: &[Inst], uses: &[u32]) -> Option<(V, Op, Op, u8)> {
    let [Inst::Bin(BinK::Shl, t, index @ Op::V(_), Op::C(by @ 1..=3)), Inst::Bin(BinK::Add, d, a @ Op::V(_), b @ Op::V(_)), ..] = insts else { return None };
    let base = if *b == Op::V(*t) { a } else { b };
    if a == b || ![a, b].contains(&&Op::V(*t)) || uses[*t as usize] != 1 {
        return None;
    }
    Some((*d, *base, *index, *by as u8))
}

/// The number and the bits, if a block ends in `number & bits == 0` or `!= 0`. Which of the two it is, the caller
/// knows from that comparison.
#[cfg(feature = "hypo")]
pub fn bits_test(block: &Block, uses: &[u32]) -> Option<(Op, Op)> {
    match &block.insts[..] {
        [.., Inst::Bin(BinK::And, d, a, mask), Inst::Bin(BinK::Eq | BinK::Ne, _, Op::V(v), Op::C(0))] if d == v && uses[*d as usize] == 1 => Some((*a, *mask)),
        _ => None,
    }
}

#[cfg(test)]
mod overflow_tests {
    use super::*;

    fn block(insts: Vec<Inst>) -> Block {
        Block { insts, term: Term::Br(Op::V(9), 1, 2) }
    }
    const USES: [u32; 12] = [1; 12];

    #[cfg(feature = "hypo")]
    #[test]
    fn an_element_is_one_access_only_if_nothing_else_needs_its_address() {
        let (list, index, address) = (Op::V(1), Op::V(2), Op::V(4));
        let access = |last: Inst, by: i64, uses: &[u32]| element(&[Inst::Bin(BinK::Shl, 3, index, Op::C(by)), Inst::Bin(BinK::Add, 4, list, Op::V(3)), last], uses);
        let load = Inst::Load(5, address, 0, 8);
        assert_eq!(access(load.clone(), 3, &USES), Some((list, index)));
        assert_eq!(access(Inst::Store(address, 0, Op::V(5), 8), 3, &USES), Some((list, index)));
        assert_eq!(access(load.clone(), 2, &USES), None);
        assert_eq!(access(Inst::Load(5, address, 8, 8), 3, &USES), None);
        assert_eq!(access(Inst::Load(5, address, 0, 1), 3, &USES), None);
        assert_eq!(access(Inst::Load(5, list, 0, 8), 3, &USES), None);
        assert_eq!(access(Inst::Store(address, 0, address, 8), 3, &USES), None);
        let mut twice = USES;
        twice[4] = 2;
        assert_eq!(access(load, 3, &twice), None);
    }

    #[cfg(feature = "hypo")]
    #[test]
    fn products_are_recognised_only_when_the_result_is_the_product() {
        use BinK::*;
        let (x, y) = (Op::V(1), Op::V(2));
        let check = |mut made: Vec<Inst>, by: Op| {
            made.extend([Inst::Bin(MulH, 7, x, by), Inst::Bin(Sar, 8, Op::V(3), Op::C(63)), Inst::Bin(Eq, 9, Op::V(7), Op::V(8))]);
            product_check(&block(made), &USES).map(|p| p.0)
        };
        let shifted = |k, by| vec![Inst::Bin(Shl, 4, x, Op::C(by)), Inst::Bin(k, 3, Op::V(4), x)];
        assert_eq!(check(vec![Inst::Bin(Mul, 3, x, y)], y), Some(4));
        assert_eq!(check(vec![Inst::Bin(Shl, 3, x, Op::C(3))], Op::C(8)), Some(4));
        assert_eq!(check(shifted(Add, 1), Op::C(3)), Some(5));
        assert_eq!(check(shifted(Sub, 3), Op::C(7)), Some(5));
        // Another product, and something between the product and its test.
        assert_eq!(check(vec![Inst::Bin(Mul, 3, x, x)], y), None);
        assert_eq!(check(vec![Inst::Bin(Shl, 3, x, Op::C(3))], Op::C(9)), None);
        assert_eq!(check(shifted(Add, 1), Op::C(1)), None);
        assert_eq!(check(shifted(Sub, 2), Op::C(5)), None);
        assert_eq!(check(vec![Inst::Bin(Mul, 3, x, y), Inst::Bin(Add, 1, x, Op::C(1))], y), None);
    }

    #[test]
    fn constant_shapes() {
        let le = |p, q| Inst::Bin(BinK::Le, 9, p, q);
        let (a, r) = (Op::V(0), Op::V(1));
        for (k, c, p, q) in [(BinK::Add, 1, a, r), (BinK::Add, -1, r, a), (BinK::Sub, 1, r, a), (BinK::Sub, -1, a, r)] {
            let b = block(vec![Inst::Bin(k, 1, a, Op::C(c)), le(p, q)]);
            assert_eq!(overflow_check(&b, &USES), Some(2), "{k:?} {c}");
            let wrong = block(vec![Inst::Bin(k, 1, a, Op::C(c)), le(q, p)]);
            assert_eq!(overflow_check(&wrong, &USES), None, "{k:?} {c} reversed");
        }
    }

    #[test]
    fn variable_shapes() {
        let (a, b, r) = (Op::V(0), Op::V(2), Op::V(1));
        let tail = |x: Op, xb: Op, y: Op, yb: Op| {
            vec![
                Inst::Bin(BinK::Xor, 3, x, xb),
                Inst::Bin(BinK::Xor, 4, y, yb),
                Inst::Bin(BinK::And, 5, Op::V(3), Op::V(4)),
                Inst::Bin(BinK::Le, 9, Op::C(0), Op::V(5)),
            ]
        };
        let mut add = vec![Inst::Bin(BinK::Add, 1, a, b)];
        add.extend(tail(a, r, b, r));
        assert_eq!(overflow_check(&block(add.clone()), &USES), Some(5));
        let mut sub = vec![Inst::Bin(BinK::Sub, 1, a, b)];
        sub.extend(tail(a, b, a, r));
        assert_eq!(overflow_check(&block(sub), &USES), Some(5));
        // The sum's test after a subtraction is not the right one.
        let mut mixed = vec![Inst::Bin(BinK::Sub, 1, a, b)];
        mixed.extend(tail(a, r, b, r));
        assert_eq!(overflow_check(&block(mixed), &USES), None);
        // Something else reads a temporary: it must still be computed.
        let mut shared = USES;
        shared[3] = 2;
        assert_eq!(overflow_check(&block(add), &shared), None);
    }
}

#[cfg(test)]
mod alloc_tests {
    use super::*;

    const TEST_REGS: Regs = Regs { caller: &[9, 10, 11], callee: &[19, 20], fp_caller: &[0, 1], fp_callee: &[8], lanes_change_ints: true };

    /// `f(n) = n + 1`, in a numbering that skips two registers nothing mentions.
    fn add_one() -> Func {
        Func { name: "f".into(), params: 1, nvregs: 5, blocks: vec![Block { insts: vec![Inst::Bin(BinK::Add, 4, Op::V(0), Op::C(1))], term: Term::Ret(Op::V(4)) }] }
    }

    /// `fib(n)`: block 0 tests, block 1 returns `n`, block 2 recurses.
    fn fib() -> Func {
        use BinK::*;
        let rec = vec![
            Inst::Bin(Sub, 2, Op::V(0), Op::C(1)),
            Inst::Call(Some(3), 0, vec![Op::V(2)]),
            Inst::Bin(Sub, 4, Op::V(0), Op::C(2)),
            Inst::Call(Some(5), 0, vec![Op::V(4)]),
            Inst::Bin(Add, 6, Op::V(3), Op::V(5)),
        ];
        Func {
            name: "fib".into(),
            params: 1,
            nvregs: 7,
            blocks: vec![
                Block { insts: vec![Inst::Bin(Lt, 1, Op::V(0), Op::C(2))], term: Term::Br(Op::V(1), 1, 2) },
                Block { insts: vec![], term: Term::Ret(Op::V(0)) },
                Block { insts: rec, term: Term::Ret(Op::V(6)) },
            ],
        }
    }

    #[test]
    fn delay_frame_splits_fib() {
        let mut f = fib();
        let d = delay_frame(&mut f).expect("fib returns early");
        assert_eq!((d.early.clone(), d.entry.clone()), (vec![true, true, false], vec![false, false, true]));
        // The recursive block starts with a copy of the parameter and reads the copy.
        assert!(matches!(f.blocks[2].insts[0], Inst::Mov(7, Op::V(0))), "{:?}", f.blocks[2].insts);
        assert!(matches!(f.blocks[2].insts[1], Inst::Bin(BinK::Sub, 2, Op::V(7), Op::C(1))));
        assert_eq!(f.nvregs, 8);
        // The early blocks are untouched.
        assert!(matches!(f.blocks[1].term, Term::Ret(Op::V(0))));
    }

    #[test]
    fn delay_frame_refuses_a_value_that_flows_on() {
        let mut f = fib();
        // The recursive block reads what the test computed.
        f.blocks[2].insts.push(Inst::Bin(BinK::Add, 6, Op::V(6), Op::V(1)));
        let before = format!("{f:?}");
        assert!(delay_frame(&mut f).is_none());
        assert_eq!(format!("{f:?}"), before);
    }

    #[test]
    fn delay_frame_refuses_a_loop_back_into_the_frame() {
        let mut f = fib();
        f.blocks[2].term = Term::Br(Op::V(6), 2, 1);
        assert!(delay_frame(&mut f).is_none());
    }

    #[test]
    fn delay_frame_refuses_a_function_that_never_calls() {
        let mut f = fib();
        f.blocks[2].insts.retain(|i| !i.is_call());
        assert!(delay_frame(&mut f).is_none());
    }

    #[test]
    fn a_function_with_no_spills_reserves_no_slot() {
        let mut f = add_one();
        let alloc = allocate(&mut f, &TEST_REGS);
        assert_eq!(alloc.spills, 0);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "hypo")]
    #[test]
    fn the_runtime_leaves_the_word_for_avx2_alone() {
        let word = format!("__global({})", super::HAS_AVX2 / 8);
        for (name, text) in [("prelude", include_str!("prelude.bt")), ("clib", include_str!("clib.bt")), ("pyglue", include_str!("pyglue.bt"))] {
            assert!(!text.contains(&word), "{name} uses {word}");
        }
        assert_ne!(super::HAS_AVX2, super::STACK_FLOOR);
        let own = crate::compile::compile(&format!("print! peek64({word})\n"), std::path::Path::new("t.bt"), crate::compile::Target::LinuxX64);
        let said = own.err().expect("a program could write to it").msg;
        assert!(said.contains("belong to the runtime"), "{said}");
    }
}
