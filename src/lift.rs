//! Translates machine code to BackTape: registers become variables, jumps become values of `pc`,
//! memory stays memory. Only code that can actually be reached is read, and anything without an
//! exact translation stops the whole job, because the result has to behave like the original.

use crate::image::{Arch, Image, Os};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

const MAX_INSTRUCTIONS: usize = 200_000;
const STACK: u64 = 64 << 20;

/// OS calls that report failure or nothing here, so the program takes its own fallback:
/// there are no threads to start and no GPU.
const STUBS: &[(&str, i64)] = &[
    ("_pthread_create", 1),
    ("_pthread_join", 0),
    ("_pthread_attr_init", 0),
    ("_pthread_attr_setstacksize", 0),
    ("_MTLCreateSystemDefaultDevice", 0),
    ("_CGMainDisplayID", 0),
    ("_objc_getClass", 0),
    ("_sel_registerName", 0),
    ("_objc_msgSend", 0),
    ("CreateThread", 0),
];

enum Flow {
    Next,
    Goto(u64),
    Branch(String, u64),
    Call(u64),
    CallValue(String),
    Return,
    Jump(String),
    Stop,
}

struct Step {
    len: u64,
    lines: Vec<String>,
    flow: Flow,
    /// Code whose address the instruction takes.
    refers: Option<u64>,
}

/// What the processor's condition flags currently mean.
#[derive(Clone, Copy, PartialEq)]
enum Flags {
    /// Not known, so nothing may read them.
    Unknown,
    /// As if `ca - cb` had just been computed.
    Int,
    /// An arm64 logical operation: like comparing with 0, except that carry is clear.
    Logical,
    /// An x86 addition or shift: only "zero" and "negative" are meaningful against 0.
    ZeroSign,
    Float,
}

struct Lifter<'a> {
    image: &'a Image,
    base: u64,
    /// Registers that need declaring.
    used: BTreeSet<String>,
    flags: Flags,
    /// First pass, which only looks for the code; conditions are not written yet.
    scanning: bool,
}

fn number(v: i64) -> String {
    match v {
        -4096..=4096 => v.to_string(),
        i64::MIN => "0x8000000000000000".into(),
        v if v < 0 => format!("-{:#x}", -v),
        v => format!("{v:#x}"),
    }
}

fn plus(base: &str, offset: i64) -> String {
    match offset {
        0 => base.to_string(),
        o if o < 0 => format!("{base} - {}", number(o.saturating_neg())),
        o => format!("{base} + {}", number(o)),
    }
}

fn choose(condition: &str) -> String {
    format!("if {condition} {{ 1 }} else {{ 0 }}")
}

fn sign_extend(v: u64, bits: u32) -> i64 {
    ((v << (64 - bits)) as i64) >> (64 - bits)
}

fn float_op(a: &str, op: &str, b: &str) -> String {
    format!("bits(frombits({a}) {op} frombits({b}))")
}

fn float_test(op: &str) -> String {
    format!("frombits(ca) {op} frombits(cb)")
}

