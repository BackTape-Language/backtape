//! x86-64 code generation, for the System V and Windows calling conventions.

use crate::compile::Target;
use crate::ir::*;
use crate::native::*;

const RAX: u8 = 0;
const RCX: u8 = 1;
const RDX: u8 = 2;
const RBX: u8 = 3;
const RSP: u8 = 4;
const RBP: u8 = 5;
const RSI: u8 = 6;
const RDI: u8 = 7;
const R8: u8 = 8;
const R9: u8 = 9;
const R10: u8 = 10;
const R11: u8 = 11;

// Condition codes.
const B: u8 = 2;
const NO: u8 = 1;
const AE: u8 = 3;
const E: u8 = 4;
const NE: u8 = 5;
const BE: u8 = 6;
const A: u8 = 7;
const P: u8 = 0xA;
const NP: u8 = 0xB;
const L: u8 = 0xC;
const LE: u8 = 0xE;

struct Abi {
    args: &'static [u8],
    regs: Regs,
    shadow: u32,
}

const SYSV: Abi = Abi {
    args: &[RDI, RSI, RDX, RCX, R8, R9],
    // xmm0 and xmm1 are scratch. System V keeps no xmm register across calls.
    regs: Regs {
        caller: &[RSI, RDI, R8, R9, R10, R11],
        callee: &[RBX, 12, 13, 14, 15],
        fp_caller: &[2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        fp_callee: &[],
        lanes_change_ints: true,
    },
    shadow: 0,
};

const WIN: Abi = Abi {
    args: &[RCX, RDX, R8, R9],
    // Windows keeps xmm6 and up across calls; they are simply left alone.
    regs: Regs {
        caller: &[R8, R9, R10, R11],
        callee: &[RBX, RSI, RDI, 12, 13, 14, 15],
        fp_caller: &[2, 3, 4, 5],
        fp_callee: &[],
        lanes_change_ints: true,
    },
    shadow: 32,
};

/// The vector registers that a call may change.
#[cfg(feature = "hypo")]
fn vectors(abi: &Abi) -> &'static [u8] {
    if abi.shadow == 0 { &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15] } else { &[0, 1, 2, 3, 4, 5] }
}

/// Thread block fields describing the stack: where it starts, where it ends, and where it was
/// allocated from.
const TEB_STACK: [u32; 3] = [0x08, 0x10, 0x1478];

struct Asm {
    text: Vec<u8>,
    relocs: Vec<Reloc>,
    calls: Vec<(usize, usize)>,
    addresses: Vec<(usize, usize)>,
    /// For each import: which arguments are floats, and whether the result is.
    floats: Vec<(u32, bool)>,
    /// The same for the function being written, when C calls it with floats.
    own: (u32, bool),
    abi: &'static Abi,
    /// The block being written runs before the frame is built.
    /// What the last `Pick` compared, where its code ended, and the condition.
    #[cfg(feature = "hypo")]
    picked: Option<(usize, BinK, Op, Op, u8)>,
    #[cfg(feature = "hypo")]
    early: bool,
    /// Whether loops on lanes also get a form for AVX2, and the calls that ask the processor for it.
    #[cfg(feature = "hypo")]
    wide: bool,
    #[cfg(feature = "hypo")]
    asks: Vec<usize>,
}

struct Frame {
    alloc: Alloc,
}

/// A source operand, as an instruction can take it.
#[derive(Clone, Copy)]
enum Src {
    Reg(u8),
    Imm(i32),
    /// `[rbp + disp]`
    Mem(i32),
}

/// The last operand of an instruction: a register, or memory.
#[cfg(feature = "hypo")]
#[derive(Clone, Copy)]
enum Rm {
    Reg(u8),
    Mem(u8, i32),
}

/// Without it, normal vector instructions are slow after wide ones.
#[cfg(feature = "hypo")]
const VZEROUPPER: [u8; 3] = [0xC5, 0xF8, 0x77];

#[cfg(feature = "hypo")]
fn lane_op(k: BinK) -> u8 {
    match k {
        BinK::Add => 0xD4,
        BinK::Sub => 0xFB,
        BinK::And => 0xDB,
        BinK::Or => 0xEB,
        BinK::Xor => 0xEF,
        BinK::FAdd => 0x58,
        BinK::FSub => 0x5C,
        BinK::FMul => 0x59,
        BinK::FDiv => 0x5E,
        _ => unreachable!("not a lane operation"),
    }
}

/// Which comparison of decimals, as `cmppd` counts them.
#[cfg(feature = "hypo")]
fn which(k: BinK) -> u8 {
    match k {
        BinK::FEq => 0,
        BinK::FLt => 1,
        BinK::FLe => 2,
        _ => unreachable!("not a lane comparison"),
    }
}

/// Puts copies between registers that happen at the same time, each (to, from), into an order in which no register is
/// overwritten before it is read. When they go round in a circle, one value waits in `rax`.
fn one_by_one(mut moves: Vec<(u8, u8)>) -> Vec<(u8, u8)> {
    moves.retain(|(to, from)| to != from);
    let mut out = Vec::new();
    while !moves.is_empty() {
        if let Some(i) = (0..moves.len()).find(|&i| moves.iter().all(|m| m.1 != moves[i].0)) {
            out.push(moves.remove(i));
        } else {
            let waits = moves[0].0;
            out.push((RAX, waits));
            for m in moves.iter_mut().filter(|m| m.1 == waits) {
                m.1 = RAX;
            }
        }
    }
    out
}

impl Asm {
    fn byte(&mut self, b: u8) {
        self.text.push(b);
    }

    fn bytes(&mut self, b: &[u8]) {
        self.text.extend_from_slice(b);
    }

    fn word(&mut self, v: i32) {
        self.text.extend_from_slice(&v.to_le_bytes());
    }

    fn rex(&mut self, w: bool, reg: u8, rm: u8, force: bool) {
        let rex = 0x40 | (w as u8) << 3 | (reg >> 3) << 2 | rm >> 3;
        if rex != 0x40 || force {
            self.byte(rex);
        }
    }

    /// Register-to-register form: `reg` goes in the ModRM reg field.
    fn rr(&mut self, w: bool, opcode: &[u8], reg: u8, rm: u8) {
        self.rex(w, reg, rm, false);
        self.bytes(opcode);
        self.byte(0xC0 | (reg & 7) << 3 | rm & 7);
    }

    fn modrm_mem(&mut self, reg: u8, base: u8, disp: i32) {
        let short = i8::try_from(disp).is_ok();
        let mode = if disp == 0 && base & 7 != RBP {
            0x00
        } else if short {
            0x40
        } else {
            0x80
        };
        self.byte(mode | (reg & 7) << 3 | base & 7);
        if base & 7 == RSP {
            self.byte(0x24);
        }
        match mode {
            0x40 => self.byte(disp as u8),
            0x80 => self.word(disp),
            _ => {}
        }
    }

    /// Register-to-memory form.
    fn rm(&mut self, w: bool, opcode: &[u8], reg: u8, base: u8, disp: i32) {
        self.rex(w, reg, base, false);
        self.bytes(opcode);
        self.modrm_mem(reg, base, disp);
    }

    fn mov(&mut self, d: u8, s: u8) {
        if d != s {
            self.rr(true, &[0x89], s, d);
        }
    }

    /// Does not touch the flags when `v` is not zero.
    fn imm(&mut self, d: u8, v: i64) {
        if v == 0 {
            self.rr(false, &[0x31], d, d);
        } else if let Ok(v) = u32::try_from(v) {
            self.rex(false, 0, d, false);
            self.byte(0xB8 | d & 7);
            self.word(v as i32);
        } else if let Ok(v) = i32::try_from(v) {
            self.rr(true, &[0xC7], 0, d);
            self.word(v);
        } else {
            self.rex(true, 0, d, false);
            self.byte(0xB8 | d & 7);
            self.bytes(&v.to_le_bytes());
        }
    }

    fn push(&mut self, r: u8) {
        self.rex(false, 0, r, false);
        self.byte(0x50 | r & 7);
    }

    fn pop(&mut self, r: u8) {
        self.rex(false, 0, r, false);
        self.byte(0x58 | r & 7);
    }

    fn spill(f: &Frame, slot: u32) -> i32 {
        -8 * (f.alloc.saved.len() as i32 + 1 + slot as i32)
    }

    fn src(&mut self, f: &Frame, op: Op, scratch: u8) -> Src {
        match op {
            Op::C(c) => match i32::try_from(c) {
                Ok(c) => Src::Imm(c),
                Err(_) => {
                    self.imm(scratch, c);
                    Src::Reg(scratch)
                }
            },
            Op::V(v) => match f.alloc.loc[v as usize] {
                Loc::Reg(r) => Src::Reg(r),
                Loc::Fp(r) => {
                    self.movq_from(scratch, r);
                    Src::Reg(scratch)
                }
                Loc::Spill(s) => Src::Mem(Self::spill(f, s)),
            },
        }
    }

    /// The register holding `op`, loading it into `scratch` if it is not in one.
    fn get(&mut self, f: &Frame, op: Op, scratch: u8) -> u8 {
        match self.src(f, op, scratch) {
            Src::Reg(r) => r,
            Src::Imm(c) => {
                self.imm(scratch, c as i64);
                scratch
            }
            Src::Mem(d) => {
                self.rm(true, &[0x8B], scratch, RBP, d);
                scratch
            }
        }
    }

    fn into(&mut self, f: &Frame, op: Op, d: u8) {
        let r = self.get(f, op, d);
        self.mov(d, r);
    }

    fn dest(f: &Frame, v: V) -> u8 {
        match f.alloc.loc[v as usize] {
            Loc::Reg(r) => r,
            Loc::Fp(_) | Loc::Spill(_) => RAX,
        }
    }

    fn done(&mut self, f: &Frame, v: V, r: u8) {
        match f.alloc.loc[v as usize] {
            Loc::Reg(home) => self.mov(home, r),
            Loc::Fp(home) => self.movq_to(home, r),
            Loc::Spill(s) => self.rm(true, &[0x89], r, RBP, Self::spill(f, s)),
        }
    }

