//! AArch64 code generation.

use crate::compile::Target;
use crate::ir::*;
use crate::native::*;

const XZR: u8 = 31;
// Scratch registers, never allocated.
const T0: u8 = 16;
const T1: u8 = 17;
const T2: u8 = 8;
// d0 and d1 are scratch; d8..d15 keep their low halves across calls.
const REGS: Regs = Regs {
    caller: &[9, 10, 11, 12, 13, 14, 15],
    callee: &[19, 20, 21, 22, 23, 24, 25, 26, 27, 28],
    fp_caller: &[16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31],
    fp_callee: &[8, 9, 10, 11, 12, 13, 14, 15],
    lanes_change_ints: false,
};

/// The vector registers that a call may change.
#[cfg(feature = "hypo")]
const VECTORS: [u8; 24] = [0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31];

const EQ: u32 = 0;
const NE: u32 = 1;
const LO: u32 = 3;
const MI: u32 = 4;
const LS: u32 = 9;
const LT: u32 = 11;
const LE: u32 = 13;

fn condition(k: BinK) -> u32 {
    match k {
        BinK::Eq | BinK::FEq => EQ,
        BinK::Ne | BinK::FNe => NE,
        BinK::Lt => LT,
        BinK::Le => LE,
        BinK::ULt => LO,
        BinK::ULe => LS,
        BinK::FLt => MI,
        BinK::FLe => LS,
        _ => unreachable!("not a comparison"),
    }
}

struct Asm {
    text: Vec<u8>,
    relocs: Vec<Reloc>,
    /// (position of the branch, function index)
    calls: Vec<(usize, usize)>,
    /// (position of a branch that does not link, function index)
    jumps: Vec<(usize, usize)>,
    /// (position of adr, function index)
    addresses: Vec<(usize, usize)>,
    /// For each import: which arguments are floats, and whether the result is.
    floats: Vec<(u32, bool)>,
    /// The same for the function being written, when C calls it with floats.
    own: (u32, bool),
    /// Make the next `Add` or `Sub` set the flags, so a test of overflow can use them.
    flags: bool,
    windows: bool,
    /// The block being written runs before the frame is built.
    /// What the last `Pick` compared, and where its code ended.
    #[cfg(feature = "hypo")]
    picked: Option<(usize, BinK, Op, Op)>,
    #[cfg(feature = "hypo")]
    early: bool,
    /// Where the last `Race` or `Lanes` left its results.
    #[cfg(feature = "hypo")]
    results: Vec<u8>,
}

/// How a pending branch inside a function is encoded.
#[derive(Clone, Copy)]
enum Jump {
    B,
    Cond(u32),
    Cbnz(u8),
}

struct Frame {
    alloc: Alloc,
    /// Bytes below the saved registers: outgoing arguments, then spill slots.
    size: u32,
    out: u32,
}

impl Asm {
    fn put(&mut self, word: u32) {
        self.text.extend_from_slice(&word.to_le_bytes());
    }

