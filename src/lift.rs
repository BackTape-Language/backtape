//! Translates machine code to BackTape: registers become variables, jumps become values of `pc`,
//! memory stays memory. Calls into the C library go to the real one. Anything without an exact
//! translation becomes a stop that says why, so the result behaves like the original or stops.

#[path = "a64.rs"]
mod a64;
#[path = "libc.rs"]
mod libc;
#[path = "unlib.rs"]
mod unlib;
#[path = "vectors.rs"]
mod vectors;

use crate::image::{Arch, Image, Os};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const MAX_INSTRUCTIONS: usize = 200_000;
const STACK: u64 = 64 << 20;
const NO_AVX2: &str = "it uses AVX2, which it was told is missing";
/// Not one of the gaps, since a program that asks first never gets there. Whether it asks is not known.
const AVX2_NOTE: &str = "its AVX2 instructions are left out: the translation says that the processor has none, and stops if it uses them anyway";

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
    /// Something here has no exact translation.
    Gap(String),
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
    /// An x86 addition or shift: only "zero" and "negative" are meaningful against 0.
    ZeroSign,
    /// An x86 addition or subtraction read by `jo`/`jno`: `ca` and `cb` are the two operands.
    AddOverflow,
    SubOverflow,
    /// A product read by `jo`/`jno`: `ca` and `cb` are the two factors.
    MulOverflow,
    Float,
}

