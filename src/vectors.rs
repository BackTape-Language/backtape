//! Instructions on two numbers at once. Each half of a vector register is a variable of its own, so one
//! instruction becomes one line for each half.

use super::{Cursor, Lifter, Rm, Step, float_op, plus};

const LOW: &str = "0xffffffff";

/// All ones where `condition` holds.
fn ones(condition: &str) -> String {
    format!("if {condition} {{ -1 }} else {{ 0 }}")
}

fn floats(a: &str, op: &str, b: &str) -> String {
    format!("frombits({a}) {op} frombits({b})")
}

/// Compares the two 32-bit parts of a half on their own.
fn parts(low: &str, high: &str) -> String {
    format!("(if {low} {{ {LOW} }} else {{ 0 }}) | (if {high} {{ -0x100000000 }} else {{ 0 }})")
}

/// The larger 32-bit part of a half.
fn larger_part(x: &str) -> String {
    format!("(if {x} & {LOW} > ushr({x}, 32) {{ {x} & {LOW} }} else {{ ushr({x}, 32) }})")
}

impl Lifter<'_> {
    /// An x64 instruction 0F `op`, if it is one on both halves: its lines, or `None` inside for a form of it that
    /// bt does not write. The cursor only moves if it is one.
    pub(super) fn vector(&mut self, op: u8, prefix: u8, rex: u8, c: &mut Cursor) -> Option<Option<Vec<String>>> {
        let known = match prefix {
            0 => matches!(op, 0x10 | 0x11),
            0xF2 => op == 0x10,
            0x66 => matches!(
                op,
                0x10..=0x13 | 0x16 | 0x17 | 0x50 | 0x51 | 0x58 | 0x59 | 0x5C..=0x5F | 0x66 | 0x6C | 0x70 | 0x73 | 0x76 | 0xC2 | 0xD4 | 0xDB | 0xEB | 0xEF | 0xFB
            ),
            _ => false,
        };
        known.then(|| self.x86_vector(op, prefix, rex, c))
    }

    fn x86_vector(&mut self, op: u8, prefix: u8, rex: u8, c: &mut Cursor) -> Option<Vec<String>> {
        let o = c.modrm(rex)?;
        let n = match o.rm {
            Rm::Reg(n) => n,
            Rm::Rip(_) => return None,
            m => {
                let at = self.address(m, 0);
                let [low, high] = self.halves(o.reg);
                let above = plus(&at, 8);
                return Some(match (prefix, op) {
                    (0xF2, 0x10) => vec![format!("{low} = peek64({at})"), format!("{high} = 0")],
                    (_, 0x10) => vec![format!("{low} = peek64({at})"), format!("{high} = peek64({above})")],
                    (_, 0x11) => vec![format!("poke64({at}, {low})"), format!("poke64({above}, {high})")],
                    (_, 0x12) => vec![format!("{low} = peek64({at})")],
                    (_, 0x13) => vec![format!("poke64({at}, {low})")],
                    (_, 0x16) => vec![format!("{high} = peek64({at})")],
                    (_, 0x17) => vec![format!("poke64({at}, {high})")],
                    _ => return None,
                });
            }
        };
        if op == 0x73 {
            // psllq, psrlq: `reg` says which
            let by = c.byte()?;
            let x = self.halves(n);
            return match o.reg & 7 {
                2 if by < 64 => Some(x.iter().map(|x| format!("{x} = ushr({x}, {by})")).collect()),
                6 if by < 64 => Some(x.iter().map(|x| format!("{x} = {x} << {by}")).collect()),
                _ => None,
            };
        }
        let from = self.halves(n);
        if op == 0x50 {
            let to = self.r(o.reg);
            return Some(vec![format!("{to} = ushr({}, 63) | ushr({}, 63) << 1", from[0], from[1])]);
        }
        let to = self.halves(o.reg);
        match op {
            0x6C => return Some(vec![format!("{} = {}", to[1], from[0])]),
            0x70 => {
                let order = c.byte()?;
                let part = |i: u8| {
                    let which = order >> (2 * i) & 3;
                    let x = &from[which as usize / 2];
                    if which % 2 == 0 { format!("({x} & {LOW})") } else { format!("ushr({x}, 32)") }
                };
                let [low, high] = [0, 2].map(|i| format!("{} | {} << 32", part(i), part(i + 1)));
                let kept = self.name("wide".into());
                return Some(vec![format!("{kept} = {low}"), format!("{} = {high}", to[1]), format!("{} = {kept}", to[0])]);
            }
            _ => {}
        }
        let how = if op == 0xC2 { c.byte()? } else { 0 };
        let mut lines = Vec::new();
        for (a, b) in to.iter().zip(&from) {
            let value = match op {
                0x51 => format!("bits(sqrt(frombits({b})))"),
                0x58 => float_op(a, "+", b),
                0x59 => float_op(a, "*", b),
                0x5C => float_op(a, "-", b),
                0x5E => float_op(a, "/", b),
                // The second one, unless the first is really smaller or larger.
                0x5D => format!("if {} {{ {a} }} else {{ {b} }}", floats(a, "<", b)),
                0x5F => format!("if {} {{ {a} }} else {{ {b} }}", floats(a, ">", b)),
                0x66 => parts(&format!("{a} << 32 > {b} << 32"), &format!("{a} >> 32 > {b} >> 32")),
                0x76 => parts(&format!("({a} ^ {b}) & {LOW} == 0"), &format!("ushr({a} ^ {b}, 32) == 0")),
                0xC2 => match how {
                    0 => ones(&floats(a, "==", b)),
                    1 => ones(&floats(a, "<", b)),
                    2 => ones(&floats(a, "<=", b)),
                    _ => return None,
                },
                0xD4 => format!("{a} + {b}"),
                0xDB => format!("{a} & {b}"),
                0xEB => format!("{a} | {b}"),
                0xEF => format!("{a} ^ {b}"),
                0xFB => format!("{a} - {b}"),
                _ => return None,
            };
            lines.push(format!("{a} = {value}"));
        }
        Some(lines)
    }

    /// An arm64 instruction on both halves of `v` registers.
    pub(super) fn arm_vector(&mut self, w: u32, step: &mut Step) -> Option<()> {
        let (d, n, m) = (w & 31, w >> 5 & 31, w >> 16 & 31);
        let [to, a, b] = [d, n, m].map(|v| [self.d(v), self.h(v)]);
        // mov to and from the high half
        if w & 0xFFFF_FC00 == 0x4E18_1C00 {
            let x = self.x(n);
            step.lines.push(format!("{} = {x}", to[1]));
            return Some(());
        }
        if w & 0xFFFF_FC00 == 0x4E18_3C00 {
            step.lines = self.set(d, a[1].clone(), true);
            return Some(());
        }
        // umaxp of 32-bit parts takes both registers apart, so the low half waits until the high one is read.
        if w & 0xFFE0_FC00 == 0x6EA0_A400 {
            let [low, high] = [&a, &b].map(|v| format!("{} | {} << 32", larger_part(&v[0]), larger_part(&v[1])));
            let kept = self.name("wide".into());
            step.lines = vec![format!("{kept} = {low}"), format!("{} = {high}", to[1]), format!("{} = {kept}", to[0])];
            return Some(());
        }
        for i in 0..2 {
            let (to, a, b) = (&to[i], &a[i], &b[i]);
            let shift = w >> 16 & 127;
            let value = match (w & 0xFFE0_FC00, w & 0xFFFF_FC00) {
                (0x4EE0_8400, _) => format!("{a} + {b}"),
                (0x6EE0_8400, _) => format!("{a} - {b}"),
                (0x4E20_1C00, _) => format!("{a} & {b}"),
                (0x4E60_1C00, _) => format!("{a} & ~{b}"),
                (0x4EA0_1C00, _) if n == m => a.clone(),
                (0x4EA0_1C00, _) => format!("{a} | {b}"),
                (0x6E20_1C00, _) => format!("{a} ^ {b}"),
                // bit: the bits of `a` where `b` has ones
                (0x6EA0_1C00, _) => format!("{to} ^ ({to} ^ {a}) & {b}"),
                (0x4EE0_3400, _) => ones(&format!("{a} > {b}")),
                (0x6EE0_8C00, _) => ones(&format!("{a} == {b}")),
                (0x4E60_D400, _) => float_op(a, "+", b),
                (0x4EE0_D400, _) => float_op(a, "-", b),
                (0x6E60_DC00, _) => float_op(a, "*", b),
                (0x6E60_FC00, _) => float_op(a, "/", b),
                (0x4E60_E400, _) => ones(&floats(a, "==", b)),
                (0x6E60_E400, _) => ones(&floats(a, ">=", b)),
                (0x6EE0_E400, _) => ones(&floats(a, ">", b)),
                (_, 0x4EE0_A800) => ones(&format!("{a} < 0")),
                (_, 0x6EE1_F800) => format!("bits(sqrt(frombits({a})))"),
                _ if w & 0xFFC0_FC00 == 0x4F40_5400 => format!("{a} << {}", shift - 64),
                _ if w & 0xFFC0_FC00 == 0x6F40_0400 => match 128 - shift {
                    64 => "0".into(),
                    by => format!("ushr({a}, {by})"),
                },
                _ => return None,
            };
            step.lines.push(format!("{to} = {value}"));
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Flags, Flow, Lifter};
    use crate::image::{Arch, Image, Os, Segment};
    use std::collections::BTreeSet;

    fn lines(arch: Arch, bytes: &[u8]) -> Option<Vec<String>> {
        all_lines(arch, &[bytes])
    }

    /// The lines of the last of these instructions, which stand one behind the other.
    fn all_lines(arch: Arch, code: &[&[u8]]) -> Option<Vec<String>> {
        let bytes = &code.concat();
        let image = Image {
            arch,
            os: Os::Mac,
            entry: 0,
            segments: vec![Segment { addr: 0, bytes: bytes.to_vec(), size: bytes.len() as u64, executable: true }],
            imports: Vec::new(),
            rebases: Vec::new(),
            text: None,
            function_starts: Vec::new(),
            data_in_code: Vec::new(),
            library: None,
        };
        let mut lifter =
            Lifter { image: &image, base: 0, used: BTreeSet::new(), flags: Flags::Unknown, scanning: false, ours: true, packed: true, helpers: BTreeSet::new() };
        let (mut at, mut last) = (0, Vec::new());
        for one in code {
            let step = lifter.step(at);
            if let Flow::Gap(_) = step.flow {
                return None;
            }
            assert_eq!(step.len, one.len() as u64, "{one:x?}");
            at += step.len;
            last = step.lines;
        }
        Some(last)
    }

    /// What a program that bt builds would hide: a wrong answer here only sends it another way to the same result.
    #[test]
    fn answers_that_a_program_hides() {
        // movmskpd ecx, xmm1
        assert_eq!(lines(Arch::X64, &[0x66, 0x0F, 0x50, 0xC9]).unwrap(), ["rcx = ushr(xmm1, 63) | ushr(high1, 63) << 1"]);
        // pcmpgtd xmm2, xmm3: four comparisons with a sign, of 32 bits each
        assert_eq!(
            lines(Arch::X64, &[0x66, 0x0F, 0x66, 0xD3]).unwrap(),
            ["xmm2", "high2"].map(|x| {
                let y = x.replace('2', "3");
                format!("{x} = (if {x} << 32 > {y} << 32 {{ 0xffffffff }} else {{ 0 }}) | (if {x} >> 32 > {y} >> 32 {{ -0x100000000 }} else {{ 0 }})")
            })
        );
        // shl edx, 3 also clears the upper half
        assert_eq!(lines(Arch::X64, &[0xC1, 0xE2, 0x03]).unwrap(), ["rdx = rdx << 3 & 0xffffffff"]);
    }

    #[test]
    fn cmov_reads_memory_and_knows_what_a_decimal_that_is_no_number_does() {
        let compare: &[u8] = &[0x48, 0x39, 0xD8]; // cmp rax, rbx
        let line = all_lines(Arch::X64, &[compare, &[0x4C, 0x0F, 0x45, 0x4D, 0x90]]); // cmovne r9, [rbp - 112]
        assert_eq!(line.unwrap(), ["r9 = if ca != cb { peek64(rbp - 112) } else { r9 }"]);
        // ucomisd says "equal" when one of the two is not a number.
        let floats: &[u8] = &[0x66, 0x0F, 0x2E, 0xC1];
        let less = "frombits(ca) < frombits(cb) or frombits(ca) > frombits(cb)";
        let line = all_lines(Arch::X64, &[floats, &[0x48, 0x0F, 0x44, 0xC3]]); // cmove rax, rbx
        assert_eq!(line.unwrap(), [format!("rax = if not ({less}) {{ rbx }} else {{ rax }}")]);
        let line = all_lines(Arch::X64, &[floats, &[0x48, 0x0F, 0x45, 0xC3]]); // cmovne rax, rbx
        assert_eq!(line.unwrap(), [format!("rax = if {less} {{ rbx }} else {{ rax }}")]);
    }

    /// Only a program that bt built is known to ask before it uses AVX2.
    #[test]
    fn avx2_in_another_program_is_reported() {
        let code = [0xC5, 0xFD, 0x58, 0xC1, 0xC3]; // vaddpd ymm0, ymm0, ymm1; ret
        let image = |code: &[u8]| Image {
            arch: Arch::X64,
            os: Os::Linux,
            entry: 0x1000,
            segments: vec![Segment { addr: 0x1000, bytes: code.to_vec(), size: code.len() as u64, executable: true }],
            imports: Vec::new(),
            rebases: Vec::new(),
            text: Some((0x1000, 0x1000 + code.len() as u64)),
            function_starts: Vec::new(),
            data_in_code: Vec::new(),
            library: None,
        };
        let note = "// It stops with a message if it gets as far as any of these:";
        assert!(super::super::lift(&image(&code), "p", false).unwrap().contains(note));
        assert!(!super::super::lift(&image(&code), "p", true).unwrap().contains(note));
    }

    /// Forms that bt does not write are refused, not guessed at.
    #[test]
    fn other_forms_are_left_untranslated() {
        for bytes in [
            &[0x66, 0x0F, 0xC2, 0xC1, 0x04][..], // cmpneqpd
            &[0x66, 0x0F, 0x73, 0xD8, 0x04],     // psrldq, which moves bytes
            &[0x66, 0x0F, 0x58, 0x07],           // addpd from memory
        ] {
            assert_eq!(lines(Arch::X64, bytes), None, "{bytes:x?}");
        }
    }
}