impl Lifter<'_> {
    fn name(&mut self, name: String) -> String {
        if name != "sp" {
            self.used.insert(name.clone());
        }
        name
    }

    /// The address in the translated program of an address in the original.
    fn here(&self, addr: u64) -> String {
        plus("mem", addr.wrapping_sub(self.base) as i64)
    }

    fn compare(&mut self, a: &str, b: &str, float: bool) -> Vec<String> {
        self.flags = if float { Flags::Float } else { Flags::Int };
        let (ca, cb) = (self.name("ca".into()), self.name("cb".into()));
        vec![format!("{ca} = {a}"), format!("{cb} = {b}")]
    }

    // ---- arm64 ----

    /// Register `n`, where 31 is the zero register.
    fn x(&mut self, n: u32) -> String {
        if n == 31 { "0".into() } else { self.name(format!("x{n}")) }
    }

    /// Register `n`, where 31 is the stack pointer.
    fn xsp(&mut self, n: u32) -> String {
        if n == 31 { "sp".into() } else { self.name(format!("x{n}")) }
    }

    fn d(&mut self, n: u32) -> String {
        self.name(format!("d{n}"))
    }

    fn set(&mut self, n: u32, value: String) -> Vec<String> {
        if n == 31 { Vec::new() } else { vec![format!("{} = {value}", self.x(n))] }
    }

    fn arm_condition(&self, code: u32) -> Option<String> {
        let int = [
            "ca == cb", "ca != cb", "not ult(ca, cb)", "ult(ca, cb)", "ca - cb < 0", "ca - cb >= 0", "", "",
            "not ule(ca, cb)", "ule(ca, cb)", "ca >= cb", "ca < cb", "ca > cb", "ca <= cb",
        ];
        if self.scanning {
            return Some(String::new());
        }
        match self.flags {
            Flags::Unknown | Flags::ZeroSign => return None,
            Flags::Logical if matches!(code, 2 | 3 | 8 | 9) => return None,
            Flags::Int | Flags::Logical => {
                return int.get(code as usize).filter(|c| !c.is_empty()).map(|c| c.to_string());
            }
            Flags::Float => {}
        }
        Some(match code {
            0 => float_test("=="),
            1 => float_test("!="),
            4 => float_test("<"),
            5 => format!("not ({})", float_test("<")),
            8 => format!("not ({})", float_test("<=")),
            9 => float_test("<="),
            10 => float_test(">="),
            11 => format!("not ({})", float_test(">=")),
            12 => float_test(">"),
            13 => format!("not ({})", float_test(">")),
            _ => return None,
        })
    }

    fn arm(&mut self, at: u64) -> Option<Step> {
        let w = u32::from_le_bytes(self.image.code(at)?.get(..4)?.try_into().unwrap());
        let (d, n, m, a) = (w & 31, w >> 5 & 31, w >> 16 & 31, w >> 10 & 31);
        let mut step = Step { len: 4, lines: Vec::new(), flow: Flow::Next, refers: None };
        let target = |bits: u32, shift: u32| at.wrapping_add((sign_extend((w >> shift) as u64, bits) * 4) as u64);

        // Moves of constants.
        if matches!(w & 0x7F80_0000, 0x5280_0000 | 0x1280_0000 | 0x7280_0000) {
            let wide = w >> 31 != 0;
            let shift = (w >> 21 & 3) * 16;
            let value = ((w >> 5 & 0xFFFF) as u64) << shift;
            let value = match w >> 29 & 3 {
                // movn
                0 => number(if wide { !value as i64 } else { !value as u32 as i64 }),
                2 => number(value as i64),
                // movk keeps the rest of the register
                _ => {
                    let old = self.x(d);
                    let keep = !(0xFFFFu64 << shift) & if wide { u64::MAX } else { 0xFFFF_FFFF };
                    format!("{old} & {} | {}", number(keep as i64), number(value as i64))
                }
            };
            step.lines = self.set(d, value);
        } else if matches!(w & 0xFF80_0000, 0x9100_0000 | 0xD100_0000 | 0xB100_0000 | 0xF100_0000) {
            let imm = ((w >> 10 & 0xFFF) as i64) << (12 * (w >> 22 & 1));
            let subtract = w >> 30 & 1 != 0;
            let flags = w >> 29 & 1 != 0;
            let left = self.xsp(n);
            let value = plus(&left, if subtract { -imm } else { imm });
            if flags && !subtract && imm == 0 {
                return None;
            }
            if flags {
                step.lines = self.compare(&left, &number(if subtract { imm } else { -imm }), false);
                step.lines.extend(self.set(d, value));
            } else {
                let to = self.xsp(d);
                step.lines.push(format!("{to} = {value}"));
            }
        } else if w & 0xFFE0_0000 == 0x8B20_0000 && w >> 10 & 63 == 0b011000 {
            let (to, left, right) = (self.xsp(d), self.xsp(n), self.x(m));
            step.lines.push(format!("{to} = {left} + {right}"));
        } else if matches!(w & 0x1F00_0000, 0x0A00_0000 | 0x0B00_0000) && w >> 31 != 0 {
            // add, sub and the logical group, second operand optionally shifted
            let logical = w & 0x0100_0000 == 0;
            let negate = w >> 21 & 1 != 0;
            if !logical && negate {
                return None;
            }
            let amount = w >> 10 & 63;
            let (left, mut right) = (self.x(n), self.x(m));
            if amount != 0 {
                right = match w >> 22 & 3 {
                    0 => format!("({right} << {amount})"),
                    1 => format!("ushr({right}, {amount})"),
                    2 => format!("({right} >> {amount})"),
                    _ => return None,
                };
            }
            if logical && negate {
                right = format!("~{right}");
            }
            let op = w >> 29 & 3;
            let value = match (logical, op) {
                (true, 0 | 3) => format!("{left} & {right}"),
                (true, 1) if n == 31 => right.clone(),
                (true, 1) => format!("{left} | {right}"),
                (true, _) => format!("{left} ^ {right}"),
                (false, 0 | 1) => format!("{left} + {right}"),
                (false, _) => format!("{left} - {right}"),
            };
            if !logical && op & 1 != 0 {
                // adds with a register has no exact form as a comparison.
                if op >> 1 == 0 {
                    return None;
                }
                step.lines = self.compare(&left, &right, false);
            } else if logical && op == 3 {
                step.lines = self.compare(&value, "0", false);
                self.flags = Flags::Logical;
            }
            step.lines.extend(self.set(d, value));
        } else if matches!(w & 0xFFC0_0000, 0xD340_0000 | 0x9340_0000) {
            let (r, s) = (w >> 16 & 63, w >> 10 & 63);
            let signed = w & 0xFFC0_0000 == 0x9340_0000;
            let x = self.x(n);
            let value = match (signed, r, s) {
                (true, _, 63) => format!("{x} >> {r}"),
                (false, _, 63) => format!("ushr({x}, {r})"),
                (false, _, _) if s + 1 == r => format!("{x} << {}", 63 - s),
                _ => return None,
            };
            step.lines = self.set(d, value);
        } else if w & 0xFFE0_0000 == 0x9AC0_0000 {
            let (x, y) = (self.x(n), self.x(m));
            let value = match a {
                2 => format!("if {y} == 0 {{ 0 }} else {{ udiv({x}, {y}) }}"),
                3 => format!("if {y} == 0 {{ 0 }} else {{ {x} / {y} }}"),
                8 => format!("{x} << {y}"),
                9 => format!("ushr({x}, {y})"),
                10 => format!("{x} >> {y}"),
                _ => return None,
            };
            step.lines = self.set(d, value);
        } else if w & 0xFF00_0000 == 0x9B00_0000 {
            let (x, y) = (self.x(n), self.x(m));
            let extra = w >> 10 & 31;
            let subtract = w >> 15 & 1 != 0;
            let value = match w >> 21 & 7 {
                0 if extra == 31 && !subtract => format!("{x} * {y}"),
                0 => {
                    let z = self.x(extra);
                    format!("{z} {} {x} * {y}", if subtract { "-" } else { "+" })
                }
                2 => format!("mulh({x}, {y})"),
                6 => format!("umulh({x}, {y})"),
                _ => return None,
            };
            step.lines = self.set(d, value);
        } else if w & 0xFFE0_0C00 == 0x9A80_0400 {
            let condition = self.arm_condition(w >> 12 & 15)?;
            let (x, y) = (self.x(n), self.x(m));
            let value = if n == 31 && m == 31 {
                format!("if {condition} {{ 0 }} else {{ 1 }}")
            } else {
                format!("if {condition} {{ {x} }} else {{ {y} + 1 }}")
            };
            step.lines = self.set(d, value);
        } else if w & 0x1F00_0000 == 0x1000_0000 {
            let imm = sign_extend(((w >> 5 & 0x7FFFF) << 2 | w >> 29 & 3) as u64, 21);
            let to = if w >> 31 != 0 {
                (at & !0xFFF).wrapping_add((imm << 12) as u64)
            } else {
                let t = at.wrapping_add(imm as u64);
                step.refers = Some(t);
                t
            };
            step.lines = self.set(d, self.here(to));
        } else if w & 0x3A00_0000 == 0x2800_0000 {
            self.arm_pair(w, &mut step)?;
        } else if w & 0x3B00_0000 == 0x3900_0000 || w & 0x3B20_0000 == 0x3800_0000 {
            self.arm_single(w, &mut step)?;
        } else if w & 0x7C00_0000 == 0x1400_0000 {
            let t = target(26, 0);
            step.flow = if w >> 31 != 0 { Flow::Call(t) } else { Flow::Goto(t) };
        } else if w & 0xFF00_0010 == 0x5400_0000 {
            step.flow = Flow::Branch(self.arm_condition(w & 15)?, target(19, 5));
        } else if w & 0x7E00_0000 == 0x3400_0000 {
            let x = self.x(d);
            let x = if w >> 31 != 0 { x } else { format!("{x} & 0xffffffff") };
            let test = if w >> 24 & 1 != 0 { "!=" } else { "==" };
            step.flow = Flow::Branch(format!("{x} {test} 0"), target(19, 5));
        } else if w & 0xFF9F_FC1F == 0xD61F_0000 {
            let x = self.x(n);
            step.flow = match w >> 21 & 3 {
                0 => Flow::Jump(x),
                1 => Flow::CallValue(x),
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
        } else if w == 0xD503_201F {
            // nop
        } else {
            self.arm_float(w, &mut step)?;
        }
        Some(step)
    }

    fn arm_pair(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (t, n, t2) = (w & 31, w >> 5 & 31, w >> 10 & 31);
        let float = w >> 26 & 1 != 0;
        if w >> 30 != if float { 1 } else { 2 } {
            return None;
        }
        let mode = w >> 23 & 7;
        let offset = sign_extend((w >> 15 & 0x7F) as u64, 7) * 8;
        let base = self.xsp(n);
        let address = match mode {
            1 => base.clone(),
            2 | 3 => plus(&base, offset),
            _ => return None,
        };
        if mode == 3 {
            step.lines.push(format!("{base} = {address}"));
        }
        let at = if mode == 3 { base.clone() } else { address };
        for (i, r) in [t, t2].into_iter().enumerate() {
            let slot = plus(&at, 8 * i as i64);
            if w >> 22 & 1 != 0 {
                let to = if float { self.d(r) } else { self.x(r) };
                step.lines.push(format!("{to} = peek64({slot})"));
            } else {
                let from = if float { self.d(r) } else { self.x(r) };
                step.lines.push(format!("poke64({slot}, {from})"));
            }
        }
        if mode == 1 {
            step.lines.push(format!("{base} = {}", plus(&base, offset)));
        }
        Some(())
    }

    fn arm_single(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (t, n) = (w & 31, w >> 5 & 31);
        let size = 1i64 << (w >> 30);
        let float = w >> 26 & 1 != 0;
        let kind = w >> 22 & 3;
        if float && (size != 8 || kind > 1) {
            return None;
        }
        let base = self.xsp(n);
        let (address, after) = if w & 0x0100_0000 != 0 {
            (plus(&base, (w >> 10 & 0xFFF) as i64 * size), None)
        } else {
            let offset = sign_extend((w >> 12 & 0x1FF) as u64, 9);
            match w >> 10 & 3 {
                0 => (plus(&base, offset), None),
                1 => (base.clone(), Some(plus(&base, offset))),
                3 => {
                    step.lines.push(format!("{base} = {}", plus(&base, offset)));
                    (base.clone(), None)
                }
                _ => return None,
            }
        };
        let bits = size * 8;
        match kind {
            0 => {
                let from = if float { self.d(t) } else { self.x(t) };
                step.lines.push(format!("poke{bits}({address}, {from})"));
            }
            1 if float => {
                let to = self.d(t);
                step.lines.push(format!("{to} = peek64({address})"));
            }
            1 => step.lines.extend(self.set(t, format!("peek{bits}({address})"))),
            2 if size < 8 => {
                step.lines.extend(self.set(t, format!("peek{bits}({address}) << {0} >> {0}", 64 - bits)))
            }
            _ => return None,
        }
        if let Some(next) = after {
            step.lines.push(format!("{base} = {next}"));
        }
        Some(())
    }

    fn arm_float(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (d, n, m) = (w & 31, w >> 5 & 31, w >> 16 & 31);
        let two = match w & 0xFFE0_FC00 {
            0x1E60_2800 => Some("+"),
            0x1E60_3800 => Some("-"),
            0x1E60_0800 => Some("*"),
            0x1E60_1800 => Some("/"),
            _ => None,
        };
        if let Some(op) = two {
            let (x, y, to) = (self.d(n), self.d(m), self.d(d));
            step.lines.push(format!("{to} = {}", float_op(&x, op, &y)));
            return Some(());
        }
        if w & 0xFFE0_FC1F == 0x1E60_2000 {
            let (x, y) = (self.d(n), self.d(m));
            step.lines = self.compare(&x, &y, true);
            return Some(());
        }
        match w & 0xFFFF_FC00 {
            0x9E67_0000 => {
                let (x, to) = (self.x(n), self.d(d));
                step.lines.push(format!("{to} = {x}"));
            }
            0x9E66_0000 => {
                let x = self.d(n);
                step.lines = self.set(d, x);
            }
            0x9E62_0000 => {
                let (x, to) = (self.x(n), self.d(d));
                step.lines.push(format!("{to} = bits(float({x}))"));
            }
            0x9E78_0000 => {
                let x = self.d(n);
                step.lines = self.set(d, format!("int(frombits({x}))"));
            }
            code => {
                let (x, to) = (self.d(n), self.d(d));
                let value = match code {
                    0x1E60_4000 => x,
                    0x1E61_4000 => format!("bits(-frombits({x}))"),
                    0x1E60_C000 => format!("bits(abs(frombits({x})))"),
                    0x1E61_C000 => format!("bits(sqrt(frombits({x})))"),
                    0x1E65_4000 => format!("bits(floor(frombits({x})))"),
                    _ => return None,
                };
                step.lines.push(format!("{to} = {value}"));
            }
        }
        Some(())
    }

    // ---- x86-64 ----

    fn r(&mut self, n: u8) -> String {
        const NAMES: [&str; 16] =
            ["rax", "rcx", "rdx", "rbx", "sp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"];
        self.name(NAMES[n as usize & 15].into())
    }

    fn xmm(&mut self, n: u8) -> String {
        self.name(format!("xmm{n}"))
    }

    fn x86_condition(&self, code: u8) -> Option<String> {
        if self.scanning {
            return Some(String::new());
        }
        match self.flags {
            Flags::Unknown | Flags::Logical => return None,
            Flags::ZeroSign if !matches!(code, 4 | 5 | 8 | 9) => return None,
            _ => {}
        }
        if self.flags != Flags::Float {
            let c = match code {
                2 => "ult(ca, cb)",
                3 => "not ult(ca, cb)",
                4 => "ca == cb",
                5 => "ca != cb",
                6 => "ule(ca, cb)",
                7 => "not ule(ca, cb)",
                8 => "ca - cb < 0",
                9 => "ca - cb >= 0",
                12 => "ca < cb",
                13 => "ca >= cb",
                14 => "ca <= cb",
                15 => "ca > cb",
                _ => return None,
            };
            return Some(c.into());
        }
        let unordered = "frombits(ca) != frombits(ca) or frombits(cb) != frombits(cb)";
        Some(match code {
            2 => format!("not ({})", float_test(">=")),
            3 => float_test(">="),
            4 => float_test("=="),
            5 => float_test("!="),
            6 => format!("not ({})", float_test(">")),
            7 => float_test(">"),
            10 => unordered.into(),
            11 => format!("not ({unordered})"),
            _ => return None,
        })
    }

    fn x86(&mut self, at: u64) -> Option<Step> {
        let code = self.image.code(at)?;
        let mut c = Cursor { code, pos: 0 };
        let mut prefix = 0;
        let mut byte = c.byte()?;
        while matches!(byte, 0x66 | 0xF2 | 0xF3) {
            prefix = byte;
            byte = c.byte()?;
        }
        let mut rex = 0;
        if byte & 0xF0 == 0x40 {
            rex = byte;
            byte = c.byte()?;
        }
        let wide = rex & 8 != 0;
        let two = byte == 0x0F;
        if two {
            byte = c.byte()?;
        }
        let mut step = Step { len: 0, lines: Vec::new(), flow: Flow::Next, refers: None };
        // 16-bit forms keep the rest of the register; only the ones below handle that.
        if prefix == 0x66 && !two && !matches!(byte, 0x89 | 0x8B | 0x90) {
            return None;
        }
        // Without a REX byte, byte registers 4 to 7 are ah, ch, dh and bh.
        let high_byte = |r: u8| rex == 0 && (4..8).contains(&r);
        // The result the next instruction's flags come from.
        let mut flags_from = None;

        match (two, byte) {
            (false, 0x88 | 0x89 | 0x8B | 0x8D) => {
                let o = c.modrm(rex)?;
                let next = at + c.pos as u64;
                let reg = self.r(o.reg);
                let size = match byte {
                    0x88 => 8,
                    _ if wide => 64,
                    _ if prefix == 0x66 => 16,
                    _ => 32,
                };
                match (byte, o.rm) {
                    (0x8D, Rm::Reg(_)) => return None,
                    (0x88, _) if high_byte(o.reg) => return None,
                    (0x8D, m) => {
                        if let Rm::Rip(disp) = m {
                            let t = next.wrapping_add(disp as u64);
                            if self.looks_like_function(t) {
                                step.refers = Some(t);
                            }
                        }
                        let address = self.address(m, next);
                        let value = if wide { address } else { format!("{address} & 0xffffffff") };
                        step.lines.push(format!("{reg} = {value}"));
                    }
                    (0x8B | 0x89, Rm::Reg(_)) if prefix == 0x66 => return None,
                    (0x8B, Rm::Reg(s)) => {
                        let s = self.r(s);
                        let value = if wide { s } else { format!("{s} & 0xffffffff") };
                        step.lines.push(format!("{reg} = {value}"));
                    }
                    (0x8B, m) => {
                        let address = self.address(m, next);
                        step.lines.push(format!("{reg} = peek{size}({address})"));
                    }
                    (_, Rm::Reg(to)) => {
                        let to = self.r(to);
                        if size == 8 {
                            return None;
                        }
                        let value = if wide { reg } else { format!("{reg} & 0xffffffff") };
                        step.lines.push(format!("{to} = {value}"));
                    }
                    (_, m) => {
                        let address = self.address(m, next);
                        step.lines.push(format!("poke{size}({address}, {reg})"));
                    }
                }
            }
            (false, 0x01 | 0x09 | 0x21 | 0x29 | 0x31 | 0x39 | 0x03 | 0x0B | 0x23 | 0x2B | 0x33 | 0x3B) => {
                let o = c.modrm(rex)?;
                let next = at + c.pos as u64;
                let to_reg = byte & 2 != 0;
                let op = byte >> 3;
                let reg = self.r(o.reg);
                let other = match o.rm {
                    Rm::Reg(n) => self.r(n),
                    m => format!("peek64({})", self.address(m, next)),
                };
                let (to, from) = if to_reg { (reg, other) } else { (other, reg) };
                if !wide {
                    // The only 32-bit form used: zeroing a register.
                    if op != 6 || to != from {
                        return None;
                    }
                    step.lines.push(format!("{to} = 0"));
                } else if op == 7 {
                    step.lines = self.compare(&to, &from, false);
                } else if to.starts_with("peek") {
                    return None;
                } else {
                    let sym = ["+", "|", "", "", "&", "-", "^"][op as usize];
                    self.flags = Flags::Unknown;
                    // A subtraction sets the flags of the comparison, from the values before it.
                    if op == 5 && flags_are_read(code, c.pos) {
                        step.lines = self.compare(&to, &from, false);
                    } else {
                        flags_from = Some((to.clone(), if op == 0 { Flags::ZeroSign } else { Flags::Int }));
                    }
                    step.lines.push(format!("{to} = {to} {sym} {from}"));
                }
            }
            (false, 0x08 | 0x20) => {
                // or al, cl / and al, cl
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                if high_byte(n) || high_byte(o.reg) {
                    return None;
                }
                let (to, from) = (self.r(n), self.r(o.reg));
                let value = if byte == 8 { format!("{to} | {from} & 0xff") } else { format!("{to} & ({from} | -256)") };
                step.lines.push(format!("{to} = {value}"));
                self.flags = Flags::Unknown;
            }
            (false, 0x85) => {
                let o = c.modrm(rex)?;
                // `test [rsp], rax` only touches a stack page.
                self.flags = Flags::Unknown;
                if let Rm::Reg(n) = o.rm {
                    let (x, y) = (self.r(n), self.r(o.reg));
                    let mut value = if x == y { x } else { format!("({x} & {y})") };
                    if !wide {
                        // Moves bit 31 to the sign, so zero and negative read the same.
                        value = format!("{value} << 32");
                    }
                    step.lines = self.compare(&value, "0", false);
                }
            }
            (false, 0x81 | 0x83 | 0xC1 | 0xD3 | 0xC7) => {
                let o = c.modrm(rex)?;
                let imm = match byte {
                    0x81 | 0xC7 => Some(c.int()? as i64),
                    0x83 | 0xC1 => Some(c.byte()? as i8 as i64),
                    _ => None,
                };
                let next = at + c.pos as u64;
                let ext = o.reg & 7;
                let to = match o.rm {
                    Rm::Reg(n) => self.r(n),
                    m if byte == 0xC7 && ext == 0 => {
                        let address = self.address(m, next);
                        let size = if wide { 64 } else { 32 };
                        step.lines.push(format!("poke{size}({address}, {})", number(imm?)));
                        step.len = c.pos as u64;
                        return Some(step);
                    }
                    _ => return None,
                };
                if !wide {
                    return None;
                }
                match byte {
                    0xC7 if ext == 0 => step.lines.push(format!("{to} = {}", number(imm?))),
                    0x81 | 0x83 => {
                        let v = number(imm?);
                        if ext == 7 {
                            step.lines = self.compare(&to, &v, false);
                        } else {
                            let sym = ["+", "|", "", "", "&", "-", "^"][ext as usize];
                            if sym.is_empty() {
                                return None;
                            }
                            self.flags = Flags::Unknown;
                            if ext == 5 && flags_are_read(code, c.pos) {
                                step.lines = self.compare(&to, &v, false);
                            } else {
                                flags_from = Some((to.clone(), if ext == 0 { Flags::ZeroSign } else { Flags::Int }));
                            }
                            step.lines.push(format!("{to} = {to} {sym} {v}"));
                        }
                    }
                    _ => {
                        let by = match imm {
                            Some(v) => (v & 63).to_string(),
                            None => self.r(1),
                        };
                        let value = match ext {
                            4 => format!("{to} << {by}"),
                            5 => format!("ushr({to}, {by})"),
                            7 => format!("{to} >> {by}"),
                            _ => return None,
                        };
                        step.lines.push(format!("{to} = {value}"));
                        self.flags = Flags::Unknown;
                        // Shifting by zero leaves the flags alone, so only a known count says anything.
                        if imm.is_some_and(|v| v & 63 != 0) {
                            flags_from = Some((to, Flags::ZeroSign));
                        }
                    }
                }
            }
            (false, 0xB8..=0xBF) => {
                let to = self.r((byte & 7) | (rex & 1) << 3);
                let value = if wide { c.long()? } else { c.int()? as u32 as i64 };
                step.lines.push(format!("{to} = {}", number(value)));
            }
            (false, 0xF7) => {
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                let x = self.r(n);
                let ext = o.reg & 7;
                if !wide {
                    return None;
                }
                if ext != 2 {
                    self.flags = Flags::Unknown;
                }
                if ext == 2 || ext == 3 {
                    step.lines.push(format!("{x} = {}{x}", if ext == 2 { "~" } else { "-" }));
                } else {
                    let (ax, dx) = (self.r(0), self.r(2));
                    let t = self.name("wide".into());
                    step.lines.push(format!("{t} = {ax}"));
                    let (low, high) = match ext {
                        4 => (format!("{t} * {x}"), format!("umulh({t}, {x})")),
                        5 => (format!("{t} * {x}"), format!("mulh({t}, {x})")),
                        6 => (format!("udiv({t}, {x})"), format!("urem({t}, {x})")),
                        7 => (format!("{t} / {x}"), format!("{t} % {x}")),
                        _ => return None,
                    };
                    step.lines.push(format!("{ax} = {low}"));
                    step.lines.push(format!("{dx} = {high}"));
                }
            }
            (true, 0xAF) | (false, 0x69 | 0x6B) => {
                let o = c.modrm(rex)?;
                let imm = match byte {
                    0x69 => Some(c.int()? as i64),
                    0x6B => Some(c.byte()? as i8 as i64),
                    _ => None,
                };
                let next = at + c.pos as u64;
                let to = self.r(o.reg);
                let other = match o.rm {
                    Rm::Reg(n) => self.r(n),
                    m => format!("peek64({})", self.address(m, next)),
                };
                if !wide {
                    return None;
                }
                self.flags = Flags::Unknown;
                let value = imm.map_or_else(|| format!("{to} * {other}"), |v| format!("{other} * {}", number(v)));
                step.lines.push(format!("{to} = {value}"));
            }
            (false, 0x50..=0x57) => {
                let x = self.r((byte & 7) | (rex & 1) << 3);
                push(&mut step.lines, &x);
            }
            (false, 0x58..=0x5F) => {
                let x = self.r((byte & 7) | (rex & 1) << 3);
                pop(&mut step.lines, &x);
            }
            (false, 0x6A) => push(&mut step.lines, &number(c.byte()? as i8 as i64)),
            (false, 0x68) => push(&mut step.lines, &number(c.int()? as i64)),
            (false, 0xFF | 0x8F) => {
                let o = c.modrm(rex)?;
                let next = at + c.pos as u64;
                let value = match o.rm {
                    Rm::Reg(n) => self.r(n),
                    m => format!("peek64({})", self.address(m, next)),
                };
                match (byte, o.reg & 7) {
                    (0xFF, 2) => step.flow = Flow::CallValue(value),
                    (0xFF, 4) => step.flow = Flow::Jump(value),
                    (0xFF, 6) => push(&mut step.lines, &value),
                    (0x8F, 0) => {
                        let Rm::Reg(_) = o.rm else {
                            let address = self.address(o.rm, next);
                            step.lines.push(format!("poke64({address}, peek64(sp))"));
                            step.lines.push("sp = sp + 8".into());
                            step.len = c.pos as u64;
                            return Some(step);
                        };
                        pop(&mut step.lines, &value);
                    }
                    _ => return None,
                }
            }
            (false, 0xE8 | 0xE9) => {
                let disp = c.int()?;
                let t = (at + c.pos as u64).wrapping_add(disp as u64);
                step.flow = if byte == 0xE8 { Flow::Call(t) } else { Flow::Goto(t) };
            }
            (false, 0xEB) => {
                let disp = c.byte()? as i8;
                step.flow = Flow::Goto((at + c.pos as u64).wrapping_add(disp as u64));
            }
            (false, 0x70..=0x7F) | (true, 0x80..=0x8F) => {
                let disp = if two { c.int()? as i64 } else { c.byte()? as i8 as i64 };
                let t = (at + c.pos as u64).wrapping_add(disp as u64);
                step.flow = Flow::Branch(self.x86_condition(byte & 15)?, t);
            }
            (true, 0x90..=0x9F) => {
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                if high_byte(n) {
                    return None;
                }
                let condition = self.x86_condition(byte & 15)?;
                let to = self.r(n);
                // setcc writes one byte and keeps the rest.
                step.lines.push(format!("{to} = {to} & -256 | {}", choose(&condition)));
            }
            (true, 0xB6 | 0xB7) => {
                let o = c.modrm(rex)?;
                let next = at + c.pos as u64;
                let to = self.r(o.reg);
                let size = if byte == 0xB6 { 8 } else { 16 };
                let value = match o.rm {
                    Rm::Reg(n) if size == 8 && high_byte(n) => return None,
                    Rm::Reg(n) => format!("{} & {:#x}", self.r(n), (1u32 << size) - 1),
                    m => format!("peek{size}({})", self.address(m, next)),
                };
                step.lines.push(format!("{to} = {value}"));
            }
            (true, 0xBA) => {
                let o = c.modrm(rex)?;
                let bit = c.byte()?;
                let Rm::Reg(n) = o.rm else { return None };
                let x = self.r(n);
                let mask = 1u64 << (bit & 63);
                self.flags = Flags::Unknown;
                if !wide {
                    return None;
                }
                match o.reg & 7 {
                    6 => step.lines.push(format!("{x} = {x} & {}", number(!mask as i64))),
                    7 => step.lines.push(format!("{x} = {x} ^ {}", number(mask as i64))),
                    _ => return None,
                }
            }
            (false, 0xC3) => step.flow = Flow::Return,
            (false, 0x99) if wide => {
                let (ax, dx) = (self.r(0), self.r(2));
                step.lines.push(format!("{dx} = {ax} >> 63"));
            }
            (false, 0x90) if rex & 1 == 0 => {}
            (true, 0x1F) => drop(c.modrm(rex)?),
            (false, 0xCC) | (true, 0x0B) => step.flow = Flow::Stop,
            (true, 0x05) => {
                if self.image.os != Os::Linux {
                    return None;
                }
                let args: Vec<String> = [7, 6, 2, 10, 8, 9].into_iter().map(|n| self.r(n)).collect();
                let ax = self.r(0);
                // clone (56) fails on purpose: there are no threads here.
                step.lines.push(format!("{ax} = if {ax} == 56 {{ -11 }} else {{ syscall!({ax}, {}) }}", args.join(", ")));
            }
            (true, 0x6E | 0x7E) if prefix == 0x66 && wide => {
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                let (x, r) = (self.xmm(o.reg), self.r(n));
                step.lines.push(if byte == 0x6E { format!("{x} = {r}") } else { format!("{r} = {x}") });
            }
            (true, 0x28 | 0x2E | 0x51 | 0x58 | 0x59 | 0x5C | 0x5E) => {
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                let (to, from) = (self.xmm(o.reg), self.xmm(n));
                match (prefix, byte) {
                    (0, 0x28) => step.lines.push(format!("{to} = {from}")),
                    (0x66, 0x2E) => step.lines = self.compare(&to, &from, true),
                    (0xF2, 0x51) => step.lines.push(format!("{to} = bits(sqrt(frombits({from})))")),
                    (0xF2, _) => {
                        let op = match byte {
                            0x58 => "+",
                            0x59 => "*",
                            0x5C => "-",
                            0x5E => "/",
                            _ => return None,
                        };
                        step.lines.push(format!("{to} = {}", float_op(&to, op, &from)));
                    }
                    _ => return None,
                }
            }
            (true, 0x2A | 0x2C) if prefix == 0xF2 && wide => {
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                if byte == 0x2A {
                    let (x, r) = (self.xmm(o.reg), self.r(n));
                    step.lines.push(format!("{x} = bits(float({r}))"));
                } else {
                    let (r, x) = (self.r(o.reg), self.xmm(n));
                    step.lines.push(format!("{r} = int(frombits({x}))"));
                }
            }
            (true, 0x3A) if prefix == 0x66 && c.byte()? == 0x0B => {
                let o = c.modrm(rex)?;
                let mode = c.byte()?;
                let Rm::Reg(n) = o.rm else { return None };
                if mode & 3 != 1 {
                    return None;
                }
                let (to, from) = (self.xmm(o.reg), self.xmm(n));
                step.lines.push(format!("{to} = bits(floor(frombits({from})))"));
            }
            _ => return None,
        }
        step.len = c.pos as u64;
        if let Some((value, kind)) = flags_from
            && flags_are_read(code, c.pos)
        {
            step.lines.extend(self.compare(&value, "0", false));
            self.flags = kind;
        }
        Some(step)
    }

    /// Only code addresses are followed; data also lives in executable segments.
    fn looks_like_function(&self, at: u64) -> bool {
        self.image.code(at).is_some_and(|c| {
            // push rbp; mov rbp, rsp, or the stack check that comes before it
            c.starts_with(&[0x55, 0x48, 0x89, 0xE5]) || c.starts_with(&[0x48, 0x8D, 0x05])
        })
    }

    fn address(&mut self, m: Rm, next: u64) -> String {
        match m {
            Rm::Rip(disp) => self.here(next.wrapping_add(disp as u64)),
            Rm::Mem(base, index, disp) => {
                let mut out = self.r(base);
                if let Some((i, scale)) = index {
                    let i = self.r(i);
                    out = format!("{out} + {i} * {}", 1 << scale);
                }
                plus(&out, disp)
            }
            Rm::Reg(n) => self.r(n),
        }
    }

    fn step(&mut self, at: u64) -> Result<Step, String> {
        let step = match self.image.arch {
            Arch::Arm64 => self.arm(at),
            Arch::X64 => self.x86(at),
        };
        step.ok_or_else(|| {
            let bytes: String = self.image.code(at).map_or_else(String::new, |c| {
                c.iter().take(if self.image.arch == Arch::Arm64 { 4 } else { 8 }).map(|b| format!(" {b:02x}")).collect()
            });
            format!("cannot translate the instruction at {at:#x} (bytes{bytes}) exactly, so nothing was written")
        })
    }
}

