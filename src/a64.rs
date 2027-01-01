//! arm64 instructions as BackTape. Registers are x0..x30 and `sp`, the vector registers' halves
//! are d0.. (low) and h0.. (high), and the condition flags are `nf`, `zf`, `cf` and `vf`.
//! Pointer signing is left out: signing and checking a pointer both leave it unchanged.

use super::{Flow, Lifter, Step, choose, float_op, number, plus, sign_extend};
use crate::image::Os;

fn mask(bits: u32) -> u64 {
    if bits >= 64 { u64::MAX } else { (1 << bits) - 1 }
}

fn and(value: &str, bits: u64) -> String {
    format!("({value}) & {}", number(bits as i64))
}

/// The value as a 32-bit register holds it, or all 64 bits.
fn low(value: String, wide: bool) -> String {
    if wide || value == "0" { value } else { format!("({value} & 0xffffffff)") }
}

/// The constant of a logical instruction, from its odd encoding.
fn bit_pattern(n: u32, immr: u32, imms: u32) -> Option<u64> {
    let length = 31u32.checked_sub((n << 6 | (!imms & 63)).leading_zeros())?;
    let size = 1u32 << length;
    let (ones, rotate) = (imms & (size - 1), immr & (size - 1));
    if size < 2 || ones == size - 1 {
        return None;
    }
    let mut element = mask(ones + 1);
    if rotate != 0 {
        element = (element >> rotate | element << (size - rotate)) & mask(size);
    }
    let mut out = element;
    let mut width = size;
    while width < 64 {
        out |= out << width;
        width *= 2;
    }
    Some(out)
}

fn condition_text(code: u32) -> &'static str {
    [
        "zf != 0", "zf == 0", "cf != 0", "cf == 0", "nf != 0", "nf == 0", "vf != 0", "vf == 0",
        "cf != 0 and zf == 0", "cf == 0 or zf != 0", "nf == vf", "nf != vf", "zf == 0 and nf == vf",
        "zf != 0 or nf != vf", "0 == 0", "0 == 0",
    ][code as usize & 15]
}

