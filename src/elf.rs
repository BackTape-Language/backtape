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

/// A shared object Python can `dlopen`.
pub fn write_library(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    shared(code, module, arm, fixup, None)
}

/// A `.so` a C program can also link against, under the name `file`: a linker wants section
/// headers, a name, and the libraries it needs.
pub fn write_shared(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout), file: &str) -> Vec<u8> {
    shared(code, module, arm, fixup, Some(file))
}

fn shared(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout), soname: Option<&str>) -> Vec<u8> {
    let imports = &module.imports;
    let exports = module.exports.len();
    let nsyms = 1 + exports + imports.len();

    let mut names = vec![0u8];
    let mut name = |s: &str| {
        let at = names.len() as u32;
        names.extend_from_slice(s.as_bytes());
        names.push(0);
        at
    };
    let mut symbols: Vec<(u32, u8, u16, u64)> = vec![(0, 0, 0, 0)]; // name, info, section, value
    // Global functions; where each one is, is filled in below. Section 5 is .text.
    symbols.extend(module.exports.iter().map(|e| (name(&e.0), 0x12, 5, 0)));
    symbols.extend(imports.iter().map(|i| (name(&i.symbol), 0x12, 0, 0)));
    let needed: Vec<u32> = match soname {
        Some(_) => ["libc.so.6", "libpthread.so.0"].into_iter().map(&mut name).collect(),
        None => Vec::new(),
    };
    let soname_at = soname.map(&mut name);
    let names_size = names.len() as u64;

    let hash_off = 64 + 4 * 56u64;
    let sym_off = (hash_off + 4 * (3 + nsyms as u64)).next_multiple_of(8);
    let str_off = sym_off + 24 * nsyms as u64;
    let rela_off = (str_off + names_size).next_multiple_of(8);
    let text_off = (rela_off + 24 * imports.len() as u64).next_multiple_of(16);
    let data_off = (text_off + code.text.len() as u64).next_multiple_of(16);
    let end = data_off + module.data.len() as u64;

    // The writable part starts on its own page in memory but follows straight on in the file.
    let dyn_at = end.next_multiple_of(16);
    let dyn_off = end.next_multiple_of(PAGE) + dyn_at % PAGE;
    let gap = dyn_off - dyn_at;
    let mut entries: Vec<(u64, u64)> = vec![
        (4, hash_off),
        (5, str_off),
        (6, sym_off),
        (10, names_size),
        (11, 24),
        (7, rela_off),
        (8, 24 * imports.len() as u64),
        (9, 24),
        (30, 8), // DF_BIND_NOW: every import is filled before the module runs
    ];
    entries.extend(needed.iter().map(|&at| (1, at as u64)));
    entries.extend(soname_at.map(|at| (14, at as u64)));
    entries.push((0, 0));
    let dyn_size = 16 * entries.len() as u64;
    let got_off = dyn_off + dyn_size;
    let file_end = got_off + 8 * imports.len() as u64;
    let bss_addr = file_end.next_multiple_of(16);
    let imports_at: Vec<u64> = (0..imports.len() as u64).map(|i| got_off + 8 * i).collect();
    fixup(code, &Layout { text: text_off, data: data_off, bss: bss_addr, imports: imports_at });
    for (symbol, (_, func)) in symbols[1..].iter_mut().zip(&module.exports) {
        symbol.3 = text_off + code.starts[*func] as u64;
    }

    // Section headers: name, type, flags, address, size, link, info, entry size. All but .bss and
    // the last are where their address says.
    let mut section_names = vec![0u8];
    let mut sections: Vec<[u64; 8]> = vec![[0; 8]];
    if soname.is_some() {
        let mut section = |label: &str, kind: u64, flags: u64, at: u64, size: u64, link: u64, info: u64, each: u64| {
            sections.push([section_names.len() as u64, kind, flags, at, size, link, info, each]);
            section_names.extend_from_slice(label.as_bytes());
            section_names.push(0);
        };
        section(".hash", 5, 2, hash_off, 4 * (3 + nsyms as u64), 2, 0, 4);
        section(".dynsym", 11, 2, sym_off, 24 * nsyms as u64, 3, 1, 24);
        section(".dynstr", 3, 2, str_off, names_size, 0, 0, 0);
        section(".rela.dyn", 4, 2, rela_off, 24 * imports.len() as u64, 2, 0, 24);
        section(".text", 1, 6, text_off, code.text.len() as u64, 0, 0, 0);
        section(".rodata", 1, 2, data_off, module.data.len() as u64, 0, 0, 0);
        section(".dynamic", 6, 3, dyn_off, dyn_size, 3, 0, 16);
        section(".got", 1, 3, got_off, 8 * imports.len() as u64, 0, 0, 8);
        section(".bss", 8, 3, bss_addr, module.bss as u64, 0, 0, 0);
        let label = b".shstrtab\0";
        let size = (section_names.len() + label.len()) as u64;
        sections.push([section_names.len() as u64, 3, 0, 0, size, 0, 0, 0]);
        section_names.extend_from_slice(label);
    }
    let names_at = file_end - gap;
    let headers_at = (names_at + section_names.len() as u64).next_multiple_of(8);
    let (shoff, shentsize, shnum) = match soname {
        Some(_) => (headers_at, 64u16, sections.len() as u16),
        None => (0, 0, 0),
    };

    let mut out: Vec<u8> = Vec::with_capacity((file_end - gap) as usize);
    let put = |out: &mut Vec<u8>, bytes: &[u8]| out.extend_from_slice(bytes);
    put(&mut out, b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    put(&mut out, &3u16.to_le_bytes()); // shared object
    put(&mut out, &(if arm { 183u16 } else { 62 }).to_le_bytes());
    put(&mut out, &1u32.to_le_bytes());
    put(&mut out, &0u64.to_le_bytes()); // no entry point
    put(&mut out, &64u64.to_le_bytes()); // program headers
    put(&mut out, &shoff.to_le_bytes()); // section headers
    put(&mut out, &0u32.to_le_bytes());
    for v in [64u16, 56, 4, shentsize, shnum, shnum.saturating_sub(1)] {
        put(&mut out, &v.to_le_bytes());
    }
    let segment = |out: &mut Vec<u8>, kind: u32, flags: u32, offset: u64, at: u64, filesz: u64, memsz: u64, align: u64| {
        put(out, &kind.to_le_bytes());
        put(out, &flags.to_le_bytes());
        for v in [offset, at, at, filesz, memsz, align] {
            put(out, &v.to_le_bytes());
        }
    };
    segment(&mut out, 1, 5, 0, 0, end, end, PAGE); // headers, tables, code, constants
    segment(&mut out, 1, 6, dyn_at, dyn_off, file_end - dyn_off, bss_addr - dyn_off + module.bss as u64, PAGE);
    segment(&mut out, 2, 6, dyn_at, dyn_off, dyn_size, dyn_size, 8); // the dynamic section
    segment(&mut out, 0x6474_e551, 6, 0, 0, 0, 0, 16); // stack is not executable

    // Symbol lookup by name: a single bucket, whose chain runs through the exports.
    let words = [1u32, nsyms as u32, 1];
    out.resize(hash_off as usize, 0);
    words.iter().for_each(|w| put(&mut out, &w.to_le_bytes()));
    for i in 0..nsyms {
        let next = if i >= 1 && i < exports { i as u32 + 1 } else { 0 };
        put(&mut out, &next.to_le_bytes());
    }
    out.resize(sym_off as usize, 0);
    for (n, info, section, value) in &symbols {
        put(&mut out, &n.to_le_bytes());
        put(&mut out, &[*info, 0]);
        put(&mut out, &section.to_le_bytes());
        put(&mut out, &value.to_le_bytes());
        put(&mut out, &0u64.to_le_bytes());
    }
    put(&mut out, &names);
    out.resize(rela_off as usize, 0);
    let glob_dat: u64 = if arm { 1025 } else { 6 };
    for i in 0..imports.len() as u64 {
        put(&mut out, &(got_off + 8 * i).to_le_bytes());
        put(&mut out, &((i + 1 + exports as u64) << 32 | glob_dat).to_le_bytes());
        put(&mut out, &0u64.to_le_bytes());
    }
    out.resize(text_off as usize, 0);
    put(&mut out, &code.text);
    out.resize(data_off as usize, 0);
    put(&mut out, &module.data);

    out.resize(dyn_at as usize, 0);
    for (tag, value) in entries {
        put(&mut out, &tag.to_le_bytes());
        put(&mut out, &value.to_le_bytes());
    }
    out.resize((file_end - gap) as usize, 0);
    if soname.is_some() {
        put(&mut out, &section_names);
        out.resize(headers_at as usize, 0);
        for [name, kind, flags, at, size, link, info, each] in sections {
            put(&mut out, &(name as u32).to_le_bytes());
            put(&mut out, &(kind as u32).to_le_bytes());
            let offset = match kind {
                3 if flags == 0 => names_at,
                _ if at >= dyn_off => at.min(file_end) - gap,
                _ => at,
            };
            for v in [flags, at, offset, size] {
                put(&mut out, &v.to_le_bytes());
            }
            put(&mut out, &(link as u32).to_le_bytes());
            put(&mut out, &(info as u32).to_le_bytes());
            put(&mut out, &(if kind == 0 { 0u64 } else { 8 }).to_le_bytes());
            put(&mut out, &each.to_le_bytes());
        }
    }
    out
}