    fn patch(&mut self, at: usize, word: u32) {
        self.text[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }

    fn mov(&mut self, d: u8, s: u8) {
        if d != s {
            self.put(0xAA0003E0 | (s as u32) << 16 | d as u32);
        }
    }

    fn imm(&mut self, d: u8, v: i64) {
        let v = v as u64;
        let part = |i: u32| (v >> (16 * i)) as u32 & 0xFFFF;
        let ones = (0..4).filter(|&i| part(i) == 0xFFFF).count();
        let zeros = (0..4).filter(|&i| part(i) == 0).count();
        let inverted = ones > zeros;
        let skip = if inverted { 0xFFFF } else { 0 };
        let mut first = true;
        for i in 0..4 {
            if part(i) == skip && !(i == 3 && first) {
                continue;
            }
            let (base, value) = match (first, inverted) {
                (true, false) => (0xD2800000, part(i)),
                (true, true) => (0x92800000, !part(i) & 0xFFFF),
                (false, _) => (0xF2800000, part(i)),
            };
            self.put(base | i << 21 | value << 5 | d as u32);
            first = false;
        }
    }

    /// Three-register operation: `base | m << 16 | n << 5 | d`.
    fn rrr(&mut self, base: u32, d: u8, n: u8, m: u8) {
        self.put(base | (m as u32) << 16 | (n as u32) << 5 | d as u32);
    }

    /// `ldr`/`str` of `size` bytes at `[base + off]`.
    fn mem(&mut self, load: bool, size: u8, t: u8, base: u8, off: i64) {
        let (unsigned, scale) = match size {
            1 => (0x39000000u32, 1),
            2 => (0x79000000, 2),
            4 => (0xB9000000, 4),
            _ => (0xF9000000, 8),
        };
        let l = if load { 0x00400000 } else { 0 };
        if off >= 0 && off % scale == 0 && off / scale < 4096 {
            self.put(unsigned | l | ((off / scale) as u32) << 10 | (base as u32) << 5 | t as u32);
        } else if (-256..256).contains(&off) {
            // ldur / stur
            self.put((unsigned - 0x01000000) | l | ((off as u32) & 0x1FF) << 12 | (base as u32) << 5 | t as u32);
        } else {
            let a = if base == T1 { T0 } else { T1 };
            self.imm(a, off);
            if base == 31 {
                // add a, sp, a
                self.put(0x8B2063E0 | (a as u32) << 16 | a as u32);
            } else {
                self.rrr(0x8B000000, a, base, a);
            }
            self.put(unsigned | l | (a as u32) << 5 | t as u32);
        }
    }

    fn spill_offset(f: &Frame, slot: u32) -> i64 {
        (f.out + slot * 8) as i64
    }

    /// The register holding `op`, loading it into `scratch` if it is not in one.
    fn get(&mut self, f: &Frame, op: Op, scratch: u8) -> u8 {
        match op {
            Op::C(0) => XZR,
            Op::C(c) => {
                self.imm(scratch, c);
                scratch
            }
            Op::V(v) => match f.alloc.loc[v as usize] {
                Loc::Reg(r) => r,
                Loc::Fp(r) => {
                    self.fmov_from(scratch, r);
                    scratch
                }
                Loc::Spill(s) => {
                    self.mem(true, 8, scratch, 31, Self::spill_offset(f, s));
                    scratch
                }
            },
        }
    }

    /// Puts `op` into a particular register.
    fn into(&mut self, f: &Frame, op: Op, d: u8) {
        if op == Op::C(0) {
            self.imm(d, 0);
            return;
        }
        let r = self.get(f, op, d);
        self.mov(d, r);
    }

    /// Register to compute `v` in.
    fn dest(f: &Frame, v: V) -> u8 {
        match f.alloc.loc[v as usize] {
            Loc::Reg(r) => r,
            Loc::Fp(_) | Loc::Spill(_) => T0,
        }
    }

    fn done(&mut self, f: &Frame, v: V, r: u8) {
        match f.alloc.loc[v as usize] {
            Loc::Reg(home) => self.mov(home, r),
            Loc::Fp(home) => self.fmov_to(home, r),
            Loc::Spill(s) => self.mem(false, 8, r, 31, Self::spill_offset(f, s)),
        }
    }

    /// `fmov d, x`
    fn fmov_to(&mut self, d: u8, x: u8) {
        self.put(0x9E670000 | (x as u32) << 5 | d as u32);
    }

    /// `fmov x, d`
    fn fmov_from(&mut self, x: u8, d: u8) {
        self.put(0x9E660000 | (d as u32) << 5 | x as u32);
    }

    /// The floating-point register holding `op`, loading it into `scratch` if it is in none.
    fn fget(&mut self, f: &Frame, op: Op, scratch: u8) -> u8 {
        if let Op::V(v) = op
            && let Loc::Fp(r) = f.alloc.loc[v as usize]
        {
            return r;
        }
        let x = self.get(f, op, T0);
        self.fmov_to(scratch, x);
        scratch
    }

    fn fdest(f: &Frame, v: V) -> u8 {
        match f.alloc.loc[v as usize] {
            Loc::Fp(r) => r,
            _ => 0,
        }
    }

    fn fdone(&mut self, f: &Frame, v: V, r: u8) {
        if !matches!(f.alloc.loc[v as usize], Loc::Fp(_)) {
            self.fmov_from(T0, r);
            self.done(f, v, T0);
        }
    }

    fn compare(&mut self, f: &Frame, k: BinK, a: Op, b: Op) {
        if matches!(k, BinK::FEq | BinK::FNe | BinK::FLt | BinK::FLe) {
            let x = self.fget(f, a, 0);
            let y = self.fget(f, b, 1);
            self.put(0x1E602000 | (y as u32) << 16 | (x as u32) << 5); // fcmp
            return;
        }
        let x = self.get(f, a, T0);
        // The immediate form reads register 31 as sp, not zero.
        match b {
            Op::C(c) if (0..4096).contains(&c) && x != XZR => self.put(0xF100001F | (c as u32) << 10 | (x as u32) << 5),
            Op::C(c) if (-4095..0).contains(&c) && x != XZR => self.put(0xB100001F | (-c as u32) << 10 | (x as u32) << 5),
            _ => {
                let y = self.get(f, b, T1);
                self.rrr(0xEB00001F & !0x1F, XZR, x, y);
            }
        }
    }

    /// Sets the flags for `a & mask`.
    fn test(&mut self, f: &Frame, a: Op, mask: Op) {
        let x = self.get(f, a, T0);
        match mask {
            Op::C(c) if x != XZR && logical_imm(c as u64).is_some() => {
                self.put(0xF2000000 | logical_imm(c as u64).unwrap() << 10 | (x as u32) << 5 | XZR as u32);
            }
            _ => {
                let y = self.get(f, mask, T1);
                self.rrr(0xEA000000, XZR, x, y);
            }
        }
    }

    fn binary(&mut self, f: &Frame, k: BinK, d: V, a: Op, b: Op) {
        use BinK::*;
        let rd = Self::dest(f, d);
        if k.is_compare() {
            self.compare(f, k, a, b);
            let inverted = condition(k) ^ 1;
            self.put(0x9A9F07E0 | inverted << 12 | rd as u32); // cset
            return self.done(f, d, rd);
        }
        if matches!(k, FAdd | FSub | FMul | FDiv) {
            let x = self.fget(f, a, 0);
            let y = self.fget(f, b, 1);
            let base = match k {
                FAdd => 0x1E602800,
                FSub => 0x1E603800,
                FMul => 0x1E600800,
                _ => 0x1E601800,
            };
            let rd = Self::fdest(f, d);
            self.rrr(base, rd, x, y);
            return self.fdone(f, d, rd);
        }
        let x = self.get(f, a, T0);
        match (k, b) {
            (Add, Op::C(c)) if (0..4096).contains(&c) && x != XZR => {
                self.put(if self.flags { 0xB1000000 } else { 0x91000000 } | (c as u32) << 10 | (x as u32) << 5 | rd as u32)
            }
            (Sub, Op::C(c)) if (0..4096).contains(&c) && x != XZR => {
                self.put(if self.flags { 0xF1000000 } else { 0xD1000000 } | (c as u32) << 10 | (x as u32) << 5 | rd as u32)
            }
            (Add, Op::C(c)) if (-4095..0).contains(&c) && x != XZR => {
                self.put(if self.flags { 0xF1000000 } else { 0xD1000000 } | (-c as u32) << 10 | (x as u32) << 5 | rd as u32)
            }
            (And | Or | Xor, Op::C(c)) if x != XZR && logical_imm(c as u64).is_some() => {
                let base = match k {
                    And => 0x92000000,
                    Or => 0xB2000000,
                    _ => 0xD2000000,
                };
                self.put(base | logical_imm(c as u64).unwrap() << 10 | (x as u32) << 5 | rd as u32)
            }
            (Shl, Op::C(c)) => {
                let s = c as u32 & 63;
                self.put(0xD3400000 | ((64 - s) & 63) << 16 | (63 - s) << 10 | (x as u32) << 5 | rd as u32);
            }
            (Shr | Sar, Op::C(c)) => {
                let base = if k == Shr { 0xD340FC00 } else { 0x9340FC00 };
                self.put(base | (c as u32 & 63) << 16 | (x as u32) << 5 | rd as u32);
            }
            _ => {
                let y = self.get(f, b, T1);
                match k {
                    Add => self.rrr(if self.flags { 0xAB000000 } else { 0x8B000000 }, rd, x, y),
                    Sub => self.rrr(if self.flags { 0xEB000000 } else { 0xCB000000 }, rd, x, y),
                    And => self.rrr(0x8A000000, rd, x, y),
                    Or => self.rrr(0xAA000000, rd, x, y),
                    Xor => self.rrr(0xCA000000, rd, x, y),
                    Mul => self.rrr(0x9B007C00, rd, x, y),
                    MulH => self.rrr(0x9B407C00, rd, x, y),
                    UMulH => self.rrr(0x9BC07C00, rd, x, y),
                    SDiv => self.rrr(0x9AC00C00, rd, x, y),
                    UDiv => self.rrr(0x9AC00800, rd, x, y),
                    Shl => self.rrr(0x9AC02000, rd, x, y),
                    Shr => self.rrr(0x9AC02400, rd, x, y),
                    Sar => self.rrr(0x9AC02800, rd, x, y),
                    SRem | URem => {
                        let base = if k == SRem { 0x9AC00C00 } else { 0x9AC00800 };
                        self.rrr(base, T2, x, y);
                        // msub rd, T2, y, x
                        self.put(0x9B008000 | (y as u32) << 16 | (x as u32) << 10 | (T2 as u32) << 5 | rd as u32);
                    }
                    _ => unreachable!("handled above"),
                }
            }
        }
        self.done(f, d, rd);
    }

    fn unary(&mut self, f: &Frame, k: UnK, d: V, a: Op) {
        match k {
            UnK::Neg | UnK::Not => {
                let rd = Self::dest(f, d);
                let x = self.get(f, a, T0);
                self.rrr(if k == UnK::Neg { 0xCB000000 } else { 0xAA200000 }, rd, XZR, x);
                self.done(f, d, rd);
            }
            UnK::IToF => {
                let x = self.get(f, a, T0);
                let rd = Self::fdest(f, d);
                self.put(0x9E620000 | (x as u32) << 5 | rd as u32); // scvtf
                self.fdone(f, d, rd);
            }
            UnK::FToI => {
                let x = self.fget(f, a, 0);
                let rd = Self::dest(f, d);
                self.put(0x9E780000 | (x as u32) << 5 | rd as u32); // fcvtzs
                self.done(f, d, rd);
            }
            UnK::FNeg | UnK::FAbs | UnK::FSqrt | UnK::FFloor => {
                let x = self.fget(f, a, 0);
                let rd = Self::fdest(f, d);
                let base = match k {
                    UnK::FNeg => 0x1E614000,
                    UnK::FAbs => 0x1E60C000,
                    UnK::FSqrt => 0x1E61C000,
                    _ => 0x1E654000,
                };
                self.put(base | (x as u32) << 5 | rd as u32);
                self.fdone(f, d, rd);
            }
        }
    }

    /// Loads call arguments: x0..x7, the rest on the stack.
    fn arguments(&mut self, f: &Frame, args: &[Op]) {
        for (i, a) in args.iter().enumerate().skip(8) {
            let r = self.get(f, *a, T0);
            self.mem(false, 8, r, 31, (i as i64 - 8) * 8);
        }
        for (i, a) in args.iter().enumerate().take(8) {
            self.into(f, *a, i as u8);
        }
    }

    /// Saves or restores the registers a function must keep, in the 32-word area at `x3`.
    /// Offsets: 0 stack pointer, 8 where to resume, 16..112 x19..x30, 112..176 d8..d15.
    fn area_registers(&mut self, load: bool) {
        let (gp, fp) = if load { (0xA9400000u32, 0x6D400000u32) } else { (0xA9000000, 0x6D000000) };
        for (i, pair) in (19u32..31).step_by(2).enumerate() {
            self.put(gp | ((16 + 16 * i as u32) / 8) << 15 | (pair + 1) << 10 | 3 << 5 | pair);
        }
        for (i, pair) in (8u32..16).step_by(2).enumerate() {
            self.put(fp | ((112 + 16 * i as u32) / 8) << 15 | (pair + 1) << 10 | 3 << 5 | pair);
        }
    }

    /// `ldr`/`str` of one of the thread block's ideas of the stack, which Windows keeps at x18:
    /// the top, the low end, and the bottom of the reservation.
    fn teb(&mut self, load: bool, t: u8, field: usize) {
        self.mem(load, 8, t, 18, [0x08, 0x10, 0x1478][field]);
    }

    /// `Protect`: x0 argument, x1 function, x2 stack top (0 for this stack), x3 area.
    fn protect(&mut self) {
        if self.windows {
            // Windows checks the stack pointer against the thread block, in its own functions and in
            // exception handling: keep what it says, to put it back afterwards.
            self.put(0xD10083FF); // sub sp, sp, #32
            for field in 0..3 {
                self.teb(true, 9, field);
                self.mem(false, 8, 9, 31, field as i64 * 8);
            }
            self.mov(9, 2); // not 0 when about to switch stacks
        }
        self.put(0xB5000042); // cbnz x2, past the next
        self.put(0x910003E2); // mov x2, sp
        self.put(0x927CEC42); // and x2, x2, #-16
        self.put(0xD1004042); // sub x2, x2, #16
        self.put(0x910003F0); // mov x16, sp
        self.mem(false, 8, T0, 2, 0); // the old stack pointer waits on the new stack
        self.mem(false, 8, T0, 3, 0);
        let adr = self.text.len();
        self.put(0); // adr x17, resume
        self.mem(false, 8, T1, 3, 8);
        self.area_registers(false);
        self.put(0x9100005F); // mov sp, x2
        if self.windows {
            let skip = self.text.len();
            self.put(0); // cbz x9, past the new stack's description
            self.teb(false, 9, 0);
            self.symbol(Sym::Bss(MODULE_STACK_LOW), 10);
            self.mem(true, 8, 10, 10, 0);
            self.teb(false, 10, 1);
            self.teb(false, 10, 2);
            let words = ((self.text.len() - skip) / 4) as u32;
            self.patch(skip, 0xB4000000 | words << 5 | 9);
        }
        self.put(0xD63F0020); // blr x1
        self.mem(true, 8, T0, 31, 0);
        self.put(0x9100021F); // mov sp, x16
        self.put(0xD2800000); // mov x0, #0
        self.put(0x14000002); // b past resume
        let resume = self.text.len();
        self.put(0xD2800020); // resume: mov x0, #1
        let delta = (resume - adr) as u32;
        self.patch(adr, 0x10000000 | (delta & 3) << 29 | (delta >> 2) << 5 | T1 as u32);
        if self.windows {
            for field in 0..3 {
                self.mem(true, 8, 9, 31, field as i64 * 8);
                self.teb(false, 9, field);
            }
            self.put(0x910083FF); // add sp, sp, #32
        }
    }

    /// `Escape`: x3 holds the area.
    fn escape(&mut self) {
        self.mem(true, 8, T1, 3, 8);
        self.mem(true, 8, T0, 3, 0);
        self.area_registers(true);
        self.put(0x9100021F); // mov sp, x16
        self.put(0xD61F0220); // br x17
    }

    /// Arguments for a C function, where floats travel in d0..d7. No value is ever kept in x0..x7 or
    /// d0..d7, so nothing is overwritten before it is read.
    fn c_arguments(&mut self, f: &Frame, args: &[Op], floats: u32) {
        let plan = places(args.len(), floats, 8, 8, false);
        for (a, place) in args.iter().zip(&plan) {
            if let Place::Stack(s) = *place {
                let r = self.get(f, *a, T0);
                self.mem(false, 8, r, 31, s as i64 * 8);
            }
        }
        for (a, place) in args.iter().zip(&plan) {
            match *place {
                Place::Int(k) => self.into(f, *a, k as u8),
                Place::Float(k) => {
                    let r = self.get(f, *a, T0);
                    self.fmov_to(k as u8, r);
                }
                Place::Stack(_) => {}
            }
        }
    }

    /// `adrp reg, sym` plus a second instruction the layout step completes.
    fn symbol(&mut self, sym: Sym, reg: u8) {
        self.relocs.push(Reloc { at: self.text.len(), sym });
        self.put(0x90000000 | reg as u32);
        match sym {
            Sym::Import(_) => self.put(0xF9400000 | (reg as u32) << 5 | reg as u32), // ldr
            _ => self.put(0x91000000 | (reg as u32) << 5 | reg as u32),              // add
        }
    }

    fn inst(&mut self, f: &Frame, i: &Inst) {
        // A move between two values in one register writes no code, but what was compared is another number then.
        #[cfg(feature = "hypo")]
        if self.picked.is_some_and(|p| i.def().is_some_and(|d| [p.2, p.3].contains(&Op::V(d)))) {
            self.picked = None;
        }
        match i {
            #[cfg(feature = "hypo")]
            Inst::Lanes(d, l) => self.lanes(f, *d, l),
            #[cfg(feature = "hypo")]
            Inst::Race(d, r) => self.race(f, *d, r),
            #[cfg(feature = "hypo")]
            Inst::Lane(d, n) => self.lane(f, *d, *n),
            #[cfg(feature = "hypo")]
            Inst::Pick(k, d, x, y, a, b, more) => {
                // The flags may still be those of the `Pick` in front, because a move does not change them.
                let same = self.picked == Some((self.text.len(), *k, *x, *y));
                match k {
                    _ if same => {}
                    BinK::And => self.test(f, *x, *y),
                    _ => self.compare(f, *k, *x, *y),
                }
                let mut cond = if *k == BinK::And { NE } else { condition(*k) };
                // A 1 is a zero register plus 1.
                let (mut a, mut b, mut more) = (a, b, *more);
                if !more && *b == Op::C(1) {
                    (a, b, cond, more) = (&Op::C(0), a, cond ^ 1, true);
                } else if !more && *a == Op::C(1) {
                    (a, more) = (&Op::C(0), true);
                }
                let no = self.get(f, *b, T0);
                let yes = self.get(f, *a, T1);
                let rd = Self::dest(f, *d);
                if more {
                    // csinc: the second one is what gets the 1, so they change places.
                    self.put(0x9A800400 | (yes as u32) << 16 | (cond ^ 1) << 12 | (no as u32) << 5 | rd as u32);
                } else {
                    self.put(0x9A800000 | (no as u32) << 16 | cond << 12 | (yes as u32) << 5 | rd as u32); // csel
                }
                self.done(f, *d, rd);
                self.picked = (![x, y].contains(&&Op::V(*d))).then_some((self.text.len(), *k, *x, *y));
            }
            #[cfg(feature = "hypo")]
            Inst::Entry(d) => {
                let rd = Self::dest(f, *d);
                // add rd, sp, #0 or, above the saved pair, add rd, x29, #16
                self.put(if self.early { 0x910003E0 } else { 0x910043A0 } | rd as u32);
                self.done(f, *d, rd);
            }
            Inst::Mov(d, s) => {
                if let Loc::Fp(home) = f.alloc.loc[*d as usize] {
                    let x = self.fget(f, *s, home);
                    if x != home {
                        self.put(0x1E604000 | (x as u32) << 5 | home as u32); // fmov d, d
                    }
                    return;
                }
                let rd = Self::dest(f, *d);
                self.into(f, *s, rd);
                self.done(f, *d, rd);
            }
            Inst::Bin(k, d, a, b) => self.binary(f, *k, *d, *a, *b),
            Inst::Un(k, d, a) => self.unary(f, *k, *d, *a),
            Inst::Load(d, a, off, size) => {
                let base = self.get(f, *a, T1);
                let base = if base == XZR {
                    self.imm(T1, 0);
                    T1
                } else {
                    base
                };
                let rd = Self::dest(f, *d);
                self.mem(true, *size, rd, base, *off);
                self.done(f, *d, rd);
            }
            Inst::Store(a, off, v, size) => {
                let base = self.get(f, *a, T1);
                let base = if base == XZR {
                    self.imm(T1, 0);
                    T1
                } else {
                    base
                };
                let value = self.get(f, *v, T2);
                self.mem(false, *size, value, base, *off);
            }
            Inst::Call(d, func, args) => {
                self.arguments(f, args);
                self.calls.push((self.text.len(), *func));
                self.put(0x94000000);
                if let Some(d) = d {
                    self.done(f, *d, 0);
                }
            }
            Inst::CallPtr(d, p, args) => {
                self.into(f, *p, T1);
                self.arguments(f, args);
                self.put(0xD63F0000 | (T1 as u32) << 5); // blr
                if let Some(d) = d {
                    self.done(f, *d, 0);
                }
            }
            Inst::CallExt(d, x, args) => {
                let (floats, float_ret) = self.floats[*x];
                self.c_arguments(f, args, floats);
                self.symbol(Sym::Import(*x), T0);
                self.put(0xD63F0000 | (T0 as u32) << 5);
                if let Some(d) = d {
                    if float_ret {
                        self.fmov_from(0, 0);
                    }
                    self.done(f, *d, 0);
                }
            }
            Inst::Syscall(d, args) => {
                for (i, a) in args.iter().skip(1).enumerate() {
                    self.into(f, *a, i as u8);
                }
                self.into(f, args[0], 8);
                self.put(0xD4000001); // svc 0
                self.done(f, *d, 0);
            }
            Inst::FuncAddr(d, func) => {
                let rd = Self::dest(f, *d);
                self.addresses.push((self.text.len(), *func));
                self.put(0x10000000 | rd as u32); // adr
                self.done(f, *d, rd);
            }
            Inst::Data(d, off) => {
                let rd = Self::dest(f, *d);
                self.symbol(Sym::Data(*off), rd);
                self.done(f, *d, rd);
            }
            Inst::Bss(d, off) => {
                let rd = Self::dest(f, *d);
                self.symbol(Sym::Bss(*off), rd);
                self.done(f, *d, rd);
            }
            Inst::Protect(d, func, arg, top, area) => {
                self.into(f, *arg, 0);
                self.into(f, *func, 1);
                self.into(f, *top, 2);
                self.into(f, *area, 3);
                self.protect();
                self.done(f, *d, 0);
            }
            Inst::Escape(area) => {
                self.into(f, *area, 3);
                self.escape();
            }
            Inst::Clone(d, func, arg, stack, ctid) => {
                // The child finds its function and argument on its own stack.
                self.into(f, *stack, T0);
                self.put(0xD1004210); // sub x16, x16, #16
                let fp = self.get(f, *func, T1);
                self.mem(false, 8, fp, T0, 0);
                let a = self.get(f, *arg, T1);
                self.mem(false, 8, a, T0, 8);
                self.into(f, *ctid, 2);
                self.mov(4, 2);
                self.mov(1, T0);
                self.imm(0, 0x3D0F00); // threads that share everything
                self.imm(3, 0);
                self.imm(8, 220);
                self.put(0xD4000001);
                self.put(0xB5000000 | 7 << 5); // cbnz x0, past the child
                self.mem(true, 8, 9, 31, 0);
                self.mem(true, 8, 0, 31, 8);
                self.put(0xD63F0120); // blr x9
                self.imm(0, 0);
                self.imm(8, 93);
                self.put(0xD4000001);
                self.done(f, *d, 0);
            }
        }
    }

    /// x0 counts the trips done, x1 to x4 are the pointers and x7 the trips left: none of them is ever
    /// given to a value, so the arguments can be read in any order.
    #[cfg(feature = "hypo")]
    fn lanes(&mut self, f: &Frame, d: V, l: &Lanes) {
        use crate::hypo_simd::{Step, plan};
        let plan = plan(l, &VECTORS).expect("planned before");
        self.into(f, l.args[0], 7);
        for p in 0..l.pointers {
            self.into(f, l.args[1 + p], 1 + p as u8);
        }
        for &(v, arg) in &plan.same {
            let x = self.get(f, l.args[1 + l.pointers + arg], T0);
            self.put(0x4E080C00 | (x as u32) << 5 | v as u32); // dup v.2d, x
        }
        for (line, two) in plan.lines.iter().zip(l.args[l.args.len() - 2 * l.lines..].chunks(2)) {
            let x = self.get(f, two[1], T0);
            self.fmov_to(line.now, x);
            let x = self.get(f, two[0], T0);
            self.put(0x4E181C00 | (x as u32) << 5 | line.now as u32); // mov v.d[1], x
        }
        self.imm(0, 0);
        let mut out = Vec::new();
        let compare = 0xF10000FF | plan.trips << 10; // cmp x7, #trips
        self.put(compare);
        out.push((self.text.len(), 0x54000000 | LT));
        self.put(0);
        let top = self.text.len();
        for step in &plan.steps {
            let two = |base: u32, d: u8, a: u8| base | (a as u32) << 5 | d as u32;
            match *step {
                Step::Load { d, pointer, offset } => self.put(two(0x3DC00000 | offset / 16 << 10, d, 1 + pointer as u8)),
                Step::Store { s, pointer, offset } => self.put(two(0x3D800000 | offset / 16 << 10, s, 1 + pointer as u8)),
                Step::Check { a } => {
                    self.put(two(0x4EE0A800, a, a)); // cmlt v.2d, v.2d, #0
                    self.rrr(0x6EA0A400, a, a, a); // umaxp v.4s
                    self.fmov_from(T0, a);
                    out.push((self.text.len(), 0xB5000000 | T0 as u32)); // cbnz
                    self.put(0);
                }
                _ => self.step(step),
            }
        }
        let add = |r: u32, by: u32| 0x91000000 | by << 10 | r << 5 | r;
        for p in 0..l.pointers as u32 {
            self.put(add(1 + p, plan.trips * 8));
        }
        self.put(add(0, plan.trips));
        self.put(0xD10000E7 | plan.trips << 10); // sub x7, x7, #trips
        self.put(compare);
        let back = (top as i64 - self.text.len() as i64) / 4;
        self.put(0x54000000 | (back as u32 & 0x7FFFF) << 5 | 10); // b.ge
        for (at, word) in out {
            self.patch(at, word | ((self.text.len() - at) as u32 / 4) << 5);
        }
        for step in &plan.finish {
            self.step(step);
        }
        self.results = plan.totals.iter().map(|t| t.1[0]).collect();
        self.done(f, d, 0);
    }

    /// One calculation on two numbers.
    #[cfg(feature = "hypo")]
    fn step(&mut self, step: &crate::hypo_simd::Step) {
        use crate::hypo_simd::Step;
        let two = |base: u32, d: u8, a: u8| base | (a as u32) << 5 | d as u32;
        match *step {
            Step::Bin { k, d, a, b } => {
                let base = match k {
                    BinK::Add => 0x4EE08400,
                    BinK::Sub => 0x6EE08400,
                    BinK::And => 0x4E201C00,
                    BinK::Or => 0x4EA01C00,
                    BinK::Xor => 0x6E201C00,
                    BinK::FAdd => 0x4E60D400,
                    BinK::FSub => 0x4EE0D400,
                    BinK::FMul => 0x6E60DC00,
                    BinK::FDiv => 0x6E60FC00,
                    _ => unreachable!("not a lane operation"),
                };
                self.rrr(base, d, a, b);
            }
            Step::Shift { k: BinK::Shl, d, a, by } => self.put(two(0x4F005400 | (64 + by as u32) << 16, d, a)),
            Step::Shift { d, a, by, .. } => self.put(two(0x6F000400 | (128 - by as u32) << 16, d, a)), // ushr
            Step::Sqrt { d, a } => self.put(two(0x6EE1F800, d, a)),
            Step::Mov { d, a } if d == a => {}
            Step::Mov { d, a } => self.rrr(0x4EA01C00, d, a, a),
            // There is only "greater than", so these compare the other way round.
            Step::Cmp { k: BinK::Lt, d, a, b } => self.rrr(0x4EE03400, d, b, a),
            Step::Cmp { k: BinK::FLt, d, a, b } => self.rrr(0x6EE0E400, d, b, a),
            Step::Cmp { k: BinK::FLe, d, a, b } => self.rrr(0x6E60E400, d, b, a),
            Step::Cmp { k: BinK::FEq, d, a, b } => self.rrr(0x4E60E400, d, a, b),
            Step::Cmp { k, d, a, b } => {
                assert_eq!(k, BinK::Eq);
                self.rrr(0x6EE08C00, d, a, b);
            }
            Step::Pick { d, a, m } => self.rrr(0x6EA01C00, d, a, m), // bit
            Step::Best { most, d, a, m } => {
                let (x, y) = if most { (d, a) } else { (a, d) };
                self.step(&Step::Cmp { k: BinK::FLt, d: m, a: x, b: y });
                self.step(&Step::Pick { d, a, m });
            }
            Step::Fill { d, place } => self.put(0x3DC003E0 | (place as u32) << 10 | d as u32), // ldr q, [sp]
            Step::Load { .. } | Step::Store { .. } | Step::Check { .. } => unreachable!("not a calculation"),
        }
    }

    /// x0 counts the finished trips and x1 the rounds, and the results stay in v0 to v7: none of them is ever
    /// given to a value, so the `Lane` instructions behind this one find them.
    #[cfg(feature = "hypo")]
    fn race(&mut self, f: &Frame, d: V, r: &crate::hypo_pairs::Race) {
        use crate::hypo_pairs::Place;
        let (same, starts) = r.args.split_at(r.same.len());
        let each = r.starts.len() / r.live.len();
        let t = r.scratch[0];
        let memory = 16 * r.places as u32;
        let move_sp = |asm: &mut Self, base: u32| {
            if memory > 0 {
                asm.put(base | memory << 10 | 31 << 5 | 31);
            }
        };
        move_sp(self, 0xD1000000); // sub
        let twos = same.iter().map(|a| [*a, *a]).chain((0..r.starts.len()).map(|n| {
            let (pair, s) = (n / each, n % each);
            [starts[2 * pair * each + s], starts[(2 * pair + 1) * each + s]]
        }));
        for (to, two) in r.same.iter().chain(&r.starts).zip(twos) {
            let v = match to {
                Place::Reg(v) => *v,
                Place::Memory(_) => t,
            };
            for (n, arg) in two.into_iter().enumerate() {
                let x = match arg {
                    // The stack pointer has moved.
                    Op::V(a) if let Loc::Spill(s) = f.alloc.loc[a as usize] => {
                        self.mem(true, 8, T0, 31, Self::spill_offset(f, s) + memory as i64);
                        T0
                    }
                    _ => self.get(f, arg, T0),
                };
                if two[0] == two[1] {
                    self.put(0x4E080C00 | (x as u32) << 5 | v as u32); // dup v.2d, x
                    break;
                } else if n == 0 {
                    self.fmov_to(v, x);
                } else {
                    self.put(0x4E181C00 | (x as u32) << 5 | v as u32); // mov v.d[1], x
                }
            }
            if let Place::Memory(at) = to {
                self.put(0x3D8003E0 | (*at as u32) << 10 | t as u32); // str q, [sp]
            }
        }
        for v in &r.live {
            self.rrr(0x6EE08C00, *v, *v, *v); // all bits
        }
        for v in &r.bad {
            self.rrr(0x6E201C00, *v, *v, *v);
        }
        self.imm(1, 0);
        // How many rounds more may be spent on guesses once this trip is done: some, and twice what it took.
        self.imm(5, 1024);
        let top = self.text.len();
        for step in &r.steps {
            self.step(step);
        }
        self.put(0x91000421); // add x1, x1, #1
        let limit = r.limited.then(|| {
            self.put(0);
            self.text.len() - 4
        });
        let running = |asm: &mut Self, pair: usize, to: u8| match r.bad.get(pair) {
            Some(bad) => {
                asm.rrr(0x4E601C00, to, r.live[pair], *bad); // bic
                to
            }
            None => r.live[pair],
        };
        let own = running(self, 0, t);
        self.fmov_from(2, own);
        self.put(0x937FFC42); // asr x2, x2, #63
        self.put(0xCB0200A5); // sub x5, x5, x2
        self.put(0xCB0204A5); // sub x5, x5, x2, lsl #1
        self.put(0xD10004A5); // sub x5, x5, #1
        let mut any = own;
        for pair in 1..r.live.len() {
            let more = running(self, pair, r.scratch[1]);
            self.rrr(0x4EA01C00, t, any, more);
            any = t;
        }
        self.rrr(0x6EA0A400, t, any, any); // umaxp v.4s
        self.fmov_from(2, t);
        let out = self.text.len();
        self.put(0);
        self.put(0xF10000BF); // cmp x5, #0
        let back = (top as i64 - self.text.len() as i64) / 4;
        self.put(0x54000000 | (back as u32 & 0x7FFFF) << 5 | 12); // b.gt
        self.patch(out, 0xB4000002 | ((self.text.len() - out) as u32 / 4) << 5); // cbz x2
        if let Some(at) = limit {
            let bit = crate::hypo_pairs::MOST_ROUNDS as u32;
            self.patch(at, 0x37000001 | bit << 19 | ((self.text.len() - at) as u32 / 4) << 5); // tbnz x1
        }
        self.imm(0, 0);
        let mut done = Vec::new();
        for (pair, live) in r.live.iter().enumerate() {
            let mut v = *live;
            if let Some(bad) = r.bad.get(pair) {
                self.rrr(0x4EA01C00, t, v, *bad);
                v = t;
            }
            for high in [false, true] {
                if high {
                    self.put(0x4E183C02 | (v as u32) << 5); // mov x2, v.d[1]
                } else {
                    self.fmov_from(2, v);
                }
                done.push(self.text.len());
                self.put(0);
                self.put(0x91000400); // add x0, x0, #1
            }
        }
        for at in done {
            self.patch(at, 0xB7F80002 | ((self.text.len() - at) as u32 / 4) << 5); // tbnz x2, #63
        }
        move_sp(self, 0x91000000); // add
        self.done(f, d, 0);
        self.results = r.results.clone();
    }

    #[cfg(feature = "hypo")]
    fn lane(&mut self, f: &Frame, d: V, n: usize) {
        if n == 0 {
            return self.done(f, d, 1);
        }
        let v = self.results[(n - 1) / 2] as u32;
        self.put(if n % 2 == 1 { 0x9E660000 } else { 0x4E183C00 } | v << 5 | T0 as u32);
        self.done(f, d, T0);
    }

    /// Reads or writes `base[index]` with one instruction, if the next three do just that. Returns whether it did.
    #[cfg(feature = "hypo")]
    fn element(&mut self, f: &Frame, insts: &[Inst]) -> bool {
        let Some((base, index)) = crate::native::element(insts, &f.alloc.uses) else { return false };
        let (n, m) = (self.get(f, base, T1), self.get(f, index, T2));
        match &insts[2] {
            Inst::Load(d, ..) => {
                let rd = Self::dest(f, *d);
                self.rrr(0xF8607800, rd, n, m); // ldr d, [base, index, lsl #3]
                self.done(f, *d, rd);
            }
            Inst::Store(_, _, v, _) => {
                let value = self.get(f, *v, T0);
                self.rrr(0xF8207800, value, n, m);
            }
            _ => unreachable!("not an element"),
        }
        true
    }

    /// `base + (index << shift)` with one instruction, if the next two are that. Returns whether they were.
    #[cfg(feature = "hypo")]
    fn scaled(&mut self, f: &Frame, insts: &[Inst]) -> bool {
        let Some((d, base, index, by)) = crate::native::scaled(insts, &f.alloc.uses) else { return false };
        let (n, m) = (self.get(f, base, T0), self.get(f, index, T1));
        let rd = Self::dest(f, d);
        self.rrr(0x8B000000 | (by as u32) << 10, rd, n, m); // add d, base, index, lsl #by
        self.done(f, d, rd);
        true
    }

    fn epilogue(&mut self, f: &Frame) {
        if f.alloc.saved.is_empty() && f.alloc.fp_saved.is_empty() {
            self.put(0x910003BF); // mov sp, x29
        } else {
            let pairs = f.alloc.saved.len().div_ceil(2) + f.alloc.fp_saved.len().div_ceil(2);
            let bytes = pairs as u32 * 16;
            // sub sp, x29, #bytes
            self.put(0xD10003BF | bytes << 10);
            for pair in f.alloc.fp_saved.chunks(2).rev() {
                match pair {
                    [a, b] => self.put(0x6CC10000 | (*b as u32) << 10 | 31 << 5 | *a as u32),
                    [a] => self.put(0xFC4107E0 | *a as u32),
                    _ => unreachable!(),
                }
            }
            for pair in f.alloc.saved.chunks(2).rev() {
                match pair {
                    [a, b] => self.put(0xA8C10000 | (*b as u32) << 10 | 31 << 5 | *a as u32),
                    [a] => self.put(0xF84107E0 | *a as u32),
                    _ => unreachable!(),
                }
            }
        }
        self.put(0xA8C17BFD); // ldp x29, x30, [sp], #16
        self.put(0xD65F03C0); // ret
    }

    /// Leaves for `overflow` when the stack pointer has just crossed the floor. The distance test
    /// keeps other threads, whose stacks are nowhere near, out of it.
    fn guard(&mut self, overflow: usize) {
        self.symbol(Sym::Bss(STACK_FLOOR), T0);
        self.mem(true, 8, T0, T0, 0);
        self.put(0x910003F1); // mov x17, sp
        self.rrr(0xCB000000, T0, T0, T1);
        self.put(0xD354FE10); // lsr x16, x16, #20
        self.put(0xB5000000 | 2 << 5 | T0 as u32); // cbnz x16, past the branch
        self.jumps.push((self.text.len(), overflow));
        self.put(0);
    }

    /// Saves the frame pointer and the registers the function keeps, and makes room below them.
    fn prologue(&mut self, frame: &Frame) {
        self.put(0xA9BF7BFD); // stp x29, x30, [sp, #-16]!
        self.put(0x910003FD); // mov x29, sp
        for pair in frame.alloc.saved.chunks(2) {
            match pair {
                [a, b] => self.put(0xA9BF0000 | (*b as u32) << 10 | 31 << 5 | *a as u32),
                [a] => self.put(0xF81F0FE0 | *a as u32),
                _ => unreachable!(),
            }
        }
        for pair in frame.alloc.fp_saved.chunks(2) {
            match pair {
                [a, b] => self.put(0x6DBF0000 | (*b as u32) << 10 | 31 << 5 | *a as u32),
                [a] => self.put(0xFC1F0FE0 | *a as u32),
                _ => unreachable!(),
            }
        }
        // Windows gives stack memory one page at a time, in order: touch each on the way down.
        if self.windows && frame.size >= 4096 {
            for page in 1..=frame.size >> 12 {
                self.put(0xD14003F0 | page << 10); // sub x16, sp, #page, lsl 12
                self.put(0xF940021F); // ldr xzr, [x16]
            }
        }
        if frame.size >= 4096 {
            self.put(0xD14003FF | (frame.size >> 12) << 10); // sub sp, sp, #n, lsl 12
        }
        if frame.size & 0xFFF != 0 {
            self.put(0xD10003FF | (frame.size & 0xFFF) << 10);
        }
        if self.windows && frame.size >= 4096 {
            self.put(0xF94003FF); // ldr xzr, [sp]
        }
    }

    fn function(&mut self, func: &mut Func, guard: Option<usize>) {
        let delay = delay_frame(func);
        let alloc = allocate(func, &REGS);
        let most_args = func
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .map(|i| match i {
                Inst::Call(_, _, a) | Inst::CallPtr(_, _, a) | Inst::CallExt(_, _, a) => a.len(),
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        let out = (most_args.saturating_sub(8) as u32 * 8).next_multiple_of(16);
        let size = (out + alloc.spills * 8).next_multiple_of(16);
        let frame = Frame { alloc, size, out };
        // The frame-free blocks must get by on caller-saved registers, with no spills and no stack parameters.
        let delay = delay.filter(|d| {
            let ok = |v: V| match frame.alloc.loc[v as usize] {
                Loc::Reg(r) => REGS.caller.contains(&r),
                Loc::Fp(r) => REGS.fp_caller.contains(&r),
                Loc::Spill(_) => false,
            };
            let mut seen: Vec<V> = (0..func.params).collect();
            for b in (0..func.blocks.len()).filter(|&b| d.early[b]) {
                let block = &mut func.blocks[b];
                for i in &mut block.insts {
                    seen.extend(i.def());
                    i.each_use(&mut |op| seen.extend(if let Op::V(v) = *op { Some(v) } else { None }));
                }
                block.term.each_use(&mut |op| seen.extend(if let Op::V(v) = *op { Some(v) } else { None }));
            }
            let on_stack = places(func.params as usize, self.own.0, 8, 8, false).iter().any(|p| matches!(p, Place::Stack(_)));
            !on_stack && seen.into_iter().all(ok)
        });

        // A path that returns without a frame needs no stack, so with Hyper-O the check waits for the frame too.
        let late = delay.is_some() && crate::opt::deep();
        if let Some(overflow) = guard.filter(|_| !late) {
            self.guard(overflow);
        }
        if delay.is_none() {
            self.prologue(&frame);
        }
        // Argument registers are never allocated, so they can be taken in any order.
        for (p, place) in places(func.params as usize, self.own.0, 8, 8, false).into_iter().enumerate() {
            match place {
                Place::Int(k) => self.done(&frame, p as V, k as u8),
                Place::Float(k) => {
                    self.fmov_from(T0, k as u8);
                    self.done(&frame, p as V, T0);
                }
                Place::Stack(k) => {
                    self.mem(true, 8, T0, 29, 16 + k as i64 * 8);
                    self.done(&frame, p as V, T0);
                }
            }
        }

        let order = frame.alloc.order.clone();
        let mut starts = vec![0usize; func.blocks.len()];
        let mut pending: Vec<(usize, usize, Jump)> = Vec::new();
        for (oi, &b) in order.iter().enumerate() {
            starts[b] = self.text.len();
            if delay.as_ref().is_some_and(|d| d.entry[b]) {
                if let Some(overflow) = guard.filter(|_| late) {
                    self.guard(overflow);
                }
                self.prologue(&frame);
            }
            #[cfg(feature = "hypo")]
            {
                self.early = delay.as_ref().is_some_and(|d| d.early[b]);
                self.picked = None;
            }
            let next = order.get(oi + 1).copied();
            let block = &func.blocks[b];
            // A comparison whose only use is the branch sets the flags directly.
            // An addition or subtraction and the test that it did not overflow become one instruction
            // that sets the overflow flag, and a branch on it.
            let checked = overflow_check(block, &frame.alloc.uses);
            let fused = match (&block.term, block.insts.last()) {
                _ if checked.is_some() => None,
                (Term::Br(Op::V(c), ..), Some(Inst::Bin(k, d, a, v)))
                    if c == d && k.is_compare() && frame.alloc.uses[*d as usize] == 1 =>
                {
                    Some((*k, *a, *v))
                }
                _ => None,
            };
            // The multiplication test compares the high half with the sign of the low half, which
            // one instruction can do without making that sign first.
            let sign_of = match (fused, block.insts.len()) {
                (Some((BinK::Eq, _, Op::V(s))), len) if len >= 2 && frame.alloc.uses[s as usize] == 1 => match &block.insts[len - 2] {
                    Inst::Bin(BinK::Sar, d, Op::V(r), Op::C(63)) if *d == s => Some(*r),
                    _ => None,
                },
                _ => None,
            };
            // `x * 2` and `x * 3` are one or two additions that set the overflow flag.
            #[cfg(feature = "hypo")]
            let (product, bits) = if crate::opt::deep() {
                let small = |p: &(usize, V, Op, Op)| matches!(p.3, Op::C(2 | 3)) && matches!(p.2, Op::V(_));
                (crate::native::product_check(block, &frame.alloc.uses).filter(small), fused.and_then(|_| crate::native::bits_test(block, &frame.alloc.uses)))
            } else {
                (None, None)
            };
            #[cfg(not(feature = "hypo"))]
            let (product, bits) = (None::<(usize, V, Op, Op)>, None::<(Op, Op)>);
            let ends = product.map(|p| p.0).or(checked).unwrap_or(fused.is_some() as usize + (sign_of.is_some() || bits.is_some()) as usize);
            let n = block.insts.len() - ends;
            let mut at = 0;
            while at < n {
                #[cfg(feature = "hypo")]
                if crate::opt::deep() && self.element(&frame, &block.insts[at..n]) {
                    at += 3;
                    continue;
                }
                #[cfg(feature = "hypo")]
                if crate::opt::deep() && self.scaled(&frame, &block.insts[at..n]) {
                    at += 2;
                    continue;
                }
                self.inst(&frame, &block.insts[at]);
                at += 1;
            }
            if checked.is_some() {
                self.flags = true;
                self.inst(&frame, &block.insts[n]);
                self.flags = false;
            }
            let mut jump = |asm: &mut Asm, to: usize, j: Jump| {
                pending.push((asm.text.len(), to, j));
                asm.put(0);
            };
            if let (Some((_, p, x, y)), Term::Br(_, _, no)) = (product, &block.term) {
                let x = self.get(&frame, x, T1);
                let rd = Self::dest(&frame, p);
                if y == Op::C(2) {
                    self.rrr(0xAB000000, rd, x, x); // adds
                } else {
                    self.rrr(0xAB000000, T0, x, x);
                    jump(self, *no, Jump::Cond(6)); // vs
                    self.rrr(0xAB000000, rd, T0, x);
                }
                self.done(&frame, p, rd);
            }
            match &block.term {
                Term::Jmp(t) => {
                    if Some(*t) != next {
                        jump(self, *t, Jump::B);
                    }
                }
                Term::Br(c, yes, no) => {
                    let (when_true, when_false) = match fused {
                        _ if product.is_some() => (Jump::Cond(7), Jump::Cond(6)),
                        Some((k, ..)) if let Some((a, mask)) = bits => {
                            self.test(&frame, a, mask);
                            (Jump::Cond(condition(k)), Jump::Cond(condition(k) ^ 1))
                        }
                        Some((k, a, v)) => {
                            match sign_of {
                                Some(r) => {
                                    let (x, y) = (self.get(&frame, a, T0), self.get(&frame, Op::V(r), T1));
                                    // cmp x, y, asr #63
                                    self.put(0xEB80FC1F | (y as u32) << 16 | (x as u32) << 5);
                                }
                                None => self.compare(&frame, k, a, v),
                            }
                            (Jump::Cond(condition(k)), Jump::Cond(condition(k) ^ 1))
                        }
                        None if checked.is_some() => (Jump::Cond(7), Jump::Cond(6)), // vc, vs
                        None => {
                            let r = self.get(&frame, *c, T0);
                            (Jump::Cbnz(r), Jump::Cbnz(r))
                        }
                    };
                    if Some(*yes) == next {
                        match when_false {
                            Jump::Cbnz(r) => {
                                // cbz has no variant here: skip over an unconditional branch.
                                self.put(0xB5000000 | 2 << 5 | r as u32);
                                jump(self, *no, Jump::B);
                            }
                            other => jump(self, *no, other),
                        }
                    } else {
                        jump(self, *yes, when_true);
                        if Some(*no) != next {
                            jump(self, *no, Jump::B);
                        }
                    }
                }
                Term::Switch(v, cases, other) => {
                    let r = self.get(&frame, *v, T2);
                    self.mov(T2, r);
                    self.switch(cases, *other, &mut pending);
                }
                Term::Ret(v) => {
                    self.into(&frame, *v, 0);
                    if self.own.1 {
                        self.fmov_to(0, 0);
                    }
                    if delay.as_ref().is_some_and(|d| d.early[b]) {
                        self.put(0xD65F03C0); // ret: no frame was built
                    } else {
                        self.epilogue(&frame);
                    }
                }
                Term::Trap => self.put(0xD4200000), // brk
            }
        }
        for (at, target, kind) in pending {
            let delta = (starts[target] as i64 - at as i64) / 4;
            let word = match kind {
                Jump::B => 0x14000000 | (delta as u32 & 0x03FF_FFFF),
                Jump::Cond(c) => 0x54000000 | (delta as u32 & 0x7FFFF) << 5 | c,
                Jump::Cbnz(r) => 0xB5000000 | (delta as u32 & 0x7FFFF) << 5 | r as u32,
            };
            self.patch(at, word);
        }
    }

    /// Binary search over sorted case values, with the scrutinee in T2.
    fn switch(&mut self, cases: &[(i64, usize)], other: usize, pending: &mut Vec<(usize, usize, Jump)>) {
        if cases.len() <= 4 {
            for &(value, to) in cases {
                self.imm(T0, value);
                self.rrr(0xEB000000, XZR, T2, T0);
                // b.ne over an unconditional branch, whose reach is far.
                self.put(0x54000000 | 2 << 5 | NE);
                pending.push((self.text.len(), to, Jump::B));
                self.put(0);
            }
            pending.push((self.text.len(), other, Jump::B));
            self.put(0);
            return;
        }
        let mid = cases.len() / 2;
        self.imm(T0, cases[mid].0);
        self.rrr(0xEB000000, XZR, T2, T0);
        self.put(0x54000000 | 2 << 5 | LT ^ 1); // b.ge over the next branch
        let low_branch = self.text.len();
        self.put(0);
        self.switch(&cases[mid..], other, pending);
        let low = self.text.len();
        let delta = (low - low_branch) / 4;
        self.patch(low_branch, 0x14000000 | delta as u32);
        self.switch(&cases[..mid], other, pending);
    }
}

pub fn generate(module: &Module, target: Target) -> Code {
    let mut asm = Asm { text: Vec::new(), relocs: Vec::new(), calls: Vec::new(), jumps: Vec::new(), addresses: Vec::new(), floats: floats(module), own: Default::default(), flags: false, windows: target.windows(), #[cfg(feature = "hypo")] picked: None, #[cfg(feature = "hypo")] early: false, #[cfg(feature = "hypo")] results: Vec::new() };
    // Entry: record the arguments, then run main, which never returns. A library has none.
    if module.exports.is_empty() {
        if target == Target::LinuxArm {
            asm.mem(true, 8, 0, 31, 0); // argc
            asm.put(0x910023E1); // add x1, sp, #8
        }
        // Windows has no such arguments; the runtime asks for the command line.
        if target.windows() {
            asm.imm(0, 0);
            asm.imm(1, 0);
        }
        asm.symbol(Sym::Bss(8), T0);
        asm.mem(false, 8, 0, T0, 0);
        asm.mem(false, 8, 1, T0, 8);
        asm.put(0x910003F1); // mov x17, sp
        asm.imm(1, stack_budget(target));
        asm.rrr(0xCB000000, T1, T1, 1);
        asm.mem(false, 8, T1, T0, (STACK_FLOOR - 8) as i64);
        asm.calls.push((asm.text.len(), module.main));
        asm.put(0x94000000);
        asm.put(0xD4200000);
    }

    let mut starts = Vec::with_capacity(module.funcs.len());
    for f in &module.funcs {
        starts.push(asm.text.len());
        let guard = module.overflow.filter(|_| module.guard[starts.len() - 1]);
        let mut f = f.clone();
        #[cfg(feature = "hypo")]
        if crate::opt::hypo().0 & crate::hypo::Parts::SIMD != 0 {
            crate::hypo_pairs::run(&mut f, &VECTORS, false);
            crate::hypo_simd::run(&mut f, &VECTORS, crate::hypo_simd::Worth { total: 0, whole: 0 });
        }
        #[cfg(feature = "hypo")]
        if crate::opt::deep() {
            let fast = crate::hypo_pick::run(&mut f, true);
            crate::hypo_shape::turn_loops(&mut f);
            crate::hypo_shape::go_on(&mut f, &fast);
        }
        let id = starts.len() - 1;
        asm.own = module.exports.iter().position(|e| e.1 == id).and_then(|i| module.floats.get(i)).copied().unwrap_or_default();
        asm.function(&mut f, guard);
    }
    for (at, func) in std::mem::take(&mut asm.jumps) {
        let delta = (starts[func] as i64 - at as i64) / 4;
        asm.patch(at, 0x14000000 | (delta as u32 & 0x03FF_FFFF));
    }
    for (at, func) in std::mem::take(&mut asm.calls) {
        let delta = (starts[func] as i64 - at as i64) / 4;
        asm.patch(at, 0x94000000 | (delta as u32 & 0x03FF_FFFF));
    }
    for (at, func) in std::mem::take(&mut asm.addresses) {
        let delta = starts[func] as i64 - at as i64;
        assert!((-(1 << 20)..(1 << 20)).contains(&delta), "program too large for a function address");
        let d = u32::from_le_bytes(asm.text[at..at + 4].try_into().unwrap()) & 0x1F;
        let word = 0x10000000 | (delta as u32 & 3) << 29 | ((delta >> 2) as u32 & 0x7FFFF) << 5 | d;
        asm.patch(at, word);
    }
    Code { text: asm.text, relocs: asm.relocs, starts }
}

/// Fills in the `adrp` pairs once addresses are known.
pub fn relocate(code: &mut Code, layout: &Layout) {
    for r in &code.relocs {
        let target = layout.address(r.sym);
        let here = layout.text + r.at as u64;
        let pages = ((target >> 12) as i64 - (here >> 12) as i64) as u32;
        let word = |at: usize, text: &[u8]| u32::from_le_bytes(text[at..at + 4].try_into().unwrap());
        let adrp = word(r.at, &code.text) | (pages & 3) << 29 | ((pages >> 2) & 0x7FFFF) << 5;
        code.text[r.at..r.at + 4].copy_from_slice(&adrp.to_le_bytes());
        let low = (target & 0xFFF) as u32;
        let scaled = if matches!(r.sym, Sym::Import(_)) { low / 8 } else { low };
        let second = word(r.at + 4, &code.text) | scaled << 10;
        code.text[r.at + 4..r.at + 8].copy_from_slice(&second.to_le_bytes());
    }
}

/// The 13-bit field of a logical instruction for `v`, if `v` is a run of ones, turned round, in
/// an element of 2, 4, 8, 16, 32 or 64 bits that repeats to fill the register.
pub fn logical_imm(v: u64) -> Option<u32> {
    if v == 0 || v == !0 {
        return None;
    }
    let mut size = 64u32;
    while size > 2 {
        let half = size / 2;
        let mask = (1u64 << half) - 1;
        if v & mask == (v >> half) & mask {
            size = half;
        } else {
            break;
        }
    }
    let element = if size == 64 { v } else { v & ((1u64 << size) - 1) };
    let ones = element.count_ones();
    let run = if ones == 64 { !0 } else { (1u64 << ones) - 1 };
    for rotate in 0..size {
        let turned = if size == 64 {
            run.rotate_right(rotate)
        } else {
            ((run >> rotate) | (run << (size - rotate))) & ((1u64 << size) - 1)
        };
        if turned == element {
            let imms = ((-(size as i64) << 1) as u32 & 0x3f) | (ones - 1);
            return Some((u32::from(size == 64) << 12) | rotate << 6 | imms);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    /// `fib(n)`: the first thing it does is test `n`, and a small `n` is returned as it is.
    fn fib_module() -> Module {
        let rec = vec![
            Inst::Bin(BinK::Sub, 2, Op::V(0), Op::C(1)),
            Inst::Call(Some(3), 0, vec![Op::V(2)]),
            Inst::Bin(BinK::Sub, 4, Op::V(0), Op::C(2)),
            Inst::Call(Some(5), 0, vec![Op::V(4)]),
            Inst::Bin(BinK::Add, 6, Op::V(3), Op::V(5)),
        ];
        let fib = Func {
            name: "fib".into(),
            params: 1,
            nvregs: 7,
            blocks: vec![
                Block { insts: vec![Inst::Bin(BinK::Lt, 1, Op::V(0), Op::C(2))], term: Term::Br(Op::V(1), 1, 2) },
                Block { insts: vec![], term: Term::Ret(Op::V(0)) },
                Block { insts: rec, term: Term::Ret(Op::V(6)) },
            ],
        };
        Module { funcs: vec![fib], main: 0, guard: vec![false], ..Default::default() }
    }

    #[test]
    fn an_early_return_runs_without_a_frame() {
        let code = generate(&fib_module(), Target::MacArm);
        let words: Vec<u32> = code.text[code.starts[0]..].chunks(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
        // The frame (stp x29, x30, [sp, #-16]!) comes after the test and the early return, not before.
        let frame = words.iter().position(|&w| w == 0xA9BF7BFD).expect("a frame is built somewhere");
        let ret = words.iter().position(|&w| w == 0xD65F03C0).expect("a return");
        assert!(ret < frame, "the early ret ({ret}) must come before the frame ({frame}): {words:08x?}");
    }

    #[cfg(feature = "hypo")]
    #[test]
    fn picks_share_a_comparison_only_while_it_holds() {
        let pick = |d: V| Inst::Pick(BinK::And, d, Op::V(0), Op::C(16), Op::C(5), Op::C(7), false);
        let tests = |between: Vec<Inst>| {
            let sum = vec![Inst::Bin(BinK::Add, 4, Op::V(2), Op::V(3)), Inst::Bin(BinK::Add, 4, Op::V(4), Op::V(1))];
            let insts = [vec![pick(2)], between, vec![pick(3)], sum].concat();
            let f = Func { name: "f".into(), params: 2, nvregs: 5, blocks: vec![Block { insts, term: Term::Ret(Op::V(4)) }] };
            let code = generate(&Module { funcs: vec![f], main: 0, guard: vec![false], ..Default::default() }, Target::MacArm);
            // tst x, #16
            code.text[code.starts[0]..].chunks(4).filter(|w| u32::from_le_bytes((*w).try_into().unwrap()) & 0xFFFF_FC1F == 0xF27C_001F).count()
        };
        assert_eq!(tests(vec![]), 1);
        assert_eq!(tests(vec![Inst::Bin(BinK::Lt, 1, Op::V(1), Op::C(9))]), 2);
        assert_eq!(tests(vec![Inst::Mov(0, Op::V(1))]), 2);
    }

    use super::*;

    /// The decoder from the architecture manual, to check the encoder against.
    fn decode(field: u32) -> u64 {
        let (n, immr, imms) = (field >> 12 & 1, field >> 6 & 63, field & 63);
        let len = 31 - (n << 6 | (!imms & 63)).leading_zeros();
        let size = 1u32 << len;
        let ones = (imms & (size - 1)) + 1;
        let run = (1u64 << ones) - 1;
        let r = immr & (size - 1);
        let turned = if r == 0 { run } else { ((run >> r) | (run << (size - r))) & (u64::MAX >> (64 - size)) };
        let mut out = 0u64;
        for i in (0..64).step_by(size as usize) {
            out |= turned << i;
        }
        out
    }

    #[test]
    fn known_encodings() {
        assert_eq!(logical_imm(-16i64 as u64), Some(0x1F3B));
        assert_eq!(logical_imm(1), Some(0x1000));
        assert_eq!(logical_imm(0xFF), Some(0x1007));
        for v in [0, !0, 5, 0x1234, 0x0F0F_0F0F_0F0F_0F0E] {
            assert_eq!(logical_imm(v), None, "{v:#x}");
        }
    }

    #[test]
    fn every_run_of_ones_in_every_element_size_round_trips() {
        for size in [2u32, 4, 8, 16, 32, 64] {
            for ones in 1..size {
                for rotate in 0..size {
                    let run = (1u64 << ones) - 1;
                    let turned = if size == 64 { run.rotate_right(rotate) } else { ((run >> rotate) | (run << (size - rotate))) & ((1u64 << size) - 1) };
                    let mut v = 0u64;
                    for i in (0..64).step_by(size as usize) {
                        v |= turned << i;
                    }
                    let field = logical_imm(v).unwrap_or_else(|| panic!("{v:#x} should encode"));
                    assert_eq!(decode(field), v, "{v:#x}");
                }
            }
        }
    }
}