impl Lifter<'_> {
    /// Register `n`, where 31 is the zero register.
    pub(super) fn x(&mut self, n: u32) -> String {
        if n == 31 { "0".into() } else { self.name(format!("x{n}")) }
    }

    /// Register `n`, where 31 is the stack pointer.
    fn xsp(&mut self, n: u32) -> String {
        if n == 31 { "sp".into() } else { self.name(format!("x{n}")) }
    }

    pub(super) fn d(&mut self, n: u32) -> String {
        self.name(format!("d{n}"))
    }

    pub(super) fn h(&mut self, n: u32) -> String {
        self.name(format!("h{n}"))
    }

    /// Writes register `n`; a 32-bit write clears the top half.
    pub(super) fn set(&mut self, n: u32, value: String, wide: bool) -> Vec<String> {
        if n == 31 {
            return Vec::new();
        }
        let to = self.x(n);
        vec![format!("{to} = {}", if wide { value } else { and(&value, 0xFFFF_FFFF) })]
    }

    fn condition(&mut self, code: u32) -> String {
        for flag in ["nf", "zf", "cf", "vf"] {
            self.name(flag.into());
        }
        condition_text(code).into()
    }

    /// Adds or subtracts, leaving the result in `fr` and the four flags set. 32-bit values are
    /// moved to the top half first, where 64-bit arithmetic gives 32-bit flags.
    fn flagged(&mut self, a: &str, b: &str, subtract: bool, wide: bool) -> Vec<String> {
        self.condition(0);
        let [fa, fb, fr] = ["fa", "fb", "fr"].map(|n| self.name(n.into()));
        let shift = if wide { "" } else { " << 32" };
        let (op, carry, overflow) = if subtract {
            ("-", format!("if ult({fa}, {fb}) {{ 0 }} else {{ 1 }}"), format!("(({fa} ^ {fb}) & ({fa} ^ {fr})) < 0"))
        } else {
            ("+", choose(&format!("ult({fr}, {fa})")), format!("((~({fa} ^ {fb})) & ({fa} ^ {fr})) < 0"))
        };
        vec![
            format!("{fa} = ({a}){shift}"),
            format!("{fb} = ({b}){shift}"),
            format!("{fr} = {fa} {op} {fb}"),
            format!("nf = {}", choose(&format!("{fr} < 0"))),
            format!("zf = {}", choose(&format!("{fr} == 0"))),
            format!("cf = {carry}"),
            format!("vf = {}", choose(&overflow)),
        ]
    }

    /// Writes `fr` from `flagged` to register `d`.
    fn from_flagged(&mut self, d: u32, wide: bool) -> Vec<String> {
        self.set(d, if wide { "fr".into() } else { "ushr(fr, 32)".into() }, true)
    }

    fn logic_flags(&mut self, value: &str, wide: bool) -> Vec<String> {
        self.condition(0);
        let fr = self.name("fr".into());
        let shift = if wide { "" } else { " << 32" };
        vec![
            format!("{fr} = ({value}){shift}"),
            format!("nf = {}", choose(&format!("{fr} < 0"))),
            format!("zf = {}", choose(&format!("{fr} == 0"))),
            "cf = 0".into(),
            "vf = 0".into(),
        ]
    }

    /// A register shifted by a constant, as the second operand of many instructions.
    fn shifted(&mut self, m: u32, kind: u32, amount: u32, wide: bool) -> String {
        let x = self.x(m);
        let size = if wide { 64 } else { 32 };
        if amount == 0 || x == "0" {
            return x;
        }
        match kind {
            0 => format!("({x} << {amount})"),
            1 => format!("ushr({}, {amount})", low(x, wide)),
            2 if wide => format!("({x} >> {amount})"),
            2 => format!("({x} << 32 >> {})", 32 + amount),
            _ => {
                let x = low(x, wide);
                format!("(ushr({x}, {amount}) | ({x} << {}))", size - amount)
            }
        }
    }

    /// The second operand of an add or subtract that widens part of a register first.
    fn extended(&mut self, m: u32, option: u32, amount: u32) -> String {
        let x = self.x(m);
        let value = match option {
            0 => format!("({x} & 0xff)"),
            1 => format!("({x} & 0xffff)"),
            2 => format!("({x} & 0xffffffff)"),
            4 => format!("({x} << 56 >> 56)"),
            5 => format!("({x} << 48 >> 48)"),
            6 => format!("({x} << 32 >> 32)"),
            _ => x,
        };
        if amount == 0 { value } else { format!("({value} << {amount})") }
    }

    pub(super) fn arm(&mut self, at: u64) -> Option<Step> {
        let w = u32::from_le_bytes(self.image.code(at)?.get(..4)?.try_into().unwrap());
        let mut step = Step { len: 4, lines: Vec::new(), flow: Flow::Next, refers: None };
        if w & 0x0A00_0000 == 0x0800_0000 {
            self.arm_memory(at, w, &mut step)?;
        } else if w & 0x0E00_0000 == 0x0A00_0000 {
            self.arm_registers(w, &mut step)?;
        } else if w & 0x1C00_0000 == 0x1000_0000 {
            self.arm_immediate(at, w, &mut step)?;
        } else if w & 0x1C00_0000 == 0x1400_0000 {
            self.arm_branch(at, w, &mut step)?;
        } else {
            self.arm_float(w, &mut step)?;
        }
        Some(step)
    }

    fn arm_immediate(&mut self, at: u64, w: u32, step: &mut Step) -> Option<()> {
        let (d, n) = (w & 31, w >> 5 & 31);
        let wide = w >> 31 != 0;
        let size = if wide { 64 } else { 32 };
        let op = w >> 29 & 3;
        match w >> 23 & 7 {
            0 | 1 => {
                // adr, adrp
                let imm = sign_extend(((w >> 5 & 0x7FFFF) << 2 | w >> 29 & 3) as u64, 21);
                let to = if wide {
                    (at & !0xFFF).wrapping_add((imm << 12) as u64)
                } else {
                    let t = at.wrapping_add(imm as u64);
                    step.refers = Some(t);
                    t
                };
                let value = self.here(to);
                step.lines = self.set(d, value, true);
            }
            2 => {
                let imm = ((w >> 10 & 0xFFF) as i64) << (12 * (w >> 22 & 1));
                let (subtract, flags) = (op & 2 != 0, op & 1 != 0);
                let left = self.xsp(n);
                if flags {
                    step.lines = self.flagged(&left, &number(imm), subtract, wide);
                    step.lines.extend(self.from_flagged(d, wide));
                } else {
                    let value = plus(&left, if subtract { -imm } else { imm });
                    let to = self.xsp(d);
                    step.lines.push(format!("{to} = {}", if wide { value } else { and(&value, 0xFFFF_FFFF) }));
                }
            }
            4 => {
                let pattern = bit_pattern(w >> 22 & 1, w >> 16 & 63, w >> 10 & 63)? & mask(size);
                let left = self.x(n);
                let sym = ["&", "|", "^", "&"][op as usize];
                let value = if left == "0" && op == 1 {
                    number(pattern as i64)
                } else {
                    format!("{left} {sym} {}", number(pattern as i64))
                };
                if op == 3 {
                    step.lines = self.logic_flags(&value, wide);
                    step.lines.extend(self.set(d, value, wide));
                } else {
                    // Without flags, register 31 as the destination is the stack pointer.
                    let to = self.xsp(d);
                    step.lines.push(format!("{to} = {}", if wide { value } else { and(&value, 0xFFFF_FFFF) }));
                }
            }
            5 => {
                let shift = (w >> 21 & 3) * 16;
                let value = ((w >> 5 & 0xFFFF) as u64) << shift;
                let value = match op {
                    0 => number((!value & mask(size)) as i64),
                    2 => number(value as i64),
                    3 => {
                        let old = self.x(d);
                        let keep = !(0xFFFFu64 << shift) & mask(size);
                        format!("{old} & {} | {}", number(keep as i64), number(value as i64))
                    }
                    _ => return None,
                };
                step.lines = self.set(d, value, true);
            }
            6 => {
                let (r, s) = (w >> 16 & 63, w >> 10 & 63);
                let x = self.x(n);
                let value = match (op, s >= r) {
                    // Take bits r..=s down to the bottom.
                    (2, true) if s == size - 1 && r == 0 => x,
                    (2, true) => and(&format!("ushr({x}, {r})"), mask(s - r + 1)),
                    (0, true) => format!("{x} << {} >> {}", 63 - s, 63 - s + r),
                    // Put bits 0..=s at position size - r.
                    (2, false) => format!("({}) << {}", and(&x, mask(s + 1)), size - r),
                    (0, false) => format!("({x} << {} >> {}) << {}", 63 - s, 63 - s, size - r),
                    (1, inside) => {
                        let (from, position, length) = if inside {
                            (format!("ushr({x}, {r})"), 0, s - r + 1)
                        } else {
                            (x, size - r, s + 1)
                        };
                        let old = self.x(d);
                        let field = mask(length) << position;
                        format!("({}) | (({}) << {position})", and(&old, !field & mask(size)), and(&from, mask(length)))
                    }
                    _ => return None,
                };
                step.lines = self.set(d, value, wide);
            }
            _ => {
                // extr, which is also ror
                let (m, amount) = (w >> 16 & 31, w >> 10 & 63);
                let (high, low_part) = (self.x(n), self.x(m));
                let low_part = low(low_part, wide);
                let value = if amount == 0 {
                    low_part
                } else {
                    format!("ushr({low_part}, {amount}) | ({high} << {})", size - amount)
                };
                step.lines = self.set(d, value, wide);
            }
        }
        Some(())
    }

    fn arm_registers(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (d, n, m) = (w & 31, w >> 5 & 31, w >> 16 & 31);
        let wide = w >> 31 != 0;
        let size = if wide { 64 } else { 32 };
        let amount = w >> 10 & 63;
        if w & 0x1F00_0000 == 0x0A00_0000 {
            // and, orr, eor, ands and their "not" forms
            let op = w >> 29 & 3;
            let left = self.x(n);
            let mut right = self.shifted(m, w >> 22 & 3, amount, wide);
            if w >> 21 & 1 != 0 {
                right = format!("(~{right})");
            }
            let value = match op {
                0 | 3 => format!("{left} & {right}"),
                1 if left == "0" => right,
                1 => format!("{left} | {right}"),
                _ => format!("{left} ^ {right}"),
            };
            if op == 3 {
                step.lines = self.logic_flags(&value, wide);
            }
            step.lines.extend(self.set(d, value, wide));
        } else if w & 0x1F00_0000 == 0x0B00_0000 {
            let (subtract, flags) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0);
            let extended = w >> 21 & 1 != 0;
            let (left, right) = if extended {
                (self.xsp(n), self.extended(m, w >> 13 & 7, amount & 7))
            } else {
                (self.x(n), self.shifted(m, w >> 22 & 3, amount, wide))
            };
            if flags {
                step.lines = self.flagged(&left, &right, subtract, wide);
                step.lines.extend(self.from_flagged(d, wide));
            } else {
                let value = format!("{left} {} {right}", if subtract { "-" } else { "+" });
                if extended {
                    let to = self.xsp(d);
                    step.lines.push(format!("{to} = {}", if wide { value } else { and(&value, 0xFFFF_FFFF) }));
                } else {
                    step.lines = self.set(d, value, wide);
                }
            }
        } else if w & 0x1F00_0000 == 0x1B00_0000 {
            // multiply, with an optional add or subtract
            let extra = w >> 10 & 31;
            let (x, y) = (self.x(n), self.x(m));
            let kind = w >> 21 & 7;
            let value = match kind {
                2 => format!("mulh({x}, {y})"),
                6 => format!("umulh({x}, {y})"),
                0 | 1 | 5 => {
                    let product = match kind {
                        0 => format!("{x} * {y}"),
                        1 => format!("({x} << 32 >> 32) * ({y} << 32 >> 32)"),
                        _ => format!("({x} & 0xffffffff) * ({y} & 0xffffffff)"),
                    };
                    let z = self.x(extra);
                    match w >> 15 & 1 {
                        0 if z == "0" => product,
                        0 => format!("{z} + {product}"),
                        _ => format!("{z} - {product}"),
                    }
                }
                _ => return None,
            };
            step.lines = self.set(d, value, wide);
        } else if w & 0x1FE0_0000 == 0x1A80_0000 {
            // csel, csinc, csinv, csneg
            let condition = self.condition(w >> 12 & 15);
            let (x, y) = (self.x(n), self.x(m));
            let other = match (w >> 30 & 1, w >> 10 & 1) {
                (0, 0) => y,
                (0, _) => format!("{y} + 1"),
                (_, 0) => format!("~{y}"),
                _ => format!("0 - {y}"),
            };
            step.lines = self.set(d, format!("if {condition} {{ {x} }} else {{ {other} }}"), wide);
        } else if w & 0x1FE0_0410 == 0x1A40_0000 {
            // ccmp, ccmn: compare only if the condition holds, otherwise take these flags
            let condition = self.condition(w >> 12 & 15);
            let left = self.x(n);
            let right = if w >> 11 & 1 != 0 { m.to_string() } else { self.x(m) };
            // The condition reads the flags that are about to be replaced.
            let was = self.name("was".into());
            step.lines.push(format!("{was} = {}", choose(&condition)));
            step.lines.extend(self.flagged(&left, &right, w >> 30 & 1 != 0, wide));
            for (flag, bit) in [("nf", 8), ("zf", 4), ("cf", 2), ("vf", 1)] {
                step.lines.push(format!("{flag} = if {was} != 0 {{ {flag} }} else {{ {} }}", u32::from(d & bit != 0)));
            }
        } else if w & 0x5FE0_0000 == 0x1AC0_0000 {
            let (x, y) = (self.x(n), self.x(m));
            let by = format!("({y} & {})", size - 1);
            let signed = |v: &str| if wide { v.to_string() } else { format!("({v} << 32 >> 32)") };
            let value = match amount {
                2 => {
                    let (x, y) = (low(x, wide), low(y, wide));
                    format!("if {y} == 0 {{ 0 }} else {{ udiv({x}, {y}) }}")
                }
                3 => {
                    let (x, y) = (signed(&x), signed(&y));
                    // The one quotient that does not fit wraps around, as the processor does.
                    format!("if {y} == 0 {{ 0 }} else if {y} == -1 {{ 0 - {x} }} else {{ {x} / {y} }}")
                }
                8 => format!("{x} << {by}"),
                9 => format!("ushr({}, {by})", low(x, wide)),
                10 => format!("{} >> {by}", signed(&x)),
                11 => {
                    let x = low(x, wide);
                    format!("ushr({x}, {by}) | ({x} << (({size} - {by}) & {}))", size - 1)
                }
                _ => return None,
            };
            step.lines = self.set(d, value, wide);
        } else if w & 0x5FE0_0000 == 0x5AC0_0000 {
            match (w >> 16 & 31, amount) {
                // Signing, checking and stripping pointers all leave the address as it is.
                (1, _) => {}
                (0, 4) => {
                    let x = low(self.x(n), wide);
                    self.helpers.insert("leading_zeros");
                    step.lines = self.set(d, format!("leading_zeros({x}) - {}", 64 - size), true);
                }
                (0, kind @ (2 | 3)) => {
                    let x = self.x(n);
                    self.helpers.insert("swap_bytes");
                    let value = match (wide, kind) {
                        (true, 3) => format!("swap_bytes({x})"),
                        (false, 2) => format!("ushr(swap_bytes({x}), 32)"),
                        _ => return None,
                    };
                    step.lines = self.set(d, value, true);
                }
                _ => return None,
            }
        } else if w & 0x3FE0_FC00 == 0x1A00_0000 {
            // adc, sbc
            self.condition(0);
            let (x, y) = (self.x(n), self.x(m));
            let y = if w >> 30 & 1 != 0 { format!("(~{y})") } else { y };
            step.lines = self.set(d, format!("{x} + {y} + cf"), wide);
        } else {
            return None;
        }
        Some(())
    }

    fn arm_branch(&mut self, at: u64, w: u32, step: &mut Step) -> Option<()> {
        let target = |bits: u32, shift: u32| at.wrapping_add((sign_extend((w >> shift) as u64, bits) * 4) as u64);
        let (t, n) = (w & 31, w >> 5 & 31);
        if w & 0x7C00_0000 == 0x1400_0000 {
            let to = target(26, 0);
            step.flow = if w >> 31 != 0 { Flow::Call(to) } else { Flow::Goto(to) };
        } else if w & 0xFF00_0010 == 0x5400_0000 {
            let condition = self.condition(w & 15);
            step.flow = Flow::Branch(condition, target(19, 5));
        } else if w & 0x7E00_0000 == 0x3400_0000 {
            let x = low(self.x(t), w >> 31 != 0);
            let test = if w >> 24 & 1 != 0 { "!=" } else { "==" };
            step.flow = Flow::Branch(format!("{x} {test} 0"), target(19, 5));
        } else if w & 0x7E00_0000 == 0x3600_0000 {
            let x = self.x(t);
            let bit = (w >> 31) << 5 | (w >> 19 & 31);
            let test = if w >> 24 & 1 != 0 { "!=" } else { "==" };
            step.flow = Flow::Branch(format!("({x} & {}) {test} 0", number((1u64 << bit) as i64)), target(14, 5));
        } else if w & 0xFE00_0000 == 0xD600_0000 {
            // br, blr, ret and the forms that check a signature first
            step.flow = match w >> 21 & 15 {
                0 | 8 => Flow::Jump(self.x(n)),
                1 | 9 => Flow::CallValue(self.x(n)),
                2 => Flow::Return,
                _ => return None,
            };
        } else if w == 0xD400_0001 {
            if self.image.os != Os::Linux {
                return None;
            }
            let args: Vec<String> = (0..6).map(|i| self.x(i)).collect();
            let (nr, result) = (self.x(8), self.x(0));
            // clone (220) fails on purpose: there are no threads here.
            step.lines.push(format!("{result} = if {nr} == 220 {{ -11 }} else {{ syscall!({nr}, {}) }}", args.join(", ")));
        } else if w & 0xFFE0_001F == 0xD420_0000 {
            step.flow = Flow::Stop;
        } else if w & 0xFFFF_F01F != 0xD503_201F && w & 0xFFFF_F000 != 0xD503_3000 {
            // Anything else here is not a hint or a memory barrier.
            return None;
        }
        Some(())
    }

    fn arm_memory(&mut self, at: u64, w: u32, step: &mut Step) -> Option<()> {
        let (t, n) = (w & 31, w >> 5 & 31);
        let vector = w >> 26 & 1 != 0;
        if w & 0x3A00_0000 == 0x2800_0000 {
            return self.arm_pair(w, step);
        }
        if w & 0x3B00_0000 == 0x1800_0000 {
            // load from an address near this instruction
            let from = self.here(at.wrapping_add((sign_extend((w >> 5) as u64, 19) * 4) as u64));
            let opc = w >> 30;
            match (vector, opc) {
                (false, 0) => step.lines = self.set(t, format!("peek32({from})"), true),
                (false, 1) => step.lines = self.set(t, format!("peek64({from})"), true),
                (false, 2) => step.lines = self.set(t, format!("peek32({from}) << 32 >> 32"), true),
                (true, 0..=2) => step.lines = self.vector_load(t, 4 << opc, &from),
                _ => return None,
            }
            return Some(());
        }
        if w & 0x3F00_0000 == 0x0800_0000 {
            // exclusive and ordered access; with one thread these are plain loads and stores
            if w >> 21 & 1 != 0 {
                return None;
            }
            let bits = 8 << (w >> 30);
            let base = self.xsp(n);
            if w >> 22 & 1 != 0 {
                step.lines = self.set(t, format!("peek{bits}({base})"), true);
            } else {
                let from = self.x(t);
                step.lines.push(format!("poke{bits}({base}, {from})"));
                if w >> 23 & 1 == 0 {
                    step.lines.extend(self.set(w >> 16 & 31, "0".into(), true));
                }
            }
            return Some(());
        }
        if w & 0x3A00_0000 != 0x3800_0000 {
            return None;
        }
        let kind = w >> 22 & 3;
        let log = if vector && kind & 2 != 0 { 4 } else { w >> 30 };
        let bytes = 1i64 << log;
        let base = self.xsp(n);
        let (address, after) = if w & 0x0100_0000 != 0 {
            (plus(&base, (w >> 10 & 0xFFF) as i64 * bytes), None)
        } else if w & 0x0020_0000 != 0 {
            if w >> 10 & 3 != 2 {
                return None;
            }
            let amount = if w >> 12 & 1 != 0 { log } else { 0 };
            let offset = self.extended(w >> 16 & 31, w >> 13 & 7, amount);
            (format!("{base} + {offset}"), None)
        } else {
            let offset = sign_extend((w >> 12 & 0x1FF) as u64, 9);
            match w >> 10 & 3 {
                0 | 2 => (plus(&base, offset), None),
                1 => (base.clone(), Some(plus(&base, offset))),
                _ => {
                    step.lines.push(format!("{base} = {}", plus(&base, offset)));
                    (base.clone(), None)
                }
            }
        };
        let bits = bytes * 8;
        if vector {
            if kind & 1 != 0 {
                step.lines.extend(self.vector_load(t, bytes, &address));
            } else {
                step.lines.extend(self.vector_store(t, bytes, &address));
            }
        } else {
            match kind {
                0 => {
                    let from = self.x(t);
                    step.lines.push(format!("poke{bits}({address}, {from})"));
                }
                1 => step.lines.extend(self.set(t, format!("peek{bits}({address})"), true)),
                // A hint to fetch memory early.
                2 if bits == 64 => {}
                _ => {
                    let value = format!("peek{bits}({address}) << {0} >> {0}", 64 - bits);
                    step.lines.extend(self.set(t, value, kind == 2));
                }
            }
        }
        if let Some(next) = after {
            step.lines.push(format!("{base} = {next}"));
        }
        Some(())
    }

    fn vector_load(&mut self, t: u32, bytes: i64, from: &str) -> Vec<String> {
        let (low_half, high_half) = (self.d(t), self.h(t));
        if bytes == 16 {
            vec![format!("{low_half} = peek64({from})"), format!("{high_half} = peek64({from} + 8)")]
        } else {
            vec![format!("{low_half} = peek{}({from})", bytes * 8), format!("{high_half} = 0")]
        }
    }

    fn vector_store(&mut self, t: u32, bytes: i64, to: &str) -> Vec<String> {
        let low_half = self.d(t);
        if bytes == 16 {
            let high_half = self.h(t);
            vec![format!("poke64({to}, {low_half})"), format!("poke64({to} + 8, {high_half})")]
        } else {
            vec![format!("poke{}({to}, {low_half})", bytes * 8)]
        }
    }

    fn arm_pair(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (t, n, t2) = (w & 31, w >> 5 & 31, w >> 10 & 31);
        let vector = w >> 26 & 1 != 0;
        let (opc, load, mode) = (w >> 30, w >> 22 & 1 != 0, w >> 23 & 3);
        let bytes: i64 = match (vector, opc) {
            (true, 0..=2) => 4 << opc,
            (false, 0 | 1) => 4,
            (false, 2) => 8,
            _ => return None,
        };
        let signed = !vector && opc == 1;
        if signed && !load {
            return None;
        }
        let offset = sign_extend((w >> 15 & 0x7F) as u64, 7) * bytes;
        let base = self.xsp(n);
        if mode == 3 {
            step.lines.push(format!("{base} = {}", plus(&base, offset)));
        }
        let mut address = if mode == 2 || mode == 0 { plus(&base, offset) } else { base.clone() };
        // Loading the first register must not move where the second one is read from.
        if load && !vector && (t == n || t2 == n) && n != 31 {
            let ea = self.name("ea".into());
            step.lines.push(format!("{ea} = {address}"));
            address = ea;
        }
        for (i, r) in [t, t2].into_iter().enumerate() {
            let slot = plus(&address, bytes * i as i64);
            match (vector, load) {
                (true, true) => step.lines.extend(self.vector_load(r, bytes, &slot)),
                (true, false) => step.lines.extend(self.vector_store(r, bytes, &slot)),
                (false, true) => {
                    let value = format!("peek{}({slot})", bytes * 8);
                    let value = if signed { format!("{value} << 32 >> 32") } else { value };
                    step.lines.extend(self.set(r, value, true));
                }
                (false, false) => {
                    let from = self.x(r);
                    step.lines.push(format!("poke{}({slot}, {from})", bytes * 8));
                }
            }
        }
        if mode == 1 {
            step.lines.push(format!("{base} = {}", plus(&base, offset)));
        }
        Some(())
    }

    /// Writes a double or a whole vector register, clearing what is above it.
    fn vector_set(&mut self, d: u32, low_half: String, high_half: String) -> Vec<String> {
        let (to, above) = (self.d(d), self.h(d));
        vec![format!("{to} = {low_half}"), format!("{above} = {high_half}")]
    }

    fn arm_float(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (d, n, m) = (w & 31, w >> 5 & 31, w >> 16 & 31);
        // movi and mvni: a constant in every lane
        if w & 0x9FF8_0400 == 0x0F00_0400 {
            let imm = ((w >> 16 & 7) << 5 | w >> 5 & 31) as u64;
            let (cmode, op, whole) = (w >> 12 & 15, w >> 29 & 1, w >> 30 & 1 != 0);
            let value = match (cmode, op) {
                (14, 0) => imm * 0x0101_0101_0101_0101,
                (14, 1) => (0..8).map(|i| if imm >> i & 1 != 0 { 0xFFu64 << (8 * i) } else { 0 }).sum(),
                (0 | 2 | 4 | 6, _) => (imm << (cmode * 4)) * 0x1_0000_0001,
                (8 | 10, _) => (imm << ((cmode - 8) * 4)) * 0x0001_0001_0001_0001,
                _ => return None,
            };
            let value = if op == 1 && cmode != 14 { !value } else { value };
            let high = if whole { value } else { 0 };
            step.lines = self.vector_set(d, number(value as i64), number(high as i64));
            return Some(());
        }
        // dup: one register into both halves
        if w & 0xFFFF_FC00 == 0x4E08_0C00 {
            let x = self.x(n);
            step.lines = self.vector_set(d, x.clone(), x);
            return Some(());
        }
        // fmov of a constant, which is a sign, a small exponent and four bits of fraction
        if w & 0xFFE0_1FE0 == 0x1E60_1000 {
            let imm = (w >> 13 & 0xFF) as u64;
            let exponent = if imm >> 6 & 1 != 0 { 0x3FC } else { 0x400 } | (imm >> 4 & 3);
            let value = (imm >> 7) << 63 | exponent << 52 | (imm & 15) << 48;
            step.lines = self.vector_set(d, number(value as i64), "0".into());
            return Some(());
        }
        let two = match w & 0xFFE0_FC00 {
            0x1E60_2800 => Some("+"),
            0x1E60_3800 => Some("-"),
            0x1E60_0800 => Some("*"),
            0x1E60_1800 => Some("/"),
            _ => None,
        };
        if let Some(op) = two {
            let (x, y) = (self.d(n), self.d(m));
            step.lines = self.vector_set(d, float_op(&x, op, &y), "0".into());
            return Some(());
        }
        if w & 0xFFE0_FC17 == 0x1E60_2000 {
            // fcmp, against a register or zero
            self.condition(0);
            let x = self.d(n);
            let y = if w >> 3 & 1 != 0 { "0".into() } else { self.d(m) };
            let (a, b) = (format!("frombits({x})"), format!("frombits({y})"));
            let unordered = format!("{a} != {a} or {b} != {b}");
            step.lines = vec![
                format!("nf = {}", choose(&format!("{a} < {b}"))),
                format!("zf = {}", choose(&format!("{a} == {b}"))),
                format!("cf = if {a} < {b} {{ 0 }} else {{ 1 }}"),
                format!("vf = {}", choose(&unordered)),
            ];
            return Some(());
        }
        if w & 0xFFE0_0C00 == 0x1E60_0C00 {
            let condition = self.condition(w >> 12 & 15);
            let (x, y) = (self.d(n), self.d(m));
            step.lines = self.vector_set(d, format!("if {condition} {{ {x} }} else {{ {y} }}"), "0".into());
            return Some(());
        }
        match w & 0xFFFF_FC00 {
            0x9E67_0000 => {
                let x = self.x(n);
                step.lines = self.vector_set(d, x, "0".into());
            }
            0x9E66_0000 => {
                let x = self.d(n);
                step.lines = self.set(d, x, true);
            }
            0x9E62_0000 => {
                let x = self.x(n);
                step.lines = self.vector_set(d, format!("bits(float({x}))"), "0".into());
            }
            0x5EE1_B800 => {
                let x = self.d(n);
                step.lines = self.vector_set(d, format!("int(frombits({x}))"), "0".into());
            }
            0x5E61_D800 => {
                let x = self.d(n);
                step.lines = self.vector_set(d, format!("bits(float({x}))"), "0".into());
            }
            0x1E62_0000 => {
                let x = self.x(n);
                step.lines = self.vector_set(d, format!("bits(float({x} << 32 >> 32))"), "0".into());
            }
            0x9E78_0000 => {
                let x = self.d(n);
                step.lines = self.set(d, format!("int(frombits({x}))"), true);
            }
            code => {
                let x = self.d(n);
                let value = match code {
                    0x1E60_4000 => x,
                    0x1E61_4000 => format!("bits(-frombits({x}))"),
                    0x1E60_C000 => format!("bits(abs(frombits({x})))"),
                    0x1E61_C000 => format!("bits(sqrt(frombits({x})))"),
                    0x1E65_4000 => format!("bits(floor(frombits({x})))"),
                    _ => return self.arm_vector(w, step),
                };
                step.lines = self.vector_set(d, value, "0".into());
            }
        }
        Some(())
    }
}