struct Lifter<'a> {
    image: &'a Image,
    base: u64,
    /// Registers that need declaring.
    used: BTreeSet<String>,
    flags: Flags,
    /// First pass, which only looks for the code; x86 conditions are not written yet.
    scanning: bool,
    /// The program asks for nothing but what bt's runtime does, so it is probably one that bt built.
    ours: bool,
    /// The program uses instructions on two numbers at once, so the high halves of xmm registers matter.
    packed: bool,
    /// Functions the output has to define for itself.
    helpers: BTreeSet<&'static str>,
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

    // ---- x86-64 ----

    fn r(&mut self, n: u8) -> String {
        const NAMES: [&str; 16] =
            ["rax", "rcx", "rdx", "rbx", "sp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"];
        self.name(NAMES[n as usize & 15].into())
    }

    fn xmm(&mut self, n: u8) -> String {
        self.name(format!("xmm{n}"))
    }

    /// The halves of a vector register, for an instruction that uses both.
    fn halves(&mut self, n: u8) -> [String; 2] {
        self.packed = true;
        [self.xmm(n), self.name(format!("high{n}"))]
    }

    /// What a move does to the high half, in programs where that matters.
    fn high(&mut self, n: u8, from: Option<u8>) -> Vec<String> {
        if !self.packed {
            return Vec::new();
        }
        let from = from.map_or("0".into(), |m| self.name(format!("high{m}")));
        vec![format!("{} = {from}", self.name(format!("high{n}")))]
    }

    fn x86_condition(&self, code: u8) -> Option<String> {
        if self.scanning {
            return Some(String::new());
        }
        let wrong_sign = |ca_op: &str| format!("({ca_op}) < 0");
        match self.flags {
            Flags::AddOverflow | Flags::SubOverflow | Flags::MulOverflow => {
                // The result has a sign neither operand has (sum), or differs from the first
                // operand when the operands differ (difference).
                let overflow = match self.flags {
                    Flags::AddOverflow => wrong_sign("(ca ^ (ca + cb)) & (cb ^ (ca + cb))"),
                    Flags::SubOverflow => wrong_sign("(ca ^ cb) & (ca ^ (ca - cb))"),
                    // The high half of a product that fits only repeats its sign.
                    _ => "mulh(ca, cb) != (ca * cb) >> 63".into(),
                };
                return match code {
                    0 => Some(overflow),
                    1 => Some(format!("not ({overflow})")),
                    _ => None,
                };
            }
            Flags::Unknown => return None,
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
            // "Equal" is also the answer when one of the two is not a number.
            4 => format!("not ({} or {})", float_test("<"), float_test(">")),
            5 => format!("{} or {}", float_test("<"), float_test(">")),
            6 => format!("not ({})", float_test(">")),
            7 => float_test(">"),
            10 => unordered.into(),
            11 => format!("not ({unordered})"),
            _ => return None,
        })
    }

    fn x86(&mut self, at: u64) -> Option<Step> {
        let code = self.image.code(at)?;
        // A library's stack switch records the new bounds with Windows. The translated stack is
        // ordinary memory, so a copy takes the writes.
        if self.image.library.is_some()
            && let Some(&[0x65, 0x4C, op @ (0x8B | 0x89), rm @ (0x04 | 0x0C), 0x25, a, b, c, d]) = code.first_chunk()
        {
            let register = self.r(if rm == 0x04 { 8 } else { 9 });
            let field = format!("lifted_teb + {}", u32::from_le_bytes([a, b, c, d]));
            let line = match op {
                0x8B => format!("{register} = peek64({field})"),
                _ => format!("poke64({field}, {register})"),
            };
            return Some(Step { len: 9, lines: vec![line], flow: Flow::Next, refers: None });
        }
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
        if two
            && let Some(lines) = self.vector(byte, prefix, rex, &mut c)
        {
            return Some(Step { len: c.pos as u64, lines: lines?, ..step });
        }
        if self.ours && !two && rex == 0 && prefix == 0 && matches!(byte, 0xC4 | 0xC5) {
            return Some(Step { flow: Flow::Gap(NO_AVX2.into()), ..step });
        }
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
                            // In a library bt built, every address of code is one that gets jumped to:
                            // the place an error escapes to is in the middle of a function.
                            let ours = self.image.library.is_some() && self.image.text.is_some_and(|(a, b)| (a..b).contains(&t));
                            if ours || self.looks_like_function(t) {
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
                    let sym = match op {
                        1 => "|",
                        4 => "&",
                        6 => "^",
                        _ => return None,
                    };
                    if to.starts_with("peek") || from.starts_with("peek") {
                        return None;
                    }
                    self.flags = Flags::Unknown;
                    if op == 6 && to == from {
                        step.lines.push(format!("{to} = 0"));
                    } else {
                        step.lines.push(format!("{to} = ({to} {sym} {from}) & 0xffffffff"));
                        flags_from = Some((format!("{to} << 32"), Flags::ZeroSign));
                    }
                } else if op == 7 {
                    step.lines = self.compare(&to, &from, false);
                } else if to.starts_with("peek") {
                    return None;
                } else {
                    let sym = ["+", "|", "", "", "&", "-", "^"][op as usize];
                    self.flags = Flags::Unknown;
                    // A subtraction sets the flags of the comparison, from the values before it.
                    if matches!(op, 0 | 5) && overflow_is_read(code, c.pos) {
                        step.lines = self.compare(&to, &from, false);
                        self.flags = if op == 0 { Flags::AddOverflow } else { Flags::SubOverflow };
                    } else if op == 5 && flags_are_read(code, c.pos) {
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
                    let v = imm?;
                    match (byte, ext) {
                        (0xC1, 4) => {
                            step.lines.push(format!("{to} = {to} << {} & 0xffffffff", v & 31));
                            self.flags = Flags::Unknown;
                        }
                        (0x81 | 0x83, 0) => {
                            step.lines.push(format!("{to} = {to} + {} & 0xffffffff", number(v)));
                            self.flags = Flags::Unknown;
                        }
                        (0x81 | 0x83, 4) => {
                            step.lines.push(format!("{to} = {to} & {}", number(v & 0xFFFF_FFFF)));
                            self.flags = Flags::Unknown;
                        }
                        // In the high half of 64 bits, both compare as they do in 32.
                        (0x81 | 0x83, 7) => step.lines = self.compare(&format!("{to} << 32"), &number(v << 32), false),
                        _ => return None,
                    }
                    step.len = c.pos as u64;
                    return Some(step);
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
                            if matches!(ext, 0 | 5) && overflow_is_read(code, c.pos) {
                                step.lines = self.compare(&to, &v, false);
                                self.flags = if ext == 0 { Flags::AddOverflow } else { Flags::SubOverflow };
                            } else if ext == 5 && flags_are_read(code, c.pos) {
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
                if ext == 0 {
                    // test, with a constant
                    let value = format!("({x} & {})", number(c.int()? as i64));
                    let value = if wide { value } else { format!("{value} << 32") };
                    step.lines = self.compare(&value, "0", false);
                    step.len = c.pos as u64;
                    return Some(step);
                }
                if !wide {
                    if ext != 2 {
                        return None;
                    }
                    step.lines.push(format!("{x} = ~{x} & 0xffffffff"));
                    step.len = c.pos as u64;
                    return Some(step);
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
                let by = imm.map_or_else(|| to.clone(), number);
                self.flags = Flags::Unknown;
                if overflow_is_read(code, c.pos) {
                    step.lines = self.compare(&other, &by, false);
                    self.flags = Flags::MulOverflow;
                }
                let value = if imm.is_some() { format!("{other} * {by}") } else { format!("{to} * {other}") };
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
            // cmov
            (true, 0x40..=0x4F) if wide => {
                let o = c.modrm(rex)?;
                let next = at + c.pos as u64;
                let from = match o.rm {
                    Rm::Reg(n) => self.r(n),
                    m => format!("peek64({})", self.address(m, next)),
                };
                let condition = self.x86_condition(byte & 15)?;
                let to = self.r(o.reg);
                step.lines.push(format!("{to} = if {condition} {{ {from} }} else {{ {to} }}"));
            }
            // cpuid and xgetbv: a processor that knows nothing special, so a program takes its plain way
            (true, 0xA2) => {
                for n in 0..4 {
                    let x = self.r(n);
                    step.lines.push(format!("{x} = 0"));
                }
            }
            (true, 0x01) if c.byte()? == 0xD0 => {
                for n in [0, 2] {
                    let x = self.r(n);
                    step.lines.push(format!("{x} = 0"));
                }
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
            (true, 0x1F) => {
                c.modrm(rex)?;
            }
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
                if byte == 0x6E {
                    step.lines.extend(self.high(o.reg, None));
                }
            }
            (true, 0x28 | 0x2E | 0x51 | 0x58 | 0x59 | 0x5C | 0x5E) => {
                let o = c.modrm(rex)?;
                let Rm::Reg(n) = o.rm else { return None };
                let (to, from) = (self.xmm(o.reg), self.xmm(n));
                match (prefix, byte) {
                    (0, 0x28) => {
                        step.lines.push(format!("{to} = {from}"));
                        step.lines.extend(self.high(o.reg, Some(n)));
                    }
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

    fn step(&mut self, at: u64) -> Step {
        let step = match self.image.arch {
            Arch::Arm64 => self.arm(at),
            Arch::X64 => self.x86(at),
        };
        step.unwrap_or_else(|| {
            let bytes: String = self.image.code(at).map_or_else(String::new, |c| {
                c.iter().take(if self.image.arch == Arch::Arm64 { 4 } else { 8 }).map(|b| format!(" {b:02x}")).collect()
            });
            let why = format!("the instruction at {at:#x} (bytes{bytes}) has no exact translation");
            Step { len: 4, lines: Vec::new(), flow: Flow::Gap(why), refers: None }
        })
    }
}

/// The code from `at` on, behind a `mov [rbp + n], register` that may be there: it leaves the flags alone.
fn behind_a_store(code: &[u8], at: usize) -> &[u8] {
    let rest = code.get(at..).unwrap_or_default();
    match rest {
        [0x48 | 0x4C, 0x89, to, _, tail @ ..] if to & 0xC7 == 0x45 => tail,
        [0x48 | 0x4C, 0x89, to, _, _, _, _, tail @ ..] if to & 0xC7 == 0x85 => tail,
        _ => rest,
    }
}

/// Whether the instruction at `at` is a conditional jump, move or set.
fn flags_are_read(code: &[u8], at: usize) -> bool {
    let rest = behind_a_store(code, at);
    let rest = match rest {
        [0x40..=0x4F, tail @ ..] => tail,
        _ => rest,
    };
    matches!(rest, [0x70..=0x7F, ..] | [0x0F, 0x40..=0x4F | 0x80..=0x9F, ..])
}

/// Whether the instruction at `at` is `jo` or `jno`, which read the overflow flag.
fn overflow_is_read(code: &[u8], at: usize) -> bool {
    let rest = behind_a_store(code, at);
    matches!(rest, [0x70 | 0x71, ..] | [0x0F, 0x80 | 0x81, ..])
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

/// Lines that report why the program cannot go on, and end it.
#[derive(Default)]
struct Stops {
    /// The C library is there to flush its buffers and write to the error stream.
    library: bool,
    reasons: BTreeSet<String>,
    avx2: bool,
}

impl Stops {
    fn lines(&mut self, why: &str) -> Vec<String> {
        if why == NO_AVX2 {
            self.avx2 = true;
        } else {
            self.reasons.insert(why.to_string());
        }
        let clean: String = why.chars().filter(|c| !matches!(c, '"' | '\\' | '{' | '}')).collect();
        let text = format!("translated program stopped: {clean}");
        if self.library {
            vec![
                "h_fflush(0)".into(),
                format!("h_write(2, addr(\"{text}\\n\") + 16, {})", text.len() + 1),
                "h_exit(70)".into(),
            ]
        } else {
            vec![format!("print! \"{text}\""), "exit! 70".into()]
        }
    }
}

/// An import's name as C spells it, without the version tail some have.
fn c_name(symbol: &str) -> &str {
    let name = symbol.strip_prefix('_').unwrap_or(symbol);
    name.split('$').next().unwrap_or(name)
}

fn identifier(symbol: &str) -> String {
    symbol.trim_start_matches('_').chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

pub fn lift(image: &Image, name: &str) -> Result<String, String> {
    let base = image.base();
    let mut lifter =
        Lifter { image, base, used: BTreeSet::new(), flags: Flags::Unknown, scanning: true, ours: false, packed: false, helpers: BTreeSet::new() };

    // A program that bt built only asks for what the runtime does. Anything else is another
    // compiler's, and its calls go to the C library.
    let runtime = crate::compile::runtime_externs();
    let ours = image.function_starts.is_empty()
        && image.imports.iter().all(|i| runtime.contains_key(&i.symbol) || STUBS.iter().any(|s| s.0 == i.symbol));
    lifter.ours = ours;
    let bridged = !ours && image.os == Os::Mac;
    let arm = image.arch == Arch::Arm64;

    // Find the code by following every path from the start.
    let in_text = |a: u64| image.text.is_some_and(|(from, to)| (from..to).contains(&a));
    let mut entries: BTreeSet<u64> = image.function_starts.iter().copied().filter(|&a| in_text(a)).collect();
    // Code whose address is stored in the program's data.
    entries.extend(image.rebases.iter().map(|r| r.1).filter(|&t| in_text(t) && (!arm || t % 4 == 0)));
    entries.insert(image.entry);
    entries.extend(image.library.iter().flat_map(|l| &l.functions).map(|f| f.at));
    let mut leaders = entries.clone();
    let mut seen: BTreeMap<u64, u64> = BTreeMap::new();
    let mut work: Vec<u64> = entries.into_iter().collect();
    let mut jumped_to = BTreeSet::new();
    let mut tables_done = BTreeSet::new();
    while let Some(mut at) = work.pop() {
        while !seen.contains_key(&at) {
            if seen.len() >= MAX_INSTRUCTIONS {
                return Err("the program is too large to translate".into());
            }
            if image.code(at).is_none() || image.data_in_code.iter().any(|t| (t.0..t.1).contains(&at)) {
                break;
            }
            let step = lifter.step(at);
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
                Flow::Jump(_) => {
                    // A jump to a computed place, as a `switch` makes: any instruction of this
                    // function may be where it lands.
                    if arm && in_text(at) && !image.function_starts.is_empty() {
                        let after = image.function_starts.partition_point(|&f| f <= at);
                        let from = if after == 0 { at } else { image.function_starts[after - 1] };
                        if tables_done.insert(from) {
                            let to = image.function_starts.get(after).copied().unwrap_or(image.text.map_or(at, |t| t.1));
                            for a in (from..to).step_by(4) {
                                visit(a);
                            }
                        }
                    }
                    break;
                }
                Flow::Return | Flow::Stop | Flow::Gap(_) => break,
            }
            at = next;
        }
    }

    // Write it out.
    let mut arms = String::new();
    lifter.scanning = false;
    lifter.used.clear();
    let mut stops = Stops { library: bridged, ..Stops::default() };
    let (link, result) = if arm { (lifter.x(30), lifter.x(0)) } else { (String::new(), lifter.r(0)) };
    let back = |value: &str| plus(&format!("{value} - mem"), base as i64);
    let leave = if arm {
        vec![format!("pc = {}", back(&link))]
    } else {
        vec![format!("pc = {}", back("peek64(sp)")), "sp = sp + 8".into()]
    };

    // What each import becomes. A call lands on a small number that stands for it.
    let mut externs: BTreeMap<String, String> = BTreeMap::new();
    let mut slots = Vec::new();
    for (i, import) in image.imports.iter().enumerate() {
        let symbol = &import.symbol;
        let number_of = i as u64 + 1;
        let plain_name = c_name(symbol);
        if bridged && libc::lists(libc::DATA, plain_name) {
            let looked_up = symbol.strip_prefix('_').unwrap_or(symbol);
            let found = format!("h_dlsym(-2, addr(\"{looked_up}\") + 16)");
            slots.push(format!("poke64({}, {})", lifter.here(import.slot), plus(&found, import.addend as i64)));
            continue;
        }
        slots.push(format!("poke64({}, {})", lifter.here(import.slot), lifter.here(number_of)));

        let arg = |lifter: &mut Lifter, n: usize| match (image.arch, image.os) {
            (Arch::Arm64, _) if n < 8 => lifter.x(n as u32),
            (Arch::Arm64, _) => format!("peek64({})", plus("sp", 8 * (n as i64 - 8))),
            (Arch::X64, Os::Windows) if n < 4 => lifter.r([1, 2, 8, 9][n]),
            (Arch::X64, Os::Windows) => format!("peek64({})", plus("sp", 40 + 8 * (n as i64 - 4))),
            (Arch::X64, _) if n < 6 => lifter.r([7, 6, 2, 1, 8, 9][n]),
            (Arch::X64, _) => format!("peek64({})", plus("sp", 8 + 8 * (n as i64 - 6))),
        };
        let registers = if arm { 8 } else { 6 };
        // (arguments to pass, whether there is a result)
        let known = if !bridged {
            runtime.get(symbol.as_str()).copied()
        } else if !matches!(import.lib.as_str(), "libSystem" | "libutil" | "libxo") {
            None
        } else if libc::lists(libc::PLAIN, plain_name) || matches!(plain_name, "signal" | "fts_open") {
            Some((registers, true))
        } else if arm && libc::lists(libc::VARIADIC, plain_name) {
            Some((32, true))
        } else {
            None
        };
        let mut body = Vec::new();
        // Touches the pages of a large stack frame, which an ordinary buffer does not need.
        let probe = bridged && plain_name == "__chkstk_darwin";
        match (STUBS.iter().find(|s| s.0 == symbol).filter(|_| !bridged), known) {
            _ if probe => body.extend(leave.clone()),
            (Some(stub), _) => {
                body.push(format!("{result} = {}", stub.1));
                body.extend(leave.clone());
            }
            (None, Some((params, returns))) => {
                let declared = format!("c_{}", identifier(symbol));
                let list: Vec<String> = (0..params).map(|i| format!("a{i}: int")).collect();
                let arrow = if returns { " -> int" } else { "" };
                externs.insert(
                    declared.clone(),
                    format!("extern \"{}\" \"{symbol}\" fn {declared}({}){arrow}", import.lib, list.join(", ")),
                );
                let args: Vec<String> = (0..params).map(|n| arg(&mut lifter, n)).collect();
                let invoke = format!("{declared}({})", args.join(", "));
                let invoke = if returns { format!("{result} = {invoke}") } else { invoke };
                // These take a function to call back, which must be left out: for a signal,
                // ignoring it or restoring the default; for a directory walk, no ordering.
                let callback = match plain_name {
                    "signal" if bridged => Some((1, 2, "it installs a signal handler")),
                    "fts_open" if bridged => Some((2, 1, "it sorts a directory walk with its own function")),
                    _ => None,
                };
                if let Some((n, below, why)) = callback {
                    let handler = arg(&mut lifter, n);
                    if plain_name == "signal" {
                        // Signal 29 is Ctrl+T, which only asks how things are going.
                        let which = arg(&mut lifter, 0);
                        body.push(format!("if {which} == 29 and not ult({handler}, 2) {{"));
                        body.push(format!("    {result} = 0"));
                        body.push(format!("}} else if ult({handler}, {below}) {{"));
                    } else {
                        body.push(format!("if ult({handler}, {below}) {{"));
                    }
                    body.push(format!("    {invoke}"));
                    body.push("} else {".into());
                    body.extend(stops.lines(why).into_iter().map(|l| format!("    {l}")));
                    body.push("}".into());
                } else {
                    body.push(invoke);
                }
                body.extend(leave.clone());
            }
            (None, None) => {
                body = stops.lines(&format!("it calls {symbol} from {}, which has no BackTape translation", import.lib));
            }
        }
        let _ = writeln!(arms, "        {number_of} => {{    // {symbol}");
        for line in body {
            let _ = writeln!(arms, "            {line}");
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
        if !seen.contains_key(&leader) {
            continue;
        }
        let _ = writeln!(arms, "        {leader:#x} => {{");
        let mut at = leader;
        loop {
            let step = lifter.step(at);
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
                Flow::Next if leaders.contains(&next) || !seen.contains_key(&next) => vec![format!("pc = {next:#x}")],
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
                Flow::Stop => stops_quietly(bridged),
                Flow::Gap(why) => stops.lines(&why),
            };
            for line in end {
                let _ = writeln!(arms, "            {line}");
            }
            break;
        }
        arms.push_str("        }\n");
    }

    // Where the start-up code returns to, on the systems that allow that.
    let finish = image.imports.len() as u64 + 1;
    if image.library.is_some() {
        let result = if arm { lifter.x(0) } else { lifter.r(0) };
        let float = lifter.name(if arm { "d0".into() } else { "xmm0".into() });
        let _ = write!(arms, "        {finish} => {{\n            return [{result}, {float}]\n        }}\n");
    } else if image.os != Os::Linux {
        let result = if arm { lifter.x(0) } else { lifter.r(0) };
        // The C library's own exit writes out what it still holds.
        let exit = if bridged { format!("h_exit({result})") } else { format!("exit! {result}") };
        let _ = write!(arms, "        {finish} => {{\n            {exit}\n        }}\n");
    }

    if let Some(library) = &image.library {
        for r in unlib::registers(image.arch, image.os) {
            lifter.name(r);
        }
        let finish = lifter.here(finish);
        let mut memory = String::new();
        data(&mut memory, &lifter, image, &seen, ours, &slots);
        let mut out = preamble(&format!("bt build --lib --target {{}} -o {} THIS_FILE", library.name), image, name, &stops, &externs, bridged, &lifter);
        let size = (image.end() - base).next_multiple_of(16);
        let _ = write!(out, "\n// ---- memory: the library's, and a stack to start on ----\nmem := $ bytes({size})\nlifted_stack := $ bytes({})\nlifted_state := $ bytes(16)\n", unlib::STACK);
        if image.os == Os::Windows {
            out.push_str("lifted_teb := $ bytes(0x1480)\n");
        }
        let _ = write!(out, "\nfn lifted_load() {{\n{}}}\n", indented(&memory, "    "));
        out.push_str(&unlib::exports(image.arch, image.os, library));
        out.push_str("\nfn lifted_machine!(start: int, values: [int]) -> [int] {\n");
        for r in &lifter.used {
            let _ = writeln!(out, "    {r} := 0");
        }
        for line in unlib::entry(image.arch, image.os, &finish) {
            let _ = writeln!(out, "    {line}");
        }
        let lost = stops.lines("it jumped somewhere that was not translated").join("\n            ");
        let _ = write!(
            out,
            "    pc := start\n    while true {{\n        match pc {{\n{}            else => {{\n                {lost}\n            }}\n        }}\n    }}\n    [0, 0]\n}}\n",
            indented(&arms, "    ")
        );
        report(stops);
        return Ok(out);
    }

    // Registers the start-up code hands to the program.
    let mut setup = vec![format!("stack := bytes({STACK})"), format!("sp := stack + {}", STACK - 4096)];
    let program: String = name.chars().filter(|c| !matches!(c, '"' | '\\' | '{' | '}')).collect();
    let argv_into = |setup: &mut Vec<String>, argv: &str| {
        setup.push("words := args!()".into());
        setup.push(format!("poke64({argv}, addr(\"{program}\") + 16)"));
        setup.push("for i in 0..len(words) {".into());
        setup.push(format!("    poke64({argv} + (i + 1) * 8, addr(words[i]) + 16)"));
        setup.push("}".into());
    };
    match image.os {
        Os::Mac if bridged => {
            // The system's own, so names that are not text arrive as they were typed.
            let (argc, argv, envp) = if arm {
                (lifter.x(0), lifter.x(1), lifter.x(2))
            } else {
                (lifter.r(7), lifter.r(6), lifter.r(2))
            };
            setup.push(format!("{argc} = peek32(h_argc())"));
            setup.push(format!("{argv} = peek64(h_argv())"));
            setup.push(format!("{envp} = peek64(h_environ())"));
        }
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

    let mut out = preamble("bt build --target {} THIS_FILE", image, name, &stops, &externs, bridged, &lifter);

    let size = (image.end() - base).next_multiple_of(16);
    let _ = write!(out, "\n// ---- memory, with the program's constants ----\nmem := bytes({size})\n");
    data(&mut out, &lifter, image, &seen, ours, &slots);

    out.push_str("\n// ---- registers ----\n");
    for r in &lifter.used {
        let _ = writeln!(out, "{r} := 0");
    }
    for line in setup {
        let _ = writeln!(out, "{line}");
    }
    let lost = stops.lines("it jumped somewhere that was not translated").join("\n            ");
    let _ = write!(
        out,
        "\npc := {:#x}\nwhile true {{\n    match pc {{\n{arms}        else => {{\n            {lost}\n        }}\n    }}\n}}\n",
        image.entry
    );
    report(stops);
    Ok(out)
}

fn indented(text: &str, by: &str) -> String {
    text.lines().map(|l| format!("{by}{l}\n")).collect()
}

/// The comment at the top, the calls into the system and the helpers. `build` is the command that
/// compiles the result, with `{}` for the target.
fn preamble(
    build: &str,
    image: &Image,
    name: &str,
    stops: &Stops,
    externs: &BTreeMap<String, String>,
    bridged: bool,
    lifter: &Lifter,
) -> String {
    let system = match image.os {
        Os::Mac => "macos",
        Os::Linux => "linux",
        Os::Windows => "windows",
    };
    let cpu = if image.arch == Arch::Arm64 { "arm64" } else { "x64" };
    let command = build.replace("{}", &format!("{system}-{cpu}"));
    let mut out = format!(
        "// Translated from {name} by bt {}. It only builds for {system}-{cpu}:\n//     {command}\n// One statement per machine instruction. 'pc' picks the next block of them.\n",
        env!("CARGO_PKG_VERSION")
    );
    if !stops.reasons.is_empty() {
        out.push_str("// It stops with a message if it gets as far as any of these:\n");
        for why in &stops.reasons {
            let _ = writeln!(out, "//   {why}");
        }
    }
    if stops.avx2 {
        let _ = writeln!(out, "// Note: {AVX2_NOTE}.");
    }
    if externs.contains_key("c_signal") && bridged {
        out.push_str("// A handler for Ctrl+T is left out, so Ctrl+T does nothing.\n");
    }
    if bridged {
        for helper in [
            "\"_dlsym\" fn h_dlsym(handle: int, name: int) -> int",
            "\"__NSGetEnviron\" fn h_environ() -> int",
            "\"__NSGetArgc\" fn h_argc() -> int",
            "\"__NSGetArgv\" fn h_argv() -> int",
            "\"_fflush\" fn h_fflush(stream: int) -> int",
            "\"_write\" fn h_write(file: int, from: int, size: int) -> int",
            "\"_exit\" fn h_exit(code: int)",
        ] {
            let _ = writeln!(out, "extern \"libSystem\" {helper}");
        }
    }
    for declaration in externs.values() {
        let _ = writeln!(out, "{declaration}");
    }
    for helper in &lifter.helpers {
        out.push_str(match *helper {
            "leading_zeros" => "\nfn leading_zeros(v: int) -> int {\n    n := 0\n    x := v\n    if x == 0 {\n        n = 64\n    } else {\n        while x >= 0 {\n            x = x << 1\n            n += 1\n        }\n    }\n    n\n}\n",
            _ => "\nfn swap_bytes(v: int) -> int {\n    r := 0\n    for i in 0..8 {\n        r = r << 8 | ushr(v, i * 8) & 255\n    }\n    r\n}\n",
        });
    }

    out
}

/// The program's memory as it was in the file, then where the loader would have written.
fn data(out: &mut String, lifter: &Lifter, image: &Image, seen: &BTreeMap<u64, u64>, ours: bool, slots: &[String]) {
    for segment in &image.segments {
        for (i, word) in segment.bytes.chunks(8).enumerate() {
            let addr = segment.addr + 8 * i as u64;
            let mut b = [0; 8];
            b[..word.len()].copy_from_slice(word);
            let value = u64::from_le_bytes(b);
            // A word that is partly data must still be written. Other compilers may keep data
            // among the instructions, so their code is written too.
            let all_code = ours
                && (addr..addr + 8).all(|b| seen.range(..=b).next_back().is_some_and(|(&a, &len)| a + len > b));
            if value != 0 && !all_code {
                let _ = writeln!(out, "poke64({}, {value:#x})", lifter.here(addr));
            }
        }
    }
    // Pointers within the program, which the loader would have moved along with it.
    for &(slot, target) in &image.rebases {
        let _ = writeln!(out, "poke64({}, {})", lifter.here(slot), lifter.here(target));
    }
    // Where the loader would have written each import's address.
    for line in slots {
        let _ = writeln!(out, "{line}");
    }
}

fn report(mut stops: Stops) {
    // That last one is always there, so it is not worth reporting.
    stops.reasons.remove("it jumped somewhere that was not translated");
    if !stops.reasons.is_empty() {
        eprintln!("bt: written, but {} thing(s) have no exact translation. The program stops if it reaches one:", stops.reasons.len());
        for why in stops.reasons.iter().take(12) {
            eprintln!("  - {why}");
        }
        if stops.reasons.len() > 12 {
            eprintln!("  - and {} more, listed at the top of the file", stops.reasons.len() - 12);
        }
    }
    if stops.avx2 {
        eprintln!("bt: {AVX2_NOTE}");
    }
}

/// A trap instruction: the original would die here too.
fn stops_quietly(bridged: bool) -> Vec<String> {
    vec![if bridged { "h_exit(70)".into() } else { "exit! 70".into() }]
}