    /// `movq xmm, r64`
    fn movq_to(&mut self, x: u8, r: u8) {
        self.byte(0x66);
        self.rr(true, &[0x0F, 0x6E], x, r);
    }

    /// `movq r64, xmm`
    fn movq_from(&mut self, r: u8, x: u8) {
        self.byte(0x66);
        self.rr(true, &[0x0F, 0x7E], x, r);
    }

    fn movaps(&mut self, d: u8, s: u8) {
        if d != s {
            self.rr(false, &[0x0F, 0x28], d, s);
        }
    }

    /// The xmm register holding `op`, loading it into `scratch` if it is in none.
    fn fget(&mut self, f: &Frame, op: Op, scratch: u8) -> u8 {
        if let Op::V(v) = op
            && let Loc::Fp(r) = f.alloc.loc[v as usize]
        {
            return r;
        }
        let r = self.get(f, op, RAX);
        self.movq_to(scratch, r);
        scratch
    }

    /// Stores an xmm result, unless it was computed in place.
    fn fdone(&mut self, f: &Frame, v: V, x: u8) {
        if f.alloc.loc[v as usize] != Loc::Fp(x) {
            self.movq_from(RAX, x);
            self.done(f, v, RAX);
        }
    }

    /// `d = d <op> src` for the classic arithmetic group.
    /// `opcode` is the "reg, r/m" form and `ext` the digit used with an immediate.
    fn arith(&mut self, opcode: u8, ext: u8, d: u8, src: Src) {
        match src {
            Src::Reg(r) => self.rr(true, &[opcode], d, r),
            Src::Mem(m) => self.rm(true, &[opcode], d, RBP, m),
            Src::Imm(c) => {
                if let Ok(c) = i8::try_from(c) {
                    self.rr(true, &[0x83], ext, d);
                    self.byte(c as u8);
                } else {
                    self.rr(true, &[0x81], ext, d);
                    self.word(c);
                }
            }
        }
    }

    fn push_op(&mut self, f: &Frame, op: Op) {
        match self.src(f, op, RAX) {
            Src::Reg(r) => self.push(r),
            Src::Imm(c) => {
                if let Ok(c) = i8::try_from(c) {
                    self.bytes(&[0x6A, c as u8]);
                } else {
                    self.byte(0x68);
                    self.word(c);
                }
            }
            Src::Mem(m) => self.rm(false, &[0xFF], 6, RBP, m),
        }
    }

    /// Compares and returns the condition that means "true". Not for float equality.
    fn compare(&mut self, f: &Frame, k: BinK, a: Op, b: Op) -> u8 {
        use BinK::*;
        match k {
            FLt | FLe => {
                let x = self.fget(f, a, 0);
                let y = self.fget(f, b, 1);
                // Swapped, so that an unordered result reads as false.
                self.byte(0x66);
                self.rr(false, &[0x0F, 0x2E], y, x);
                if k == FLt { A } else { AE }
            }
            _ => {
                let x = self.get(f, a, RAX);
                let y = self.src(f, b, RCX);
                self.arith(0x3B, 7, x, y);
                match k {
                    Eq => E,
                    Ne => NE,
                    Lt => L,
                    Le => LE,
                    ULt => B,
                    ULe => BE,
                    _ => unreachable!("not a comparison"),
                }
            }
        }
    }

    /// `base + (index << shift)` with one instruction, if the next two are that. Returns whether they were.
    #[cfg(feature = "hypo")]
    fn scaled(&mut self, f: &Frame, insts: &[Inst]) -> bool {
        let Some((d, base, index, by)) = crate::native::scaled(insts, &f.alloc.uses) else { return false };
        let (n, m) = (self.get(f, base, RAX), self.get(f, index, RCX));
        let r = Self::dest(f, d);
        // lea r, [base + index << by + 0]: with a distance, because some bases mean something else without one.
        self.byte(0x48 | (r >> 3) << 2 | (m >> 3) << 1 | n >> 3);
        self.bytes(&[0x8D, 0x44 | (r & 7) << 3, by << 6 | (m & 7) << 3 | n & 7, 0]);
        self.done(f, d, r);
        true
    }

    /// The load or store of one element of a list: `mov` with `[base + 8 * index]`.
    #[cfg(feature = "hypo")]
    fn element(&mut self, f: &Frame, insts: &[Inst]) -> bool {
        let Some((base, index)) = crate::native::element(insts, &f.alloc.uses) else { return false };
        let (n, m) = (self.get(f, base, RAX), self.get(f, index, RCX));
        let (opcode, r) = match &insts[2] {
            Inst::Load(d, ..) => (0x8B, Self::dest(f, *d)),
            Inst::Store(_, _, v, _) => (0x89, self.get(f, *v, RDX)),
            _ => unreachable!("not an element"),
        };
        self.byte(0x48 | (r >> 3) << 2 | (m >> 3) << 1 | n >> 3);
        self.byte(opcode);
        // Without a distance, rbp and r13 as the base would mean something else.
        let far = n & 7 == RBP;
        self.byte((far as u8) << 6 | (r & 7) << 3 | 4);
        self.byte(3 << 6 | (m & 7) << 3 | n & 7);
        if far {
            self.byte(0);
        }
        if let Inst::Load(d, ..) = &insts[2] {
            self.done(f, *d, r);
        }
        true
    }

    /// Sets the flags for `a & mask`.
    fn test(&mut self, f: &Frame, a: Op, mask: Op) {
        let x = self.get(f, a, RAX);
        match mask {
            Op::C(c) if i32::try_from(c).is_ok() => {
                self.rr(true, &[0xF7], 0, x);
                self.word(c as i32);
            }
            _ => {
                let y = self.get(f, mask, RCX);
                self.rr(true, &[0x85], y, x);
            }
        }
    }

    fn setcc(&mut self, cc: u8, r: u8) {
        self.bytes(&[0x0F, 0x90 | cc, 0xC0 | r]);
    }

    fn binary(&mut self, f: &Frame, k: BinK, d: V, a: Op, b: Op) {
        use BinK::*;
        if k.is_compare() {
            if matches!(k, FEq | FNe) {
                let x = self.fget(f, a, 0);
                let y = self.fget(f, b, 1);
                self.byte(0x66);
                self.rr(false, &[0x0F, 0x2E], x, y); // ucomisd
                if k == FEq {
                    self.setcc(E, RAX);
                    self.setcc(NP, RCX);
                    self.bytes(&[0x20, 0xC8]); // and al, cl
                } else {
                    self.setcc(NE, RAX);
                    self.setcc(P, RCX);
                    self.bytes(&[0x08, 0xC8]); // or al, cl
                }
            } else {
                let cc = self.compare(f, k, a, b);
                self.setcc(cc, RAX);
            }
            self.bytes(&[0x0F, 0xB6, 0xC0]); // movzx eax, al
            return self.done(f, d, RAX);
        }
        match k {
            FAdd | FSub | FMul | FDiv => {
                let x = self.fget(f, a, 0);
                let y = self.fget(f, b, 1);
                let op = match k {
                    FAdd => 0x58,
                    FSub => 0x5C,
                    FMul => 0x59,
                    _ => 0x5E,
                };
                // Work in place unless that would overwrite the second operand first.
                let rd = match f.alloc.loc[d as usize] {
                    Loc::Fp(r) if r != y || r == x => r,
                    _ => 0,
                };
                self.movaps(rd, x);
                self.byte(0xF2);
                self.rr(false, &[0x0F, op], rd, y);
                self.fdone(f, d, rd);
            }
            Add | Sub | And | Or | Xor | Mul => {
                let home = f.alloc.loc[d as usize];
                // Work in place unless that would overwrite the second operand first.
                let clashes = matches!(b, Op::V(v) if f.alloc.loc[v as usize] == home);
                let rd = match home {
                    Loc::Reg(r) if !clashes => r,
                    _ => RAX,
                };
                self.into(f, a, rd);
                let y = self.src(f, b, RCX);
                match (k, y) {
                    (Mul, Src::Reg(r)) => self.rr(true, &[0x0F, 0xAF], rd, r),
                    (Mul, Src::Mem(m)) => self.rm(true, &[0x0F, 0xAF], rd, RBP, m),
                    (Mul, Src::Imm(c)) => {
                        self.rr(true, &[0x69], rd, rd);
                        self.word(c);
                    }
                    (Add, y) => self.arith(0x03, 0, rd, y),
                    (Or, y) => self.arith(0x0B, 1, rd, y),
                    (And, y) => self.arith(0x23, 4, rd, y),
                    (Sub, y) => self.arith(0x2B, 5, rd, y),
                    (_, y) => self.arith(0x33, 6, rd, y),
                }
                self.done(f, d, rd);
            }
            Shl | Shr | Sar => {
                let ext = match k {
                    Shl => 4,
                    Shr => 5,
                    _ => 7,
                };
                if let Op::C(c) = b {
                    let rd = Self::dest(f, d);
                    self.into(f, a, rd);
                    self.rr(true, &[0xC1], ext, rd);
                    self.byte(c as u8 & 63);
                    self.done(f, d, rd);
                } else {
                    self.into(f, b, RCX);
                    self.into(f, a, RAX);
                    self.rr(true, &[0xD3], ext, RAX);
                    self.done(f, d, RAX);
                }
            }
            SDiv | SRem | UDiv | URem => {
                let y = self.get(f, b, RCX);
                self.into(f, a, RAX);
                if matches!(k, SDiv | SRem) {
                    self.bytes(&[0x48, 0x99]); // cqo
                    self.rr(true, &[0xF7], 7, y);
                } else {
                    self.imm(RDX, 0);
                    self.rr(true, &[0xF7], 6, y);
                }
                self.done(f, d, if matches!(k, SDiv | UDiv) { RAX } else { RDX });
            }
            MulH | UMulH => {
                let y = self.get(f, b, RCX);
                self.into(f, a, RAX);
                self.rr(true, &[0xF7], if k == MulH { 5 } else { 4 }, y);
                self.done(f, d, RDX);
            }
            _ => unreachable!("comparisons are handled above"),
        }
    }

