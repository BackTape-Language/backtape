//! The one intermediate form: the interpreter runs it, the back ends compile it, `.btb` stores it,
//! and the decompiler rebuilds it from machine code. Virtual registers are 64-bit and mutable.

pub type V = u32;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Op {
    V(V),
    C(i64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinK {
    Add,
    Sub,
    Mul,
    SDiv,
    UDiv,
    SRem,
    URem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    MulH,
    UMulH,
    FAdd,
    FSub,
    FMul,
    FDiv,
    Eq,
    Ne,
    Lt,
    Le,
    ULt,
    ULe,
    FEq,
    FNe,
    FLt,
    FLe,
}

pub const BIN_KINDS: [BinK; 29] = [
    BinK::Add,
    BinK::Sub,
    BinK::Mul,
    BinK::SDiv,
    BinK::UDiv,
    BinK::SRem,
    BinK::URem,
    BinK::And,
    BinK::Or,
    BinK::Xor,
    BinK::Shl,
    BinK::Shr,
    BinK::Sar,
    BinK::MulH,
    BinK::UMulH,
    BinK::FAdd,
    BinK::FSub,
    BinK::FMul,
    BinK::FDiv,
    BinK::Eq,
    BinK::Ne,
    BinK::Lt,
    BinK::Le,
    BinK::ULt,
    BinK::ULe,
    BinK::FEq,
    BinK::FNe,
    BinK::FLt,
    BinK::FLe,
];

impl BinK {
    pub fn is_compare(self) -> bool {
        use BinK::*;
        matches!(self, Eq | Ne | Lt | Le | ULt | ULe | FEq | FNe | FLt | FLe)
    }

    /// The result for two known values. `None` where the machine would fault.
    pub fn eval(self, a: i64, b: i64) -> Option<i64> {
        use BinK::*;
        let (fa, fb) = (f64::from_bits(a as u64), f64::from_bits(b as u64));
        let float = |x: f64| x.to_bits() as i64;
        Some(match self {
            Add => a.wrapping_add(b),
            Sub => a.wrapping_sub(b),
            Mul => a.wrapping_mul(b),
            SDiv => a.checked_div(b)?,
            UDiv => (a as u64).checked_div(b as u64)? as i64,
            SRem => a.checked_rem(b)?,
            URem => (a as u64).checked_rem(b as u64)? as i64,
            And => a & b,
            Or => a | b,
            Xor => a ^ b,
            Shl => a.wrapping_shl(b as u32),
            Shr => (a as u64).wrapping_shr(b as u32) as i64,
            Sar => a.wrapping_shr(b as u32),
            MulH => ((a as i128 * b as i128) >> 64) as i64,
            UMulH => ((a as u64 as u128 * b as u64 as u128) >> 64) as i64,
            FAdd => float(fa + fb),
            FSub => float(fa - fb),
            FMul => float(fa * fb),
            FDiv => float(fa / fb),
            Eq => (a == b) as i64,
            Ne => (a != b) as i64,
            Lt => (a < b) as i64,
            Le => (a <= b) as i64,
            ULt => ((a as u64) < (b as u64)) as i64,
            ULe => ((a as u64) <= (b as u64)) as i64,
            FEq => (fa == fb) as i64,
            FNe => (fa != fb) as i64,
            FLt => (fa < fb) as i64,
            FLe => (fa <= fb) as i64,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnK {
    Neg,
    Not,
    IToF,
    FToI,
    FNeg,
    FSqrt,
    FFloor,
    FAbs,
}

pub const UN_KINDS: [UnK; 8] =
    [UnK::Neg, UnK::Not, UnK::IToF, UnK::FToI, UnK::FNeg, UnK::FSqrt, UnK::FFloor, UnK::FAbs];

impl UnK {
    pub fn eval(self, a: i64) -> i64 {
        let f = f64::from_bits(a as u64);
        let float = |x: f64| x.to_bits() as i64;
        match self {
            UnK::Neg => a.wrapping_neg(),
            UnK::Not => !a,
            UnK::IToF => float(a as f64),
            // Same result on every target: NaN is 0, out of range saturates.
            UnK::FToI => f as i64,
            UnK::FNeg => a ^ i64::MIN,
            UnK::FSqrt => float(f.sqrt()),
            UnK::FFloor => float(f.floor()),
            UnK::FAbs => a & i64::MAX,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Inst {
    Mov(V, Op),
    Bin(BinK, V, Op, Op),
    Un(UnK, V, Op),
    /// dst, address, offset, size in bytes. Zero-extends.
    Load(V, Op, i64, u8),
    /// address, offset, value, size.
    Store(Op, i64, Op, u8),
    Call(Option<V>, usize, Vec<Op>),
    CallPtr(Option<V>, Op, Vec<Op>),
    /// Calls an imported C function.
    CallExt(Option<V>, usize, Vec<Op>),
    /// Linux system call; the first operand is the number.
    Syscall(V, Vec<Op>),
    FuncAddr(V, usize),
    /// Address of read-only data.
    Data(V, u32),
    /// Address of zeroed memory.
    Bss(V, u32),
    /// Linux `clone`: the new thread calls `func(arg)` on `stack`, and the kernel clears `ctid` when
    /// it ends. Operands: func, arg, stack top, ctid address.
    Clone(V, Op, Op, Op, Op),
    /// Calls `func(arg)` on the stack that ends at `top` (or this one if `top` is 0), after saving
    /// the stack pointer and callee-saved registers in the 32-word `area`. Gives 0 when the call
    /// returns and 1 if `Escape(area)` ran in the meantime. Operands: func, arg, top, area.
    Protect(V, Op, Op, Op, Op),
    /// Goes back to the `Protect` that filled `area`. Does not return.
    Escape(Op),
    /// Does whole batches of trips of a loop, two numbers at a time, and gives how many trips it did. Only
    /// Hyper-O makes it, right before machine code is written.
    #[cfg(feature = "hypo")]
    Lanes(V, Box<Lanes>),
    /// Where the stack was when this function was called. Made where `Lanes` is.
    #[cfg(feature = "hypo")]
    Entry(V),
    /// Runs an inner loop for several trips of the loop around it, and gives how many of them, counted from
    /// the first, are finished. All its `Lane` instructions follow it at once, in order.
    #[cfg(feature = "hypo")]
    Race(V, Box<crate::hypo_pairs::Race>),
    /// What a `Race` leaves: the rounds it took (0), then its results.
    #[cfg(feature = "hypo")]
    Lane(V, usize),
    /// `d = if x k y { a } else { b }` without a jump. `k` is a comparison, or `And` for `x & y != 0`. If the last
    /// field is true, it is `a + 1` instead of `a`, which only arm64 can do. Made right before machine code is written.
    #[cfg(feature = "hypo")]
    Pick(BinK, V, Op, Op, Op, Op, bool),
}

/// What `Inst::Lanes` does. An operation is named by its place in `ops`.
#[cfg(feature = "hypo")]
#[derive(Clone, Debug)]
pub struct Lanes {
    /// The trips that are left, then the pointers, then the values that stay the same, then for each line its
    /// second and its first number.
    pub args: Vec<Op>,
    pub pointers: usize,
    pub lines: usize,
    pub ops: Vec<LaneOp>,
    /// What each total starts with in every lane, by its place among the values that stay the same. `Lane`
    /// instructions behind this one take two parts of each total, counted from 1.
    pub totals: Vec<(Join, usize)>,
}

#[cfg(feature = "hypo")]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LaneOp {
    /// The next numbers at a pointer.
    Load(usize),
    /// A value that stays the same.
    Same(usize),
    /// Numbers with the same distance from trip to trip. The second is the value that is twice this distance.
    Line(usize, usize),
    Bin(BinK, usize, usize),
    Shift(BinK, usize, u8),
    Sqrt(usize),
    /// All bits where it is true: `Lt`, `Eq`, `FLt`, `FLe` or `FEq`.
    Cmp(BinK, usize, usize),
    /// The second where the first is set, and the third elsewhere.
    Pick(usize, usize, usize),
    /// Ends the work before this batch if the operation gave a negative number.
    Check(usize),
    /// Ends it if the operation gave a number outside of -2^40..2^40. The second is the value 2^40.
    Range(usize, usize),
    /// Pointer, operation.
    Store(usize, usize),
    /// Total, operation.
    Join(usize, usize),
}

/// How a total grows. The order of the numbers makes no difference to any of these.
#[cfg(feature = "hypo")]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Join {
    /// `Add`, `Sub`, `And`, `Or` or `Xor`.
    Bin(BinK),
    /// The number replaces the total if the total is less, by `Lt` or `FLt`.
    Most(BinK),
    /// The number replaces the total if it is less.
    Least(BinK),
}

#[derive(Clone, Debug)]
pub enum Term {
    Jmp(usize),
    /// value != 0 ? first : second
    Br(Op, usize, usize),
    Ret(Op),
    Switch(Op, Vec<(i64, usize)>, usize),
    /// Never reached: the block ends in a call that exits.
    Trap,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub insts: Vec<Inst>,
    pub term: Term,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub params: u32,
    pub nvregs: u32,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    pub lib: String,
    pub symbol: String,
    /// Which arguments, and whether the result, travel in floating-point registers.
    pub float_params: u32,
    pub float_ret: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    /// C symbols a shared library offers, with the function behind each.
    pub exports: Vec<(String, usize)>,
    /// For each export of a C library: which values arrive as floats, and whether one goes back.
    /// Empty when all are whole numbers.
    pub floats: Vec<(u32, bool)>,
    pub funcs: Vec<Func>,
    pub imports: Vec<Import>,
    pub data: Vec<u8>,
    pub bss: u32,
    pub main: usize,
    /// Which functions can reach themselves; native code checks the stack in these.
    pub guard: Vec<bool>,
    /// Called when that check fails.
    pub overflow: Option<usize>,
    /// `__hypo_run` and `__hypo_go_on`, until the loops that go on all cores are found.
    #[cfg(feature = "hypo")]
    pub hypo_run: Option<(usize, usize)>,
}

impl Inst {
    pub fn def(&self) -> Option<V> {
        use Inst::*;
        match self {
            Mov(d, _) | Bin(_, d, ..) | Un(_, d, _) | Load(d, ..) | Syscall(d, _) | FuncAddr(d, _)
            | Data(d, _) | Bss(d, _) | Clone(d, ..) | Protect(d, ..) => Some(*d),
            Call(d, ..) | CallPtr(d, ..) | CallExt(d, ..) => *d,
            Store(..) | Escape(..) => None,
            #[cfg(feature = "hypo")]
            Lanes(d, _) | Entry(d) | Race(d, _) | Lane(d, _) | Pick(_, d, ..) => Some(*d),
        }
    }

    pub fn set_def(&mut self, v: V) {
        use Inst::*;
        match self {
            Mov(d, _) | Bin(_, d, ..) | Un(_, d, _) | Load(d, ..) | Syscall(d, _) | FuncAddr(d, _)
            | Data(d, _) | Bss(d, _) | Clone(d, ..) | Protect(d, ..) => *d = v,
            Call(d, ..) | CallPtr(d, ..) | CallExt(d, ..) => *d = Some(v),
            Store(..) | Escape(..) => {}
            #[cfg(feature = "hypo")]
            Lanes(d, _) | Entry(d) | Race(d, _) | Lane(d, _) | Pick(_, d, ..) => *d = v,
        }
    }

    pub fn each_use(&mut self, f: &mut impl FnMut(&mut Op)) {
        use Inst::*;
        match self {
            Mov(_, a) | Un(_, _, a) | Load(_, a, ..) => f(a),
            Bin(_, _, a, b) | Store(a, _, b, _) => {
                f(a);
                f(b);
            }
            Call(_, _, args) | CallExt(_, _, args) | Syscall(_, args) => args.iter_mut().for_each(f),
            CallPtr(_, p, args) => {
                f(p);
                args.iter_mut().for_each(f);
            }
            Clone(_, a, b, c, d) | Protect(_, a, b, c, d) => {
                f(a);
                f(b);
                f(c);
                f(d);
            }
            Escape(a) => f(a),
            #[cfg(feature = "hypo")]
            Pick(_, _, a, b, c, d, _) => {
                f(a);
                f(b);
                f(c);
                f(d);
            }
            #[cfg(feature = "hypo")]
            Lanes(_, l) => l.args.iter_mut().for_each(f),
            #[cfg(feature = "hypo")]
            Race(_, r) => r.args.iter_mut().for_each(f),
            #[cfg(feature = "hypo")]
            Entry(_) | Lane(..) => {}
            FuncAddr(..) | Data(..) | Bss(..) => {}
        }
    }

    /// Changes the vector registers that a called function may change.
    pub fn is_lanes(&self) -> bool {
        #[cfg(feature = "hypo")]
        return matches!(self, Inst::Lanes(..) | Inst::Race(..));
        #[cfg(not(feature = "hypo"))]
        false
    }

    pub fn is_call(&self) -> bool {
        matches!(
            self,
            Inst::Call(..)
                | Inst::CallPtr(..)
                | Inst::CallExt(..)
                | Inst::Syscall(..)
                | Inst::Clone(..)
                | Inst::Protect(..)
                | Inst::Escape(..)
        )
    }

    /// Can be dropped when nothing reads the result.
    pub fn is_pure(&self) -> bool {
        match self {
            Inst::Mov(..) | Inst::Un(..) | Inst::FuncAddr(..) | Inst::Data(..) | Inst::Bss(..) => true,
            Inst::Bin(k, _, _, b) => {
                !matches!(k, BinK::SDiv | BinK::UDiv | BinK::SRem | BinK::URem) || matches!(b, Op::C(c) if *c != 0 && *c != -1)
            }
            _ => false,
        }
    }
}

impl Term {
    pub fn each_use(&mut self, f: &mut impl FnMut(&mut Op)) {
        match self {
            Term::Br(a, ..) | Term::Ret(a) | Term::Switch(a, ..) => f(a),
            Term::Jmp(_) | Term::Trap => {}
        }
    }

    pub fn each_target(&mut self, f: &mut impl FnMut(&mut usize)) {
        match self {
            Term::Jmp(t) => f(t),
            Term::Br(_, a, b) => {
                f(a);
                f(b);
            }
            Term::Switch(_, cases, other) => {
                cases.iter_mut().for_each(|c| f(&mut c.1));
                f(other);
            }
            Term::Ret(_) | Term::Trap => {}
        }
    }

    /// The blocks this can go to.
    pub fn targets(&self) -> Targets {
        let few = |n, few| Targets { few, from: 0, to: n, many: Vec::new() };
        match self {
            Term::Jmp(t) => few(1, [*t, 0]),
            Term::Br(_, a, b) => few(2, [*a, *b]),
            Term::Switch(_, cases, other) => {
                let many: Vec<usize> = cases.iter().map(|c| c.1).chain([*other]).collect();
                Targets { few: [0; 2], from: 0, to: many.len(), many }
            }
            Term::Ret(_) | Term::Trap => few(0, [0; 2]),
        }
    }
}

/// A short list of blocks. The passes ask for it millions of times, so only a `Switch` needs memory for it.
pub struct Targets {
    few: [usize; 2],
    from: usize,
    to: usize,
    many: Vec<usize>,
}

impl std::ops::Deref for Targets {
    type Target = [usize];
    fn deref(&self) -> &[usize] {
        &(if self.many.is_empty() { &self.few[..] } else { &self.many })[self.from..self.to]
    }
}

impl Iterator for Targets {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let first = self.first().copied()?;
        self.from += 1;
        Some(first)
    }
}

impl DoubleEndedIterator for Targets {
    fn next_back(&mut self) -> Option<usize> {
        let last = (**self).last().copied()?;
        self.to -= 1;
        Some(last)
    }
}