/// Whether the instruction at `at` is a conditional jump or set.
fn flags_are_read(code: &[u8], at: usize) -> bool {
    let rest = code.get(at..).unwrap_or_default();
    let rest = match rest {
        [0x40..=0x4F, tail @ ..] => tail,
        _ => rest,
    };
    matches!(rest, [0x70..=0x7F, ..] | [0x0F, 0x80..=0x9F, ..])
}

fn push(lines: &mut Vec<String>, value: &str) {
    lines.push("sp = sp - 8".into());
    lines.push(format!("poke64(sp, {value})"));
}

fn pop(lines: &mut Vec<String>, to: &str) {
    lines.push(format!("{to} = peek64(sp)"));
    lines.push("sp = sp + 8".into());
}

#[derive(Clone, Copy)]
enum Rm {
    Reg(u8),
    /// base, (index, scale shift), displacement
    Mem(u8, Option<(u8, u8)>, i64),
    Rip(i64),
}

struct ModRm {
    reg: u8,
    rm: Rm,
}

struct Cursor<'a> {
    code: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Option<u8> {
        let b = *self.code.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn int(&mut self) -> Option<i32> {
        let b = self.code.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(i32::from_le_bytes(b.try_into().unwrap()))
    }

    fn long(&mut self) -> Option<i64> {
        let b = self.code.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(i64::from_le_bytes(b.try_into().unwrap()))
    }

    fn modrm(&mut self, rex: u8) -> Option<ModRm> {
        let b = self.byte()?;
        let (mode, reg, low) = (b >> 6, (b >> 3 & 7) | (rex & 4) << 1, b & 7);
        let extend = (rex & 1) << 3;
        if mode == 3 {
            return Some(ModRm { reg, rm: Rm::Reg(low | extend) });
        }
        let (mut base, mut index) = (low | extend, None);
        if low == 4 {
            let sib = self.byte()?;
            base = (sib & 7) | extend;
            let i = (sib >> 3 & 7) | (rex & 2) << 2;
            if i != 4 {
                index = Some((i, sib >> 6));
            }
            // No base register at all; compilers' absolute addressing, which we do not emit.
            if mode == 0 && sib & 7 == 5 {
                return None;
            }
        }
        if mode == 0 && low == 5 {
            let disp = self.int()?;
            return Some(ModRm { reg, rm: Rm::Rip(disp as i64) });
        }
        let disp = match mode {
            1 => self.byte()? as i8 as i64,
            2 => self.int()? as i64,
            _ => 0,
        };
        Some(ModRm { reg, rm: Rm::Mem(base, index, disp) })
    }
}

