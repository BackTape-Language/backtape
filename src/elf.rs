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

/// A shared object Python can `dlopen`. It offers one function, `PyInit_<name>`, and asks the loader
/// to fill one slot per import from whatever is already loaded (Python itself, and the C library
/// Python links to), so it names no library file. Addresses start at 0: the loader moves it.
pub fn write_library(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    let (export, func) = module.exports.first().expect("a module offers one symbol");
    let imports = &module.imports;
    let nsyms = 2 + imports.len();

    let mut names = vec![0u8];
    let mut name = |s: &str| {
        let at = names.len() as u32;
        names.extend_from_slice(s.as_bytes());
        names.push(0);
        at
    };
    let mut symbols: Vec<(u32, u8, u16, u64)> = vec![(0, 0, 0, 0)]; // name, info, section, value
    symbols.push((name(export), 0x12, 1, 0)); // global function, value filled in below
    symbols.extend(imports.iter().map(|i| (name(&i.symbol), 0x12, 0, 0)));
    let names_size = names.len() as u64;

    let hash_off = 64 + 4 * 56u64;
    let sym_off = (hash_off + 4 * (3 + nsyms as u64)).next_multiple_of(8);
    let str_off = sym_off + 24 * nsyms as u64;
    let rela_off = (str_off + names_size).next_multiple_of(8);
    let text_off = (rela_off + 24 * imports.len() as u64).next_multiple_of(16);
    let data_off = (text_off + code.text.len() as u64).next_multiple_of(16);
    let end = data_off + module.data.len() as u64;

    let dyn_off = end.next_multiple_of(PAGE);
    let dyn_size = 16 * 10u64;
    let got_off = dyn_off + dyn_size;
    let file_end = got_off + 8 * imports.len() as u64;
    let bss_addr = file_end.next_multiple_of(16);
    let imports_at: Vec<u64> = (0..imports.len() as u64).map(|i| got_off + 8 * i).collect();
    fixup(code, &Layout { text: text_off, data: data_off, bss: bss_addr, imports: imports_at });
    symbols[1].3 = text_off + code.starts[*func] as u64;

    let mut out: Vec<u8> = Vec::with_capacity(file_end as usize);
    let put = |out: &mut Vec<u8>, bytes: &[u8]| out.extend_from_slice(bytes);
    put(&mut out, b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    put(&mut out, &3u16.to_le_bytes()); // shared object
    put(&mut out, &(if arm { 183u16 } else { 62 }).to_le_bytes());
    put(&mut out, &1u32.to_le_bytes());
    put(&mut out, &0u64.to_le_bytes()); // no entry point
    put(&mut out, &64u64.to_le_bytes()); // program headers
    put(&mut out, &0u64.to_le_bytes()); // no section headers
    put(&mut out, &0u32.to_le_bytes());
    for v in [64u16, 56, 4, 64, 0, 0] {
        put(&mut out, &v.to_le_bytes());
    }
    let segment = |out: &mut Vec<u8>, kind: u32, flags: u32, at: u64, filesz: u64, memsz: u64, align: u64| {
        put(out, &kind.to_le_bytes());
        put(out, &flags.to_le_bytes());
        for v in [at, at, at, filesz, memsz, align] {
            put(out, &v.to_le_bytes());
        }
    };
    segment(&mut out, 1, 5, 0, end, end, PAGE); // headers, tables, code, constants
    segment(&mut out, 1, 6, dyn_off, file_end - dyn_off, bss_addr - dyn_off + module.bss as u64, PAGE);
    segment(&mut out, 2, 6, dyn_off, dyn_size, dyn_size, 8); // the dynamic section
    segment(&mut out, 0x6474_e551, 6, 0, 0, 0, 16); // stack is not executable

    // Symbol lookup by name: one bucket holds the export, nothing else is ever looked up.
    let words = [1u32, nsyms as u32, 1];
    out.resize(hash_off as usize, 0);
    words.iter().for_each(|w| put(&mut out, &w.to_le_bytes()));
    out.extend(std::iter::repeat_n(0u8, 4 * nsyms));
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
        put(&mut out, &((i + 2) << 32 | glob_dat).to_le_bytes());
        put(&mut out, &0u64.to_le_bytes());
    }
    out.resize(text_off as usize, 0);
    put(&mut out, &code.text);
    out.resize(data_off as usize, 0);
    put(&mut out, &module.data);

    out.resize(dyn_off as usize, 0);
    // hash, string table, symbol table, relocations, and that they are in the file's image
    let entries: [(u64, u64); 10] = [
        (4, hash_off),
        (5, str_off),
        (6, sym_off),
        (10, names_size),
        (11, 24),
        (7, rela_off),
        (8, 24 * imports.len() as u64),
        (9, 24),
        (30, 8), // DF_BIND_NOW: every import is filled before the module runs
        (0, 0),
    ];
    for (tag, value) in entries {
        put(&mut out, &tag.to_le_bytes());
        put(&mut out, &value.to_le_bytes());
    }
    out.resize(file_end as usize, 0);
    out
}
