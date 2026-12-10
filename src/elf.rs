//! Writes a static ELF executable: no libraries, no dynamic loader.

use crate::ir::Module;
use crate::native::{Code, Layout};

const BASE: u64 = 0x40_0000;
const PAGE: u64 = 0x1_0000;

pub fn write(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    let text_off = (64u64 + 3 * 56).next_multiple_of(16);
    let data_off = (text_off + code.text.len() as u64).next_multiple_of(16);
    let end = data_off + module.data.len() as u64;
    let bss_addr = (BASE + end).next_multiple_of(PAGE);
    fixup(code, &Layout { text: BASE + text_off, data: BASE + data_off, bss: bss_addr, imports: Vec::new() });

    let mut out = Vec::with_capacity(end as usize);
    out.extend_from_slice(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    out.extend_from_slice(&2u16.to_le_bytes()); // executable
    out.extend_from_slice(&(if arm { 183u16 } else { 62 }).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(BASE + text_off).to_le_bytes()); // entry
    out.extend_from_slice(&64u64.to_le_bytes()); // program headers
    out.extend_from_slice(&0u64.to_le_bytes()); // no section headers
    out.extend_from_slice(&0u32.to_le_bytes());
    for v in [64u16, 56, 3, 64, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let mut segment = |kind: u32, flags: u32, vaddr: u64, filesz: u64, memsz: u64, align: u64| {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        for v in [0, vaddr, vaddr, filesz, memsz, align] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    };
    segment(1, 5, BASE, end, end, PAGE); // code and constants
    segment(1, 6, bss_addr, 0, module.bss as u64, PAGE); // zeroed memory
    segment(0x6474_e551, 6, 0, 0, 0, 16); // stack is not executable
    out.resize(text_off as usize, 0);
    out.extend_from_slice(&code.text);
    out.resize(data_off as usize, 0);
    out.extend_from_slice(&module.data);
    out
}