struct Call {
    declared: String,
    lib: String,
    symbol: String,
    params: usize,
    returns: bool,
    stub: Option<i64>,
}

pub fn lift(image: &Image, name: &str) -> Result<String, String> {
    let base = image.base();
    let mut lifter = Lifter { image, base, used: BTreeSet::new(), flags: Flags::Unknown, scanning: true };

    let known = crate::compile::runtime_externs();
    let mut calls = Vec::new();
    let mut names = HashMap::new();
    for import in &image.imports {
        let symbol = &import.symbol;
        let stub = STUBS.iter().find(|s| s.0 == symbol).map(|s| s.1);
        let Some(&(params, returns)) = known.get(symbol.as_str()) else {
            return Err(format!("it calls {symbol} from {}, which has no BackTape translation", import.lib));
        };
        let clean: String = symbol.trim_start_matches('_').chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let mut declared = format!("os_{clean}");
        let count = names.entry(declared.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            declared = format!("{declared}_{count}");
        }
        calls.push(Call { declared, lib: import.lib.clone(), symbol: symbol.clone(), params, returns, stub });
    }

    // Find the code by following every path from the start.
    let mut leaders = BTreeSet::from([image.entry]);
    let mut seen: BTreeMap<u64, u64> = BTreeMap::new();
    let mut work = vec![image.entry];
    let mut jumped_to = BTreeSet::new();
    while let Some(mut at) = work.pop() {
        while !seen.contains_key(&at) {
            if seen.len() >= MAX_INSTRUCTIONS {
                return Err("the program is too large to translate".into());
            }
            let step = lifter.step(at)?;
            seen.insert(at, step.len);
            let next = at + step.len;
            let mut visit = |t: u64| {
                leaders.insert(t);
                work.push(t);
            };
            if let Some(t) = step.refers {
                visit(t);
            }
            match step.flow {
                Flow::Next => {}
                Flow::Goto(t) => {
                    jumped_to.insert(t);
                    visit(t);
                    break;
                }
                Flow::Branch(_, t) => {
                    jumped_to.insert(t);
                    visit(t);
                    leaders.insert(next);
                }
                Flow::Call(t) => {
                    visit(t);
                    leaders.insert(next);
                }
                Flow::CallValue(_) => {
                    leaders.insert(next);
                }
                Flow::Return | Flow::Jump(_) | Flow::Stop => break,
            }
            at = next;
        }
    }

    // Write it out.
    let arm = image.arch == Arch::Arm64;
    let mut arms = String::new();
    lifter.scanning = false;
    lifter.used.clear();
    let (link, result) = if arm { (lifter.x(30), lifter.x(0)) } else { (String::new(), lifter.r(0)) };
    let back = |value: &str| plus(&format!("{value} - mem"), base as i64);
    let leave = if arm {
        vec![format!("pc = {}", back(&link))]
    } else {
        vec![format!("pc = {}", back("peek64(sp)")), "sp = sp + 8".into()]
    };

    for (i, call) in calls.iter().enumerate() {
        let mut args = Vec::new();
        for n in 0..call.params {
            args.push(match (image.arch, image.os) {
                (Arch::Arm64, _) if n < 8 => lifter.x(n as u32),
                (Arch::Arm64, _) => format!("peek64({})", plus("sp", 8 * (n as i64 - 8))),
                (Arch::X64, Os::Windows) if n < 4 => lifter.r([1, 2, 8, 9][n]),
                (Arch::X64, Os::Windows) => format!("peek64({})", plus("sp", 40 + 8 * (n as i64 - 4))),
                (Arch::X64, _) if n < 6 => lifter.r([7, 6, 2, 1, 8, 9][n]),
                (Arch::X64, _) => format!("peek64({})", plus("sp", 8 + 8 * (n as i64 - 6))),
            });
        }
        let invoke = match call.stub {
            Some(v) => v.to_string(),
            None => format!("{}({})", call.declared, args.join(", ")),
        };
        let line = if call.returns || call.stub.is_some() { format!("{result} = {invoke}") } else { invoke };
        let _ = write!(arms, "        {} => {{    // {}\n            {line}\n", i + 1, call.symbol);
        for l in &leave {
            let _ = writeln!(arms, "            {l}");
        }
        arms.push_str("        }\n");
    }

    // Flags carry over only into a block that is reached by running off the end of the one before.
    let mut falls_into = None;
    for &leader in &leaders {
        if falls_into != Some(leader) || jumped_to.contains(&leader) {
            lifter.flags = Flags::Unknown;
        }
        falls_into = None;
        let _ = writeln!(arms, "        {leader:#x} => {{");
        let mut at = leader;
        loop {
            let step = lifter.step(at)?;
            for line in &step.lines {
                let _ = writeln!(arms, "            {line}");
            }
            let next = at + step.len;
            let return_to = lifter.here(next);
            let call_to = |target: String| {
                let mut out = Vec::new();
                if arm {
                    out.push(format!("{link} = {return_to}"));
                } else {
                    push(&mut out, &return_to);
                }
                out.push(format!("pc = {target}"));
                out
            };
            if matches!(step.flow, Flow::Next | Flow::Branch(..)) {
                falls_into = Some(next);
            }
            let end = match step.flow {
                Flow::Next if leaders.contains(&next) => vec![format!("pc = {next:#x}")],
                Flow::Next => {
                    at = next;
                    continue;
                }
                Flow::Goto(t) => vec![format!("pc = {t:#x}")],
                Flow::Branch(c, t) => vec![format!("pc = if {c} {{ {t:#x} }} else {{ {next:#x} }}")],
                Flow::Call(t) => call_to(format!("{t:#x}")),
                Flow::CallValue(v) => {
                    // Take the target first: pushing the return address moves the stack.
                    let t = lifter.name("target".into());
                    let mut out = vec![format!("{t} = {v}")];
                    out.extend(call_to(back(&t)));
                    out
                }
                Flow::Return => leave.clone(),
                Flow::Jump(v) => vec![format!("pc = {}", back(&v))],
                Flow::Stop => vec!["exit! 70".into()],
            };
            for line in end {
                let _ = writeln!(arms, "            {line}");
            }
            break;
        }
        arms.push_str("        }\n");
    }

    // Where the start-up code returns to, on the systems that allow that.
    let finish = calls.len() as u64 + 1;
    if image.os != Os::Linux {
        let result = if arm { lifter.x(0) } else { lifter.r(0) };
        let _ = write!(arms, "        {finish} => {{\n            exit! {result}\n        }}\n");
    }

    // Registers the start-up code hands to the program.
    let mut setup = vec![format!("stack := bytes({STACK})"), format!("sp := stack + {}", STACK - 4096)];
    let argv_into = |setup: &mut Vec<String>, argv: &str| {
        setup.push("words := args!()".into());
        setup.push(format!("poke64({argv}, addr(\"program\") + 16)"));
        setup.push("for i in 0..len(words) {".into());
        setup.push(format!("    poke64({argv} + (i + 1) * 8, addr(words[i]) + 16)"));
        setup.push("}".into());
    };
    match image.os {
        Os::Mac => {
            let (argc, argv) = if arm { (lifter.x(0), lifter.x(1)) } else { (lifter.r(7), lifter.r(6)) };
            setup.push("argv := bytes(len(args!()) * 8 + 16)".into());
            argv_into(&mut setup, "argv");
            setup.push(format!("{argc} = len(words) + 1"));
            setup.push(format!("{argv} = argv"));
        }
        Os::Linux => {
            setup.push("poke64(sp, len(args!()) + 1)".into());
            argv_into(&mut setup, "sp + 8");
        }
        Os::Windows => {}
    }
    if image.os != Os::Linux {
        let back = lifter.here(finish);
        if arm {
            let link = lifter.x(30);
            setup.push(format!("{link} = {back}"));
        } else {
            setup.push("sp = sp - 8".into());
            setup.push(format!("poke64(sp, {back})"));
        }
    }

    let system = match image.os {
        Os::Mac => "macos",
        Os::Linux => "linux",
        Os::Windows => "windows",
    };
    let cpu = if arm { "arm64" } else { "x64" };
    let mut out = format!(
        "// Translated from {name} by bt {}. It only builds for {system}-{cpu}:\n//     bt build --target {system}-{cpu} THIS_FILE\n// One statement per machine instruction. 'pc' picks the next block of them.\n",
        env!("CARGO_PKG_VERSION")
    );
    for call in calls.iter().filter(|c| c.stub.is_none()) {
        let params: Vec<String> = (0..call.params).map(|i| format!("a{i}: int")).collect();
        let _ = writeln!(
            out,
            "extern \"{}\" \"{}\" fn {}({}){}",
            call.lib,
            call.symbol,
            call.declared,
            params.join(", "),
            if call.returns { " -> int" } else { "" }
        );
    }

    let size = (image.end() - base).next_multiple_of(16);
    let _ = write!(out, "\n// ---- memory, with the program's constants ----\nmem := bytes({size})\n");
    for segment in &image.segments {
        for (i, word) in segment.bytes.chunks(8).enumerate() {
            let addr = segment.addr + 8 * i as u64;
            let mut b = [0; 8];
            b[..word.len()].copy_from_slice(word);
            let value = u64::from_le_bytes(b);
            // A word that is partly data must still be written.
            let all_code =
                (addr..addr + 8).all(|b| seen.range(..=b).next_back().is_some_and(|(&a, &len)| a + len > b));
            if value != 0 && !all_code {
                let _ = writeln!(out, "poke64({}, {value:#x})", lifter.here(addr));
            }
        }
    }
    // Where the loader would have written each function's address.
    for (i, import) in image.imports.iter().enumerate() {
        let _ = writeln!(out, "poke64({}, {})", lifter.here(import.slot), lifter.here(i as u64 + 1));
    }

    out.push_str("\n// ---- registers ----\n");
    for r in &lifter.used {
        let _ = writeln!(out, "{r} := 0");
    }
    for line in setup {
        let _ = writeln!(out, "{line}");
    }
    let _ = write!(
        out,
        "\npc := {:#x}\nwhile true {{\n    match pc {{\n{arms}        else => {{\n            print! \"jumped to {{pc}}, which was not translated\"\n            exit! 70\n        }}\n    }}\n}}\n",
        image.entry
    );
    Ok(out)
}