    fn unary(&mut self, f: &Frame, k: UnK, d: V, a: Op) {
        match k {
            UnK::Neg | UnK::Not => {
                let rd = Self::dest(f, d);
                self.into(f, a, rd);
                self.rr(true, &[0xF7], if k == UnK::Neg { 3 } else { 2 }, rd);
                self.done(f, d, rd);
            }
            // Flip or clear the sign bit.
            UnK::FNeg | UnK::FAbs => {
                let rd = Self::dest(f, d);
                self.into(f, a, rd);
                self.rr(true, &[0x0F, 0xBA], if k == UnK::FNeg { 7 } else { 6 }, rd);
                self.byte(63);
                self.done(f, d, rd);
            }
            UnK::IToF => {
                let x = self.get(f, a, RAX);
                let rd = match f.alloc.loc[d as usize] {
                    Loc::Fp(r) => r,
                    _ => 0,
                };
                self.byte(0xF2);
                self.rr(true, &[0x0F, 0x2A], rd, x);
                self.fdone(f, d, rd);
            }
            UnK::FSqrt | UnK::FFloor => {
                let x = self.fget(f, a, 0);
                let rd = match f.alloc.loc[d as usize] {
                    Loc::Fp(r) => r,
                    _ => 0,
                };
                if k == UnK::FSqrt {
                    self.byte(0xF2);
                    self.rr(false, &[0x0F, 0x51], rd, x);
                } else {
                    self.byte(0x66);
                    self.rr(false, &[0x0F, 0x3A, 0x0B], rd, x); // roundsd, down
                    self.byte(0x09);
                }
                self.fdone(f, d, rd);
            }
            UnK::FToI => {
                let x = self.fget(f, a, 0);
                self.movaps(0, x);
                // NaN gives 0 and large values saturate, as on arm64.
                self.bytes(&[0xF2, 0x48, 0x0F, 0x2C, 0xC0]); // cvttsd2si rax, xmm0
                self.imm(RCX, 0x43E0_0000_0000_0000); // 2^63 as a double
                self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                self.bytes(&[0x66, 0x0F, 0x2E, 0xC1]); // ucomisd xmm0, xmm1
                self.bytes(&[0x7A, 14]); // jp nan
                self.bytes(&[0x72, 14]); // jb done
                self.bytes(&[0x48, 0xB8]);
                self.bytes(&i64::MAX.to_le_bytes());
                self.bytes(&[0xEB, 2]); // jmp done
                self.bytes(&[0x31, 0xC0]); // nan: xor eax, eax
                self.done(f, d, RAX);
            }
        }
    }

    /// Copies registers, each pair being (to, from), as if all at the same time. May change `rax`.
    fn moves(&mut self, moves: Vec<(u8, u8)>) {
        for (to, from) in one_by_one(moves) {
            self.mov(to, from);
        }
    }

    /// Calls with the platform convention. `target` is a function pointer, if the call is indirect.
    fn call(&mut self, f: &Frame, args: &[Op], target: Option<Op>) {
        let abi = self.abi;
        let n = abi.args.len();
        for (i, a) in args.iter().enumerate().skip(n) {
            let r = self.get(f, *a, RAX);
            self.rm(true, &[0x89], r, RSP, (abi.shadow + (i - n) as u32 * 8) as i32);
        }
        // shortcut: calls through a pointer still go over the stack, change that if they turn out to be slow.
        if target.is_none() && crate::opt::deep() {
            let home = |a: &Op| match a {
                Op::V(v) => match f.alloc.loc[*v as usize] {
                    Loc::Reg(r) => Some(r),
                    _ => None,
                },
                Op::C(_) => None,
            };
            self.moves(args.iter().zip(abi.args).filter_map(|(a, &to)| Some((to, home(a)?))).collect());
            // The rest does not read any of these registers.
            for (a, &to) in args.iter().zip(abi.args).filter(|(a, _)| home(a).is_none()) {
                self.into(f, *a, to);
            }
            return;
        }
        // Push then pop, so that no argument is overwritten before it is read.
        if let Some(p) = target {
            self.push_op(f, p);
        }
        let in_registers = args.len().min(n);
        for a in &args[..in_registers] {
            self.push_op(f, *a);
        }
        for i in (0..in_registers).rev() {
            self.pop(abi.args[i]);
        }
        if target.is_some() {
            self.pop(RAX);
        }
    }

    /// Arguments for a C function. Gives the number of floating-point registers used.
    fn c_arguments(&mut self, f: &Frame, args: &[Op], floats: u32) -> i64 {
        let abi = self.abi;
        let windows = abi.shadow != 0;
        let plan = places(args.len(), floats, abi.args.len(), if windows { 4 } else { 8 }, windows);
        for (a, place) in args.iter().zip(&plan) {
            if let Place::Stack(s) = *place {
                let r = self.get(f, *a, RAX);
                self.rm(true, &[0x89], r, RSP, (abi.shadow + s as u32 * 8) as i32);
            }
        }
        // Push then pop, so that no argument is overwritten before it is read.
        let in_registers: Vec<(Op, Place)> =
            args.iter().copied().zip(plan).filter(|(_, p)| !matches!(p, Place::Stack(_))).collect();
        for &(a, _) in &in_registers {
            self.push_op(f, a);
        }
        let mut vectors = 0;
        for &(_, place) in in_registers.iter().rev() {
            match place {
                Place::Int(k) => self.pop(abi.args[k]),
                Place::Float(k) => {
                    self.pop(RAX);
                    self.movq_to(k as u8, RAX);
                    vectors += 1;
                }
                Place::Stack(_) => {}
            }
        }
        vectors
    }

    fn rel32(&mut self, sym: Sym) {
        self.relocs.push(Reloc { at: self.text.len(), sym });
        self.word(0);
    }

    fn lea_sym(&mut self, sym: Sym, r: u8) {
        self.rex(true, r, 0, false);
        self.bytes(&[0x8D, 0x05 | (r & 7) << 3]);
        self.rel32(sym);
    }

    /// rax counts the trips done and rcx those left. All arguments are pushed first, because some may be
    /// in the registers that are used here.
    #[cfg(feature = "hypo")]
    fn lanes(&mut self, f: &Frame, d: V, l: &Lanes) {
        use crate::hypo_simd::{Step, plan};
        const POINTERS: [u8; 4] = [RDX, R8, R9, R10];
        let plan = plan(l, vectors(self.abi)).expect("planned before");
        for a in &l.args {
            self.push_op(f, *a);
        }
        for line in plan.lines.iter().rev() {
            for x in [line.now, plan.spare] {
                self.pop(RDX);
                self.movq_to(x, RDX);
            }
            self.packed(0x6C, line.now, plan.spare); // punpcklqdq
        }
        for arg in (0..l.args.len() - 1 - l.pointers - 2 * l.lines).rev() {
            self.pop(RDX);
            for &(x, _) in plan.same.iter().filter(|s| s.1 == arg) {
                self.movq_to(x, RDX);
                self.packed(0x6C, x, x); // punpcklqdq
            }
        }
        for p in (0..l.pointers).rev() {
            self.pop(POINTERS[p]);
        }
        self.pop(RCX);
        // Four at a time first, if the processor can. The narrow loop goes on from there: it does what is
        // left, and finds the trip that would stop the program.
        if self.wide {
            let narrow = self.unless_wide();
            self.imm(RAX, 0);
            let upper = |asm: &mut Self, x: u8, from: u8| {
                asm.vex([3, 1, 1], 0x18, x, x, Rm::Reg(from)); // vinsertf128
                asm.byte(1);
            };
            for line in &plan.lines {
                self.vex([1, 1, 0], lane_op(BinK::Add), plan.spare, line.now, Rm::Reg(line.by));
                upper(self, line.now, plan.spare);
            }
            for &(x, _) in &plan.same {
                upper(self, x, x);
            }
            for line in &plan.lines {
                self.wide_step(&Step::Bin { k: BinK::Add, d: line.by, a: line.by, b: line.by });
            }
            self.batches(&plan, &POINTERS[..l.pointers], true);
            // Back to two numbers in each: the first two of a line, and the parts of a total joined.
            for line in &plan.lines {
                self.wide_step(&Step::Shift { k: BinK::Shr, d: line.by, a: line.by, by: 1 });
            }
            let uppers: Vec<(Join, u8)> = plan.totals.iter().flat_map(|(j, parts)| parts.iter().map(|x| (*j, *x))).collect();
            // The upper halves wait on the stack, because the narrow steps may only follow `vzeroupper`.
            if !uppers.is_empty() {
                self.arith(0x2B, 5, RSP, Src::Imm(16 * uppers.len() as i32));
            }
            for (n, (_, x)) in uppers.iter().enumerate() {
                self.vex([3, 1, 1], 0x19, *x, 0, Rm::Mem(RSP, 16 * n as i32)); // vextractf128
                self.byte(1);
            }
            self.bytes(&VZEROUPPER);
            for (n, (j, x)) in uppers.iter().enumerate() {
                self.rm(false, &[0x0F, 0x10], plan.spare, RSP, 16 * n as i32); // movups
                for step in plan.join(*j, *x, plan.spare, true) {
                    self.step(&step, plan.scratch);
                }
            }
            if !uppers.is_empty() {
                self.arith(0x03, 0, RSP, Src::Imm(16 * uppers.len() as i32));
            }
            self.byte(0xE9);
            let both = self.text.len();
            self.word(0);
            self.land(narrow);
            self.imm(RAX, 0);
            self.land(both);
        } else {
            self.imm(RAX, 0);
        }
        self.batches(&plan, &POINTERS[..l.pointers], false);
        for step in &plan.finish {
            self.step(step, plan.scratch);
        }
        // For the `Lane` instructions behind this one.
        for (_, parts) in plan.totals.iter().rev() {
            self.arith(0x2B, 5, RSP, Src::Imm(16));
            self.rm(false, &[0x0F, 0x11], parts[0], RSP, 0); // movups
        }
        self.done(f, d, RAX);
    }

    /// Whole batches of trips while there are enough left: adds them to rax and takes them from rcx.
    #[cfg(feature = "hypo")]
    fn batches(&mut self, plan: &crate::hypo_simd::Plan, pointers: &[u8], wide: bool) {
        use crate::hypo_simd::Step;
        let times = if wide { 2 } else { 1 };
        let trips = plan.trips as i32 * times;
        let mut out = Vec::new();
        self.arith(0x3B, 7, RCX, Src::Imm(trips));
        self.bytes(&[0x0F, 0x80 | L]);
        out.push(self.text.len());
        self.word(0);
        let top = self.text.len();
        for step in &plan.steps {
            match *step {
                Step::Load { d, pointer, offset } if wide => self.vex([1, 1, 1], 0x10, d, 0, Rm::Mem(pointers[pointer], offset as i32 * 2)),
                Step::Load { d, pointer, offset } => {
                    self.byte(0x66);
                    self.rm(false, &[0x0F, 0x10], d, pointers[pointer], offset as i32); // movupd
                }
                Step::Store { s, pointer, offset } if wide => self.vex([1, 1, 1], 0x11, s, 0, Rm::Mem(pointers[pointer], offset as i32 * 2)),
                Step::Store { s, pointer, offset } => {
                    self.byte(0x66);
                    self.rm(false, &[0x0F, 0x11], s, pointers[pointer], offset as i32);
                }
                Step::Check { a } => {
                    self.signs(R11, a, wide);
                    self.rr(false, &[0x85], R11, R11);
                    self.bytes(&[0x0F, 0x80 | NE]);
                    out.push(self.text.len());
                    self.word(0);
                }
                _ if wide => self.wide_step(step),
                _ => self.step(step, plan.scratch),
            }
        }
        for &p in pointers {
            self.arith(0x03, 0, p, Src::Imm(trips * 8));
        }
        self.arith(0x03, 0, RAX, Src::Imm(trips));
        self.arith(0x2B, 5, RCX, Src::Imm(trips));
        self.arith(0x3B, 7, RCX, Src::Imm(trips));
        self.bytes(&[0x0F, 0x80 | L ^ 1]);
        self.word((top as i64 - self.text.len() as i64 - 4) as i32);
        for at in out {
            self.land(at);
        }
    }

    /// Jumps, to where the result is made to `land`, if the processor has no AVX2. Changes rax only.
    #[cfg(feature = "hypo")]
    fn unless_wide(&mut self) -> usize {
        self.lea_sym(Sym::Bss(HAS_AVX2), RAX);
        self.rm(true, &[0x8B], RAX, RAX, 0);
        self.rr(false, &[0x85], RAX, RAX);
        self.bytes(&[0x75, 5]); // jne, past the call
        self.byte(0xE8);
        self.asks.push(self.text.len());
        self.word(0);
        self.arith(0x3B, 7, RAX, Src::Imm(2));
        self.bytes(&[0x0F, 0x80 | NE]);
        self.word(0);
        self.text.len() - 4
    }

    /// The function behind those calls: writes down whether the processor has AVX2 and the system keeps the
    /// wide registers, and leaves it in rax. All other registers stay as they are.
    #[cfg(feature = "hypo")]
    fn answer(&mut self) {
        if self.asks.is_empty() {
            return;
        }
        let start = self.text.len();
        for r in [RBX, RCX, RDX] {
            self.push(r);
        }
        let mut no = Vec::new();
        // The bits `mask` of register `r` all have to be set.
        let all = |asm: &mut Self, r: u8, mask: i32, no: &mut Vec<usize>| {
            asm.rr(false, &[0x81], 4, r);
            asm.word(mask);
            asm.rr(false, &[0x81], 7, r);
            asm.word(mask);
            asm.bytes(&[0x0F, 0x80 | NE]);
            no.push(asm.text.len());
            asm.word(0);
        };
        const CPUID: [u8; 2] = [0x0F, 0xA2];
        self.imm(RAX, 0);
        self.bytes(&CPUID);
        self.rr(false, &[0x83], 7, RAX);
        self.byte(7);
        self.bytes(&[0x0F, 0x82]); // jb: it does not know question 7
        no.push(self.text.len());
        self.word(0);
        self.imm(RAX, 1);
        self.imm(RCX, 0);
        self.bytes(&CPUID);
        all(self, RCX, 1 << 27 | 1 << 28, &mut no); // xgetbv may be used, AVX
        self.imm(RCX, 0);
        self.bytes(&[0x0F, 0x01, 0xD0]); // xgetbv
        all(self, RAX, 6, &mut no);
        self.imm(RAX, 7);
        self.imm(RCX, 0);
        self.bytes(&CPUID);
        all(self, RBX, 1 << 5, &mut no);
        self.imm(RAX, 2);
        self.bytes(&[0xEB, 5]); // over the other answer, which is 5 bytes
        for at in no {
            self.land(at);
        }
        self.imm(RAX, 1);
        self.lea_sym(Sym::Bss(HAS_AVX2), RCX);
        self.rm(true, &[0x89], RAX, RCX, 0);
        for r in [RDX, RCX, RBX] {
            self.pop(r);
        }
        self.byte(0xC3);
        for at in std::mem::take(&mut self.asks) {
            self.patch(at, (start as i64 - at as i64 - 4) as i32);
        }
    }

    /// An instruction with a VEX prefix: `d` = `a` op `b`. `[map, pp, l]`: map 1 is 0F, 2 is 0F38 and 3 is
    /// 0F3A; pp 1 is 66; l 1 is four numbers.
    #[cfg(feature = "hypo")]
    fn vex(&mut self, [map, pp, l]: [u8; 3], op: u8, d: u8, a: u8, b: Rm) {
        let (Rm::Reg(rm) | Rm::Mem(rm, _)) = b;
        let high = (d >> 3 ^ 1) << 7 | 1 << 6 | (rm >> 3 ^ 1) << 5;
        self.bytes(&[0xC4, high | map, (!a & 15) << 3 | l << 2 | pp, op]);
        match b {
            Rm::Reg(rm) => self.byte(0xC0 | (d & 7) << 3 | rm & 7),
            Rm::Mem(base, disp) => self.modrm_mem(d, base, disp),
        }
    }

    /// One bit for the sign of each number in `x`.
    #[cfg(feature = "hypo")]
    fn signs(&mut self, r: u8, x: u8, wide: bool) {
        if wide { self.vex([1, 1, 1], 0x50, r, 0, Rm::Reg(x)) } else { self.packed(0x50, r, x) }
    }

    /// `step` for four numbers.
    #[cfg(feature = "hypo")]
    fn wide_step(&mut self, step: &crate::hypo_simd::Step) {
        use crate::hypo_simd::Step;
        match *step {
            Step::Bin { k, d, a, b } => self.vex([1, 1, 1], lane_op(k), d, a, Rm::Reg(b)),
            Step::Shift { k, d, a, by } => {
                self.vex([1, 1, 1], 0x73, if k == BinK::Shl { 6 } else { 2 }, d, Rm::Reg(a));
                self.byte(by);
            }
            Step::Sqrt { d, a } => self.vex([1, 1, 1], 0x51, d, 0, Rm::Reg(a)),
            Step::Mov { d, a } => {
                if d != a {
                    self.vex([1, 0, 1], 0x28, d, 0, Rm::Reg(a));
                }
            }
            Step::Cmp { k: BinK::Eq, d, a, b } => self.vex([2, 1, 1], 0x29, d, a, Rm::Reg(b)),
            Step::Cmp { k: BinK::Lt, d, a, b } => self.vex([2, 1, 1], 0x37, d, b, Rm::Reg(a)), // b > a
            Step::Cmp { k, d, a, b } => {
                self.vex([1, 1, 1], 0xC2, d, a, Rm::Reg(b));
                self.byte(which(k));
            }
            Step::Pick { d, a, m } => {
                self.vex([3, 1, 1], 0x4B, d, d, Rm::Reg(a)); // vblendvpd
                self.byte(m << 4);
            }
            // If the numbers are equal or one is not a number, these give the second, which is `d`.
            Step::Best { most, d, a, .. } => self.vex([1, 1, 1], if most { 0x5F } else { 0x5D }, d, a, Rm::Reg(d)),
            Step::Fill { d, place } => self.vex([1, 0, 1], 0x10, d, 0, Rm::Mem(RSP, 32 * place as i32)),
            Step::Load { .. } | Step::Store { .. } | Step::Check { .. } => unreachable!("not a calculation"),
        }
    }

    /// One calculation on two numbers. Comparing whole numbers and `Pick` need the registers in `t`.
    #[cfg(feature = "hypo")]
    fn step(&mut self, step: &crate::hypo_simd::Step, t: [u8; 2]) {
        use crate::hypo_simd::Step;
        match *step {
            Step::Bin { k, d, a, b } => {
                self.movaps(d, a);
                self.packed(lane_op(k), d, b);
            }
            Step::Shift { k, d, a, by } => {
                self.movaps(d, a);
                self.packed(0x73, if k == BinK::Shl { 6 } else { 2 }, d);
                self.byte(by);
            }
            Step::Sqrt { d, a } => self.packed(0x51, d, a),
            Step::Mov { d, a } => self.movaps(d, a),
            Step::Cmp { k: BinK::Eq, d, a, b } => {
                self.movaps(d, a);
                self.packed(0x76, d, b); // pcmpeqd: both halves have to be equal
                self.packed(0x70, t[0], d);
                self.byte(0xB1);
                self.packed(0xDB, d, t[0]);
            }
            Step::Cmp { k: BinK::Lt, d, a, b } => {
                // The upper halves decide. If they are equal, the sign of a - b does.
                self.movaps(t[0], b);
                self.packed(0x76, t[0], a);
                self.movaps(t[1], a);
                self.packed(0xFB, t[1], b);
                self.packed(0xDB, t[0], t[1]);
                self.movaps(t[1], b);
                self.packed(0x66, t[1], a); // pcmpgtd
                self.packed(0xEB, t[0], t[1]);
                self.packed(0x70, d, t[0]);
                self.byte(0xF5);
            }
            Step::Cmp { k, d, a, b } => {
                self.movaps(d, a);
                self.packed(0xC2, d, b); // cmppd
                self.byte(which(k));
            }
            Step::Pick { d, a, m } => {
                self.movaps(t[0], d);
                self.packed(0xEF, t[0], a);
                self.packed(0xDB, t[0], m);
                self.packed(0xEF, d, t[0]);
            }
            Step::Best { most, d, a, m } => {
                self.movaps(m, a);
                self.packed(if most { 0x5F } else { 0x5D }, m, d); // maxpd, minpd
                self.movaps(d, m);
            }
            Step::Fill { d, place } => self.rm(false, &[0x0F, 0x10], d, RSP, 16 * place as i32),
            Step::Load { .. } | Step::Store { .. } | Step::Check { .. } => unreachable!("not a calculation"),
        }
    }

    /// Leaves the rounds and the results on the stack, where the `Lane` instructions behind this one take them.
    /// If there are lanes for registers of four, the narrow form uses the first half of them.
    #[cfg(feature = "hypo")]
    fn race(&mut self, f: &Frame, d: V, r: &crate::hypo_pairs::Race) {
        let (same, starts) = r.args.split_at(r.same.len());
        let each = r.starts.len() / r.live.len();
        let lanes = starts.len() / each;
        // The arguments are pushed so that what goes into one register is together in memory.
        for a in same {
            self.push_op(f, *a);
        }
        let per = lanes / r.live.len();
        for first in (0..lanes).step_by(per) {
            for s in 0..each {
                for lane in (first..first + per).rev() {
                    self.push_op(f, starts[lane * each + s]);
                }
            }
        }
        // From the top of the stack: values that wait for their turn, registers that Windows wants back, then
        // the results as they are in the registers. Below them are the arguments. What this leaves goes to
        // where the arguments end, which must not reach into the results.
        let kept: &[u8] = if self.abi.shadow == 0 { &[] } else { &[6, 7, 8, 9, 10, 11, 12, 13, 14, 15] };
        let kept_at = 8 * (per * r.places) as i32;
        let raw_at = kept_at + 16 * kept.len() as i32;
        let raw = 8 * (lanes * r.results.len() / r.live.len()) as i32;
        let args = 8 * r.args.len() as i32;
        // The stack is a multiple of 16 outside of this. Keep it so here: what waits in memory is read each round.
        let pad = ((raw + 8 - args).max(0) + 15) / 16 * 16 + args % 16;
        let args_at = raw_at + raw + pad;
        let left_at = args_at + args - raw - 8;
        self.rr(true, &[0x81], 5, RSP);
        self.word(args_at);
        for (n, x) in kept.iter().enumerate() {
            self.rm(false, &[0x0F, 0x11], *x, RSP, kept_at + 16 * n as i32); // movups
        }
        if self.wide {
            let narrow = self.unless_wide();
            self.run_race(r, args_at, raw_at, 4);
            self.bytes(&VZEROUPPER);
            self.settle(r, raw_at, left_at, 4);
            self.byte(0xE9);
            let both = self.text.len();
            self.word(0);
            self.land(narrow);
            self.run_race(r, args_at, raw_at, 2);
            self.settle(r, raw_at, left_at, 2);
            self.land(both);
        } else {
            self.run_race(r, args_at, raw_at, 2);
            self.settle(r, raw_at, left_at, 2);
        }
        for (n, x) in kept.iter().enumerate() {
            self.rm(false, &[0x0F, 0x10], *x, RSP, kept_at + 16 * n as i32);
        }
        self.rr(true, &[0x81], 0, RSP);
        self.word(left_at);
        self.done(f, d, RDX);
    }

    /// Puts the rounds and then the results of one lane after the other at `left_at`.
    #[cfg(feature = "hypo")]
    fn settle(&mut self, r: &crate::hypo_pairs::Race, raw_at: i32, left_at: i32, per: usize) {
        self.rm(true, &[0x89], RAX, RSP, left_at);
        let each = r.results.len() / r.live.len();
        for lane in 0..per * r.live.len() {
            for n in 0..each {
                let from = per * (lane / per * each + n) + lane % per;
                self.rm(true, &[0x8B], RCX, RSP, raw_at + 8 * from as i32);
                self.rm(true, &[0x89], RCX, RSP, left_at + 8 * (1 + lane * each + n) as i32);
            }
        }
    }

    /// The rounds, with `per` numbers in a register. Leaves how many there were in rax, how many lanes are done
    /// in rdx, and the results at `raw_at`.
    #[cfg(feature = "hypo")]
    fn run_race(&mut self, r: &crate::hypo_pairs::Race, args_at: i32, raw_at: i32, per: usize) {
        use crate::hypo_pairs::Place;
        let wide = per == 4;
        let store = |asm: &mut Self, x: u8, at: i32| {
            if wide { asm.vex([1, 0, 1], 0x11, x, 0, Rm::Mem(RSP, at)) } else { asm.rm(false, &[0x0F, 0x11], x, RSP, at) }
        };
        // How far apart registers of four are among the arguments, which are for both forms.
        let (each, pairs) = (r.starts.len() / r.live.len(), r.live.len());
        let apart = (r.args.len() - r.same.len()) / r.starts.len();
        let end = args_at + 8 * r.args.len() as i32;
        let t = r.scratch[0];
        for (n, to) in r.same.iter().chain(&r.starts).enumerate() {
            let x = match to {
                Place::Reg(x) => *x,
                Place::Memory(_) => t,
            };
            if n < r.same.len() {
                let at = end - 8 * (n as i32 + 1);
                if wide {
                    self.vex([2, 1, 1], 0x19, x, 0, Rm::Mem(RSP, at)); // vbroadcastsd
                } else {
                    self.bytes(&[0xF2]);
                    self.rm(false, &[0x0F, 0x10], x, RSP, at); // movsd
                    self.packed(0x6C, x, x); // punpcklqdq
                }
            } else {
                let (pair, s) = ((n - r.same.len()) / each, (n - r.same.len()) % each);
                let lane = pair * per;
                let at = end - 8 * (r.same.len() + (lane / apart * each + s + 1) * apart) as i32 + 8 * (lane % apart) as i32;
                if wide {
                    self.vex([1, 0, 1], 0x10, x, 0, Rm::Mem(RSP, at));
                } else {
                    // One by one: they were stored one by one just now.
                    self.byte(0x66);
                    self.rm(false, &[0x0F, 0x12], x, RSP, at); // movlpd
                    self.byte(0x66);
                    self.rm(false, &[0x0F, 0x16], x, RSP, at + 8); // movhpd
                }
            }
            if let Place::Memory(at) = to {
                store(self, x, 8 * (per * at) as i32);
            }
        }
        for v in &r.live {
            // All bits.
            if wide { self.vex([1, 1, 1], 0x76, *v, *v, Rm::Reg(*v)) } else { self.packed(0x76, *v, *v) }
        }
        for v in &r.bad {
            if wide { self.vex([1, 1, 1], 0xEF, *v, *v, Rm::Reg(*v)) } else { self.packed(0xEF, *v, *v) }
        }
        self.imm(RAX, 0);
        // How many rounds more may be spent on guesses once this trip is done: some, and twice what it took.
        self.imm(R8, 1024);
        let top = self.text.len();
        for step in &r.steps {
            if wide { self.wide_step(step) } else { self.step(step, r.scratch) }
        }
        self.rr(true, &[0x83], 0, RAX);
        self.byte(1);
        // One bit in rdx for each lane that still runs.
        for (pair, live) in r.live.iter().enumerate().rev() {
            self.signs(RCX, *live, wide);
            if let Some(bad) = r.bad.get(pair) {
                self.signs(R10, *bad, wide);
                self.rr(false, &[0xF7], 2, R10); // not
                self.rr(false, &[0x21], R10, RCX);
            }
            if pair + 1 == pairs {
                self.mov(RDX, RCX);
            } else {
                self.rr(false, &[0xC1], 4, RDX); // shl
                self.byte(per as u8);
                self.rr(false, &[0x09], RCX, RDX);
            }
        }
        self.mov(RCX, RDX);
        self.rr(false, &[0x83], 4, RCX); // and ecx, 1
        self.byte(1);
        for _ in 0..3 {
            self.rr(true, &[0x01], RCX, R8);
        }
        self.rr(true, &[0x83], 5, R8);
        self.byte(1);
        self.bytes(&[0x0F, 0x8E]); // jle, on what is left of the rounds
        let spent = self.text.len();
        self.word(0);
        let limit = r.limited.then(|| {
            self.rr(true, &[0x81], 7, RAX); // cmp
            self.word(1 << crate::hypo_pairs::MOST_ROUNDS);
            self.bytes(&[0x0F, 0x8D]); // jge
            self.word(0);
            self.text.len() - 4
        });
        self.rr(false, &[0x85], RDX, RDX);
        self.bytes(&[0x0F, 0x85]); // jne
        self.word((top as i64 - self.text.len() as i64 - 4) as i32);
        self.land(spent);
        if let Some(at) = limit {
            self.land(at);
        }
        // A lane that would stop the program is not finished either.
        self.imm(R8, 0);
        for (pair, live) in r.live.iter().enumerate().rev() {
            self.signs(RCX, *live, wide);
            if let Some(bad) = r.bad.get(pair) {
                self.signs(R10, *bad, wide);
                self.rr(false, &[0x09], R10, RCX);
            }
            self.rr(false, &[0xC1], 4, R8);
            self.byte(per as u8);
            self.rr(false, &[0x09], RCX, R8);
        }
        self.imm(RDX, 0);
        let mut done = Vec::new();
        for lane in 0..per * pairs {
            self.rr(false, &[0xF7], 0, R8); // test
            self.word(1 << lane);
            self.bytes(&[0x0F, 0x85]);
            done.push(self.text.len());
            self.word(0);
            self.rr(false, &[0x83], 0, RDX);
            self.byte(1);
        }
        for at in done {
            self.land(at);
        }
        for (n, v) in r.results.iter().enumerate() {
            store(self, *v, raw_at + 8 * (per * n) as i32);
        }
    }

    /// An instruction on two packed numbers.
    #[cfg(feature = "hypo")]
    fn packed(&mut self, op: u8, d: u8, s: u8) {
        self.byte(0x66);
        self.rr(false, &[0x0F, op], d, s);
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
            Inst::Lane(d, _) => {
                self.pop(RAX);
                self.done(f, *d, RAX);
            }
            #[cfg(feature = "hypo")]
            Inst::Pick(k, d, x, y, a, b, _) => {
                // The flags may still be those of the `Pick` in front, because a move does not change them.
                let same = self.picked.filter(|p| p.0 == self.text.len() && (p.1, p.2, p.3) == (*k, *x, *y)).map(|p| p.4);
                let turned = same.is_none() && *a == Op::C(0);
                let (yes, no) = if turned { (*b, *a) } else { (*a, *b) };
                let used = [*x, *y, yes].map(|op| if let Op::V(v) = op { Some(f.alloc.loc[v as usize]) } else { None });
                let rd = match f.alloc.loc[*d as usize] {
                    Loc::Reg(r) if !used.contains(&Some(Loc::Reg(r))) => r,
                    _ => RDX,
                };
                // `imm` makes a zero with an instruction that changes the flags.
                let zero = |asm: &mut Asm, r: u8| {
                    asm.rex(false, 0, r, false);
                    asm.byte(0xB8 | r & 7);
                    asm.word(0);
                };
                if no == Op::C(0) && same.is_some() { zero(self, rd) } else { self.into(f, no, rd) }
                let cc = match k {
                    _ if same.is_some() => same.unwrap_or(NE),
                    BinK::And => {
                        self.test(f, *x, *y);
                        NE
                    }
                    _ => self.compare(f, *k, *x, *y),
                };
                let cmov = [0x0F, 0x40 | (cc ^ turned as u8)];
                match self.src(f, yes, RAX) {
                    Src::Mem(m) => self.rm(true, &cmov, rd, RBP, m),
                    Src::Reg(r) => self.rr(true, &cmov, rd, r),
                    Src::Imm(c) => {
                        if c == 0 { zero(self, RAX) } else { self.imm(RAX, c as i64) }
                        self.rr(true, &cmov, rd, RAX);
                    }
                }
                self.done(f, *d, rd);
                self.picked = (![x, y].contains(&&Op::V(*d))).then_some((self.text.len(), *k, *x, *y, cc));
            }
            #[cfg(feature = "hypo")]
            Inst::Entry(d) => {
                let rd = Self::dest(f, *d);
                // Above the saved rbp, once there is a frame.
                let (base, up) = if self.early { (RSP, 0) } else { (RBP, 8) };
                self.rm(true, &[0x8D], rd, base, up);
                self.done(f, *d, rd);
            }
            Inst::Mov(d, s) => {
                if let Loc::Fp(home) = f.alloc.loc[*d as usize] {
                    let x = self.fget(f, *s, home);
                    self.movaps(home, x);
                    return;
                }
                let rd = Self::dest(f, *d);
                match (f.alloc.loc[*d as usize], *s) {
                    (Loc::Spill(slot), Op::C(c)) if i32::try_from(c).is_ok() => {
                        self.rm(true, &[0xC7], 0, RBP, Self::spill(f, slot));
                        self.word(c as i32);
                    }
                    _ => {
                        self.into(f, *s, rd);
                        self.done(f, *d, rd);
                    }
                }
            }
            Inst::Bin(k, d, a, b) => self.binary(f, *k, *d, *a, *b),
            Inst::Un(k, d, a) => self.unary(f, *k, *d, *a),
            Inst::Load(d, a, off, size) => {
                let mut base = self.get(f, *a, RAX);
                let disp = match i32::try_from(*off) {
                    Ok(o) => o,
                    Err(_) => {
                        self.imm(RCX, *off);
                        self.rr(true, &[0x01], base, RCX);
                        base = RCX;
                        0
                    }
                };
                let rd = Self::dest(f, *d);
                match size {
                    1 => self.rm(false, &[0x0F, 0xB6], rd, base, disp),
                    2 => self.rm(false, &[0x0F, 0xB7], rd, base, disp),
                    4 => self.rm(false, &[0x8B], rd, base, disp),
                    _ => self.rm(true, &[0x8B], rd, base, disp),
                }
                self.done(f, *d, rd);
            }
            Inst::Store(a, off, v, size) => {
                let mut base = self.get(f, *a, RAX);
                let disp = match i32::try_from(*off) {
                    Ok(o) => o,
                    Err(_) => {
                        self.imm(RDX, *off);
                        self.rr(true, &[0x01], base, RDX);
                        base = RDX;
                        0
                    }
                };
                let value = self.get(f, *v, RCX);
                match size {
                    1 => {
                        // Without a REX prefix, registers 4-7 would mean ah..bh.
                        self.rex(false, value, base, value >= 4);
                        self.byte(0x88);
                        self.modrm_mem(value, base, disp);
                    }
                    2 => {
                        self.byte(0x66);
                        self.rm(false, &[0x89], value, base, disp);
                    }
                    4 => self.rm(false, &[0x89], value, base, disp),
                    _ => self.rm(true, &[0x89], value, base, disp),
                }
            }
            Inst::Call(d, func, args) => {
                self.call(f, args, None);
                self.byte(0xE8);
                self.calls.push((self.text.len(), *func));
                self.word(0);
                if let Some(d) = d {
                    self.done(f, *d, RAX);
                }
            }
            Inst::CallPtr(d, p, args) => {
                self.call(f, args, Some(*p));
                self.bytes(&[0xFF, 0xD0]); // call rax
                if let Some(d) = d {
                    self.done(f, *d, RAX);
                }
            }
            Inst::CallExt(d, x, args) => {
                let (floats, float_ret) = self.floats[*x];
                let vectors = self.c_arguments(f, args, floats);
                self.imm(RAX, vectors); // vector registers used, for variadic callees
                self.bytes(&[0xFF, 0x15]);
                self.rel32(Sym::Import(*x));
                if let Some(d) = d {
                    if float_ret {
                        self.movq_from(RAX, 0);
                    }
                    self.done(f, *d, RAX);
                }
            }
            Inst::Syscall(d, args) => {
                const REGS: [u8; 7] = [RAX, RDI, RSI, RDX, R10, R8, R9];
                for a in args {
                    self.push_op(f, *a);
                }
                for i in (0..args.len()).rev() {
                    self.pop(REGS[i]);
                }
                self.bytes(&[0x0F, 0x05]);
                self.done(f, *d, RAX);
            }
            Inst::FuncAddr(d, func) => {
                let rd = Self::dest(f, *d);
                self.rex(true, rd, 0, false);
                self.bytes(&[0x8D, 0x05 | (rd & 7) << 3]);
                self.addresses.push((self.text.len(), *func));
                self.word(0);
                self.done(f, *d, rd);
            }
            Inst::Data(d, off) => {
                let rd = Self::dest(f, *d);
                self.lea_sym(Sym::Data(*off), rd);
                self.done(f, *d, rd);
            }
            Inst::Bss(d, off) => {
                let rd = Self::dest(f, *d);
                self.lea_sym(Sym::Bss(*off), rd);
                self.done(f, *d, rd);
            }
            Inst::Protect(d, func, arg, top, area) => {
                // Pushed and popped so that no operand is overwritten before it is read.
                for op in [*func, *arg, *top, *area] {
                    self.push_op(f, op);
                }
                self.pop(R11);
                self.pop(RDX);
                self.pop(self.abi.args[0]);
                self.pop(RAX);
                self.protect();
                self.done(f, *d, RAX);
            }
            Inst::Escape(area) => {
                self.into(f, *area, R11);
                self.escape();
            }
            Inst::Clone(d, func, arg, stack, ctid) => {
                // The child finds its function and argument on its own stack.
                self.into(f, *stack, RAX);
                self.arith(0x2B, 5, RAX, Src::Imm(16));
                let fp = self.get(f, *func, RCX);
                self.rm(true, &[0x89], fp, RAX, 0);
                let a = self.get(f, *arg, RCX);
                self.rm(true, &[0x89], a, RAX, 8);
                self.into(f, *ctid, RDX);
                self.mov(RSI, RAX);
                self.mov(R10, RDX);
                self.imm(RDI, 0x3D0F00); // threads that share everything
                self.imm(R8, 0);
                self.imm(RAX, 56);
                self.bytes(&[0x0F, 0x05]);
                self.bytes(&[0x48, 0x85, 0xC0]); // test rax, rax
                self.bytes(&[0x0F, 0x85]); // jnz past the child
                let skip = self.text.len();
                self.word(0);
                self.rm(true, &[0x8B], RAX, RSP, 0);
                self.rm(true, &[0x8B], RDI, RSP, 8);
                self.bytes(&[0xFF, 0xD0]);
                self.imm(RDI, 0);
                self.imm(RAX, 60);
                self.bytes(&[0x0F, 0x05]);
                self.land(skip);
                self.done(f, *d, RAX);
            }
        }
    }

    /// The registers a function must keep, in the 32-word area at `r11`: 0 stack pointer, 1 where to
    /// resume, then rbx rbp r12 r13 r14 r15, then rsi and rdi (kept across calls on Windows only).
    fn area_registers(&mut self, load: bool) {
        let mut regs = vec![RBX, RBP, 12, 13, 14, 15];
        if self.abi.shadow != 0 {
            regs.extend([RSI, RDI]);
        }
        for (i, r) in regs.into_iter().enumerate() {
            self.rm(true, &[if load { 0x8B } else { 0x89 }], r, R11, 16 + 8 * i as i32);
        }
    }

    /// `Protect`: rax the function, the first argument register its argument, rdx the stack top (0 for
    /// this stack), r11 the area.
    /// Gives 0 in rax when the function returns and 1 when `escape` ran.
    fn protect(&mut self) {
        let windows = self.abi.shadow != 0;
        if windows {
            // Windows checks the stack pointer against the thread block's idea of the stack, in its
            // own functions and in exception handling: keep that idea, to put it back afterwards.
            for field in TEB_STACK {
                self.bytes(&[0x65, 0x4C, 0x8B, 0x04, 0x25]); // mov r8, gs:[field]
                self.bytes(&field.to_le_bytes());
                self.bytes(&[0x41, 0x50]); // push r8
            }
            self.mov(R8, RDX); // not 0 when about to switch stacks
        }
        self.bytes(&[0x48, 0x85, 0xD2]); // test rdx, rdx
        self.bytes(&[0x75, 3]); // jnz past the next
        self.mov(RDX, RSP);
        self.bytes(&[0x48, 0x83, 0xE2, 0xF0]); // and rdx, -16
        self.arith(0x2B, 5, RDX, Src::Imm(16 + self.abi.shadow as i32));
        self.rm(true, &[0x89], RSP, RDX, self.abi.shadow as i32); // the old stack pointer, on the new stack
        self.rm(true, &[0x89], RSP, R11, 0);
        self.rex(true, R10, 0, false);
        self.bytes(&[0x8D, 0x05 | (R10 & 7) << 3]); // lea r10, [rip + resume]
        let resume = self.text.len();
        self.word(0);
        self.rm(true, &[0x89], R10, R11, 8);
        self.area_registers(false);
        self.mov(RSP, RDX);
        if windows {
            self.bytes(&[0x4D, 0x85, 0xC0]); // test r8, r8
            self.bytes(&[0x74, 0]); // jz past the new stack's description
            let skip = self.text.len();
            self.bytes(&[0x65, 0x4C, 0x89, 0x04, 0x25]); // mov gs:[top], r8
            self.bytes(&TEB_STACK[0].to_le_bytes());
            self.lea_sym(Sym::Bss(MODULE_STACK_LOW), R9);
            self.rm(true, &[0x8B], R9, R9, 0);
            for field in &TEB_STACK[1..] {
                self.bytes(&[0x65, 0x4C, 0x89, 0x0C, 0x25]); // mov gs:[low], r9
                self.bytes(&field.to_le_bytes());
            }
            self.text[skip - 1] = (self.text.len() - skip) as u8;
        }
        self.bytes(&[0xFF, 0xD0]); // call rax
        self.rm(true, &[0x8B], RSP, RSP, self.abi.shadow as i32);
        self.imm(RAX, 0);
        self.bytes(&[0xEB, 5]); // jmp past resume
        self.land(resume);
        self.imm(RAX, 1);
        if windows {
            for field in TEB_STACK.iter().rev() {
                self.bytes(&[0x41, 0x58]); // pop r8
                self.bytes(&[0x65, 0x4C, 0x89, 0x04, 0x25]); // mov gs:[field], r8
                self.bytes(&field.to_le_bytes());
            }
        }
    }

    /// `Escape`: r11 holds the area.
    fn escape(&mut self) {
        self.rm(true, &[0x8B], RCX, R11, 8);
        self.area_registers(true);
        self.rm(true, &[0x8B], RSP, R11, 0);
        self.bytes(&[0xFF, 0xE1]); // jmp rcx
    }

    /// Points the rel32 at `at` to the current position.
    fn land(&mut self, at: usize) {
        let delta = self.text.len() as i64 - (at as i64 + 4);
        self.patch(at, delta as i32);
    }

    fn patch(&mut self, at: usize, v: i32) {
        self.text[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// Leaves for `overflow` when the stack pointer has just crossed the floor. The distance test
    /// keeps other threads, whose stacks are nowhere near, out of it.
    fn guard(&mut self, overflow: usize) {
        if crate::opt::deep() {
            self.bytes(&[0x48, 0x8B, 0x05]); // mov rax, [rip + ...]
            self.rel32(Sym::Bss(STACK_FLOOR));
            self.arith(0x2B, 5, RAX, Src::Reg(RSP));
            self.rr(true, &[0xC1], 5, RAX);
            self.byte(20);
            self.bytes(&[0x0F, 0x84]); // jz overflow
            self.calls.push((self.text.len(), overflow));
            self.word(0);
            return;
        }
        self.lea_sym(Sym::Bss(STACK_FLOOR), RAX);
        self.rm(true, &[0x8B], RAX, RAX, 0);
        self.arith(0x2B, 5, RAX, Src::Reg(RSP));
        self.rr(true, &[0xC1], 5, RAX);
        self.byte(20);
        self.bytes(&[0x75, 5]); // jnz past the jump
        self.byte(0xE9);
        self.calls.push((self.text.len(), overflow));
        self.word(0);
    }

    /// Saves the frame pointer and the registers the function keeps, and makes room below them.
    fn prologue(&mut self, frame: &Frame, size: u32) {
        self.push(RBP);
        self.mov(RBP, RSP);
        for &r in &frame.alloc.saved {
            self.push(r);
        }
        // Touch each page in turn so that the guard page can grow the stack.
        for _ in 0..size / 4096 {
            self.arith(0x2B, 5, RSP, Src::Imm(4096));
            self.bytes(&[0x48, 0x85, 0x04, 0x24]); // test [rsp], rax
        }
        if !size.is_multiple_of(4096) {
            self.arith(0x2B, 5, RSP, Src::Imm((size % 4096) as i32));
        }
    }

    fn function(&mut self, func: &mut Func, guard: Option<usize>) {
        let abi = self.abi;
        let delay = delay_frame(func);
        let alloc = allocate(func, &abi.regs);
        let most_args = func
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(|i| match i {
                Inst::Call(_, _, a) | Inst::CallPtr(_, _, a) | Inst::CallExt(_, _, a) => Some(a.len()),
                _ => None,
            })
            .max();
        let out = most_args.map_or(0, |n| abi.shadow + n.saturating_sub(abi.args.len()) as u32 * 8);
        let saved = alloc.saved.len() as u32;
        // Keep the stack 16-byte aligned at every call.
        let size = (8 * saved + 8 * alloc.spills + out).next_multiple_of(16) - 8 * saved;
        let frame = Frame { alloc };

        // The frame-free blocks must get by on caller-saved registers, with no spills and no stack parameters.
        let windows = abi.shadow != 0;
        let delay = delay.filter(|d| {
            let ok = |v: V| match frame.alloc.loc[v as usize] {
                Loc::Reg(r) => abi.regs.caller.contains(&r),
                Loc::Fp(r) => abi.regs.fp_caller.contains(&r),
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
            let on_stack = places(func.params as usize, self.own.0, abi.args.len(), if windows { 4 } else { 8 }, windows).iter().any(|p| matches!(p, Place::Stack(_)));
            !on_stack && seen.into_iter().all(ok)
        });

        let late = delay.is_some() && crate::opt::deep();
        if let Some(overflow) = guard.filter(|_| !late) {
            self.guard(overflow);
        }
        if delay.is_none() {
            self.prologue(&frame, size);
        }

        let places = places(func.params as usize, self.own.0, abi.args.len(), if windows { 4 } else { 8 }, windows);
        let direct = crate::opt::deep() && !places.iter().any(|p| matches!(p, Place::Float(_)));
        if direct {
            let mut moves = Vec::new();
            for (p, place) in places.iter().enumerate() {
                match (place, frame.alloc.loc[p]) {
                    (Place::Int(k), Loc::Reg(r)) => moves.push((r, abi.args[*k])),
                    (Place::Int(k), _) => self.done(&frame, p as V, abi.args[*k]),
                    _ => {}
                }
            }
            self.moves(moves);
        }
        // Argument registers may be some value's home, so they all go to the stack first.
        let mut in_registers = Vec::new();
        for (p, place) in places.iter().enumerate().filter(|_| !direct) {
            match *place {
                Place::Int(k) => self.push(abi.args[k]),
                Place::Float(k) => {
                    self.movq_from(RAX, k as u8);
                    self.push(RAX);
                }
                Place::Stack(_) => continue,
            }
            in_registers.push(p);
        }
        for &p in in_registers.iter().rev() {
            match frame.alloc.loc[p] {
                Loc::Reg(r) => self.pop(r),
                Loc::Fp(r) => {
                    self.pop(RAX);
                    self.movq_to(r, RAX);
                }
                Loc::Spill(s) => self.rm(false, &[0x8F], 0, RBP, Self::spill(&frame, s)),
            }
        }
        for (p, place) in places.iter().enumerate() {
            if let Place::Stack(k) = *place {
                let rd = Self::dest(&frame, p as V);
                self.rm(true, &[0x8B], rd, RBP, (16 + abi.shadow + k as u32 * 8) as i32);
                self.done(&frame, p as V, rd);
            }
        }

        let order = frame.alloc.order.clone();
        let mut starts = vec![0usize; func.blocks.len()];
        let mut pending: Vec<(usize, usize)> = Vec::new();
        for (oi, &b) in order.iter().enumerate() {
            starts[b] = self.text.len();
            if delay.as_ref().is_some_and(|d| d.entry[b]) {
                if let Some(overflow) = guard.filter(|_| late) {
                    self.guard(overflow);
                }
                self.prologue(&frame, size);
            }
            #[cfg(feature = "hypo")]
            {
                self.early = delay.as_ref().is_some_and(|d| d.early[b]);
                self.picked = None;
            }
            let next = order.get(oi + 1).copied();
            let block = &func.blocks[b];
            // An addition or subtraction and the test that it did not overflow become one instruction
            // that sets the overflow flag, and a branch on it.
            let checked = overflow_check(block, &frame.alloc.uses);
            let fused = match (&block.term, block.insts.last()) {
                _ if checked.is_some() => None,
                (Term::Br(Op::V(c), ..), Some(Inst::Bin(k, d, a, v)))
                    if c == d
                        && k.is_compare()
                        && !matches!(k, BinK::FEq | BinK::FNe)
                        && frame.alloc.uses[*d as usize] == 1 =>
                {
                    Some((*k, *a, *v))
                }
                _ => None,
            };
            #[cfg(feature = "hypo")]
            let (product, bits) = if crate::opt::deep() {
                (crate::native::product_check(block, &frame.alloc.uses), fused.and_then(|_| crate::native::bits_test(block, &frame.alloc.uses)))
            } else {
                (None, None)
            };
            #[cfg(not(feature = "hypo"))]
            let (product, bits) = (None::<(usize, V, Op, Op)>, None::<(Op, Op)>);
            let ends = product.map(|p| p.0).or(checked).unwrap_or(fused.is_some() as usize + bits.is_some() as usize);
            let count = block.insts.len() - ends;
            let mut at = 0;
            while at < count {
                #[cfg(feature = "hypo")]
                if crate::opt::deep() && self.element(&frame, &block.insts[at..count]) {
                    at += 3;
                    continue;
                }
                #[cfg(feature = "hypo")]
                if crate::opt::deep() && self.scaled(&frame, &block.insts[at..count]) {
                    at += 2;
                    continue;
                }
                self.inst(&frame, &block.insts[at]);
                at += 1;
            }
            if let Some((_, p, a, b)) = product {
                // `imul` sets the overflow flag, and the moves after it leave it be.
                self.inst(&frame, &Inst::Bin(BinK::Mul, p, a, b));
            }
            if checked.is_some() {
                // `add` and `sub` set the flags already, and the moves after them leave them be.
                self.inst(&frame, &block.insts[count]);
            }
            match &block.term {
                Term::Jmp(t) => {
                    if Some(*t) != next {
                        self.byte(0xE9);
                        pending.push((self.text.len(), *t));
                        self.word(0);
                    }
                }
                Term::Br(c, yes, no) => {
                    let cc = match fused {
                        _ if product.is_some() => NO,
                        Some((k, ..)) if let Some((a, mask)) = bits => {
                            self.test(&frame, a, mask);
                            if k == BinK::Eq { E } else { NE }
                        }
                        Some((k, a, v)) => self.compare(&frame, k, a, v),
                        None if checked.is_some() => NO,
                        None => {
                            let r = self.get(&frame, *c, RAX);
                            self.rr(true, &[0x85], r, r);
                            NE
                        }
                    };
                    // Condition codes come in pairs, so the low bit negates.
                    let (cc, first, second) = if Some(*yes) == next { (cc ^ 1, *no, *yes) } else { (cc, *yes, *no) };
                    self.bytes(&[0x0F, 0x80 | cc]);
                    pending.push((self.text.len(), first));
                    self.word(0);
                    if Some(second) != next {
                        self.byte(0xE9);
                        pending.push((self.text.len(), second));
                        self.word(0);
                    }
                }
                Term::Switch(v, cases, other) => {
                    let r = self.get(&frame, *v, RAX);
                    self.mov(RAX, r);
                    self.switch(cases, *other, &mut pending);
                }
                Term::Ret(v) => {
                    self.into(&frame, *v, RAX);
                    if self.own.1 {
                        self.movq_to(0, RAX);
                    }
                    if !delay.as_ref().is_some_and(|d| d.early[b]) {
                        // lea rsp, [rbp - 8 * saved]
                        self.rm(true, &[0x8D], RSP, RBP, -8 * saved as i32);
                        for &r in frame.alloc.saved.iter().rev() {
                            self.pop(r);
                        }
                        self.pop(RBP);
                    }
                    self.byte(0xC3);
                }
                Term::Trap => self.bytes(&[0x0F, 0x0B]),
            }
        }
        for (at, target) in pending {
            let delta = starts[target] as i64 - (at as i64 + 4);
            self.patch(at, delta as i32);
        }
    }

    /// Binary search over sorted case values, with the scrutinee in rax.
    fn switch(&mut self, cases: &[(i64, usize)], other: usize, pending: &mut Vec<(usize, usize)>) {
        let compare = |asm: &mut Asm, value: i64| match i32::try_from(value) {
            Ok(v) => asm.arith(0x3B, 7, RAX, Src::Imm(v)),
            Err(_) => {
                asm.imm(RCX, value);
                asm.arith(0x3B, 7, RAX, Src::Reg(RCX));
            }
        };
        if cases.len() <= 4 {
            for &(value, to) in cases {
                compare(self, value);
                self.bytes(&[0x0F, 0x80 | E]);
                pending.push((self.text.len(), to));
                self.word(0);
            }
            self.byte(0xE9);
            pending.push((self.text.len(), other));
            self.word(0);
            return;
        }
        let mid = cases.len() / 2;
        compare(self, cases[mid].0);
        self.bytes(&[0x0F, 0x80 | L]);
        let low = self.text.len();
        self.word(0);
        self.switch(&cases[mid..], other, pending);
        self.land(low);
        self.switch(&cases[..mid], other, pending);
    }
}

pub fn generate(module: &Module, target: Target) -> Code {
    let abi = if target == Target::WindowsX64 { &WIN } else { &SYSV };
    let mut asm = Asm { text: Vec::new(), relocs: Vec::new(), calls: Vec::new(), addresses: Vec::new(), floats: floats(module), own: Default::default(), abi, #[cfg(feature = "hypo")] picked: None, #[cfg(feature = "hypo")] early: false, #[cfg(feature = "hypo")] wide: crate::opt::hypo().0 & crate::hypo::Parts::CPU != 0, #[cfg(feature = "hypo")] asks: Vec::new() };
    // Entry: record the arguments, then run main, which never returns. A library has none.
    if module.exports.is_empty() {
        match target {
            Target::LinuxX64 => {
                asm.rm(true, &[0x8B], RDI, RSP, 0); // argc
                asm.rm(true, &[0x8D], RSI, RSP, 8); // argv
            }
            // Windows has no such arguments; the runtime asks for the command line.
            Target::WindowsX64 => {
                asm.imm(RDI, 0);
                asm.imm(RSI, 0);
            }
            _ => {}
        }
        asm.arith(0x23, 4, RSP, Src::Imm(-16));
        if abi.shadow != 0 {
            asm.arith(0x2B, 5, RSP, Src::Imm(abi.shadow as i32));
        }
        asm.lea_sym(Sym::Bss(8), RAX);
        asm.rm(true, &[0x89], RDI, RAX, 0);
        asm.rm(true, &[0x89], RSI, RAX, 8);
        asm.mov(RCX, RSP);
        asm.arith(0x2B, 5, RCX, Src::Imm(stack_budget(target) as i32));
        asm.rm(true, &[0x89], RCX, RAX, (STACK_FLOOR - 8) as i32);
        asm.byte(0xE8);
        asm.calls.push((asm.text.len(), module.main));
        asm.word(0);
        asm.bytes(&[0x0F, 0x0B]);
    }

    let mut starts = Vec::with_capacity(module.funcs.len());
    for f in &module.funcs {
        while !asm.text.len().is_multiple_of(16) {
            asm.byte(0xCC);
        }
        starts.push(asm.text.len());
        let guard = module.overflow.filter(|_| module.guard[starts.len() - 1]);
        let mut f = f.clone();
        #[cfg(feature = "hypo")]
        if crate::opt::hypo().0 & crate::hypo::Parts::SIMD != 0 {
            // On Windows a `Race` puts back the registers that are not free to use.
            crate::hypo_pairs::run(&mut f, vectors(&SYSV), asm.wide);
            // Without AVX2 it takes ten instructions to compare whole numbers.
            let worth = crate::hypo_simd::Worth { total: 32, whole: if asm.wide { 32 } else { 128 } };
            crate::hypo_simd::run(&mut f, vectors(asm.abi), worth);
        }
        #[cfg(feature = "hypo")]
        if crate::opt::deep() {
            let fast = crate::hypo_pick::run(&mut f, false);
            crate::hypo_shape::turn_loops(&mut f);
            crate::hypo_shape::go_on(&mut f, &fast);
        }
        let id = starts.len() - 1;
        asm.own = module.exports.iter().position(|e| e.1 == id).and_then(|i| module.floats.get(i)).copied().unwrap_or_default();
        asm.function(&mut f, guard);
    }
    #[cfg(feature = "hypo")]
    asm.answer();
    for (at, func) in std::mem::take(&mut asm.calls).into_iter().chain(std::mem::take(&mut asm.addresses)) {
        let delta = starts[func] as i64 - (at as i64 + 4);
        asm.patch(at, delta as i32);
    }
    Code { text: asm.text, relocs: asm.relocs, starts }
}

/// Fills in the rip-relative displacements once addresses are known.
pub fn relocate(code: &mut Code, layout: &Layout) {
    for r in &code.relocs {
        let delta = layout.address(r.sym) as i64 - (layout.text + r.at as u64 + 4) as i64;
        code.text[r.at..r.at + 4].copy_from_slice(&(delta as i32).to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fib(n)`: it tests `n` first, and a small `n` is returned as it is.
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
    fn registers_copied_one_by_one_end_up_as_if_copied_at_once() {
        // Every way to fill five registers from any of six.
        for n in 0..6usize.pow(5) {
            let moves: Vec<(u8, u8)> = (0..5).map(|to| (to + 1, (n / 6usize.pow(to as u32) % 6) as u8 + 1)).collect();
            let mut registers: [u8; 7] = std::array::from_fn(|r| r as u8);
            let steps = one_by_one(moves.clone());
            for (to, from) in &steps {
                registers[*to as usize] = registers[*from as usize];
            }
            assert!(moves.iter().all(|&(to, from)| registers[to as usize] == from), "{moves:?} became {steps:?}");
            assert_eq!(registers[6], 6);
        }
    }

    #[test]
    fn an_early_return_runs_without_a_frame() {
        for target in [Target::LinuxX64, Target::WindowsX64] {
            let code = generate(&fib_module(), target);
            let text = &code.text[code.starts[0]..];
            // push rbp; mov rbp, rsp comes after the test and the early return, not before.
            let frame = text.windows(4).position(|w| w == [0x55, 0x48, 0x89, 0xE5]).expect("a frame is built somewhere");
            let ret = text.iter().position(|&b| b == 0xC3).expect("a return");
            assert!(ret < frame, "{target:?}: the early ret ({ret}) must come before the frame ({frame}): {text:02x?}");
        }
    }
}
