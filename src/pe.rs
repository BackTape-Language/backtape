//! Writes a Windows console executable.

use crate::ir::Module;
use crate::native::{Code, Layout};

const BASE: u64 = 0x1_4000_0000;
const LIBRARY_BASE: u64 = 0x1_8000_0000;
const SECTION: u32 = 0x1000;
const FILE: u32 = 0x200;

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn put64(out: &mut Vec<u8>, values: &[u64]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn dll(lib: &str) -> String {
    // Python's stable interface lives in python3.dll whatever the version.
    if lib == "python" {
        "python3.dll".into()
    } else if lib.to_ascii_lowercase().ends_with(".dll") {
        lib.into()
    } else {
        format!("{lib}.dll")
    }
}

/// The import directory, its name tables and the address table, placed at `rva`.
/// Returns the bytes, the address of each import's slot, and the (start, size) of the address
/// table and of the directory.
fn imports(module: &Module, rva: u32, base: u64) -> (Vec<u8>, Vec<u64>, (u32, u32), (u32, u32)) {
    let mut libs: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, x) in module.imports.iter().enumerate() {
        let name = dll(&x.lib);
        match libs.iter_mut().find(|l| l.0 == name) {
            Some(l) => l.1.push(i),
            None => libs.push((name, vec![i])),
        }
    }
    let table: u32 = libs.iter().map(|l| 8 * (l.1.len() as u32 + 1)).sum();
    let directory = 20 * (libs.len() as u32 + 1);
    // Layout: address table, lookup table, directory, then names.
    let lookup_at = table;
    let directory_at = lookup_at + table;
    let names_at = directory_at + directory;

    let mut names = Vec::new();
    let mut slots = vec![0u64; module.imports.len()];
    let mut thunks = Vec::new();
    let mut descriptors = Vec::new();
    for (lib, members) in &libs {
        let first = thunks.len() as u32 * 8;
        for &i in members {
            slots[i] = base + (rva + thunks.len() as u32 * 8) as u64;
            thunks.push((rva + names_at + names.len() as u32) as u64);
            names.extend_from_slice(&[0, 0]); // hint
            names.extend_from_slice(module.imports[i].symbol.as_bytes());
            names.push(0);
            if names.len() % 2 != 0 {
                names.push(0);
            }
        }
        thunks.push(0);
        let name_at = rva + names_at + names.len() as u32;
        names.extend_from_slice(lib.as_bytes());
        names.push(0);
        if names.len() % 2 != 0 {
            names.push(0);
        }
        put32(&mut descriptors, &[rva + lookup_at + first, 0, 0, name_at, rva + first]);
    }
    descriptors.resize(directory as usize, 0);
    let mut out = Vec::new();
    put64(&mut out, &thunks);
    put64(&mut out, &thunks);
    out.extend_from_slice(&descriptors);
    out.extend_from_slice(&names);
    (out, slots, (rva, table), (rva + directory_at, directory))
}

pub fn write(code: &mut Code, module: &Module, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    image(code, module, fixup, false)
}

/// A DLL Python can load as an extension module. It exports `PyInit_<name>`, imports what it
/// needs from `python3.dll`, and carries an empty relocation table: that is what lets Windows
/// put it anywhere, as it must when two modules (or anything else) want the same address.
pub fn write_library(code: &mut Code, module: &Module, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    image(code, module, fixup, true)
}

/// The export directory for one function, placed at `rva`.
fn exports(name: &str, file: &str, function: u32, rva: u32) -> Vec<u8> {
    let tables = rva + 40;
    let strings = tables + 4 + 4 + 2 + 2; // one function, one name, one ordinal, padding
    let mut out = Vec::new();
    put32(&mut out, &[0, 0, 0]);
    put32(&mut out, &[strings + name.len() as u32 + 1, 1, 1, 1]);
    put32(&mut out, &[tables, tables + 4, tables + 8]);
    put32(&mut out, &[function, strings]);
    put16(&mut out, 0);
    put16(&mut out, 0);
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(file.as_bytes());
    out.push(0);
    out
}

fn image(code: &mut Code, module: &Module, fixup: fn(&mut Code, &Layout), library: bool) -> Vec<u8> {
    let base = if library { LIBRARY_BASE } else { BASE };
    let headers = FILE * 2; // enough for four section headers
    let text_rva = SECTION;
    let rdata_rva = (text_rva + code.text.len() as u32).next_multiple_of(SECTION);
    // Constants first, then everything the loader needs for imports.
    let data_len = (module.data.len() as u32).next_multiple_of(16);
    let (table, slots, iat, directory) = imports(module, rdata_rva + data_len, base);
    let exports_rva = (rdata_rva + data_len + table.len() as u32).next_multiple_of(4);
    let exported = match module.exports.first().filter(|_| library) {
        Some((name, func)) => exports(name, &format!("{name}.pyd"), text_rva + code.starts[*func] as u32, exports_rva),
        None => Vec::new(),
    };
    let rdata_len = if library { exports_rva - rdata_rva + exported.len() as u32 } else { data_len + table.len() as u32 };
    let bss_rva = (rdata_rva + rdata_len.max(1)).next_multiple_of(SECTION);
    let reloc_rva = (bss_rva + module.bss).next_multiple_of(SECTION);
    let image_size = if library { reloc_rva + SECTION } else { (bss_rva + module.bss).next_multiple_of(SECTION) };
    let text_raw = (code.text.len() as u32).next_multiple_of(FILE);
    let rdata_raw = rdata_len.next_multiple_of(FILE);

    fixup(
        code,
        &Layout {
            text: base + text_rva as u64,
            data: base + rdata_rva as u64,
            bss: base + bss_rva as u64,
            imports: slots,
        },
    );

    let mut out = vec![0; 64];
    out[..2].copy_from_slice(b"MZ");
    out[60] = 64;
    out.extend_from_slice(b"PE\0\0");
    put16(&mut out, 0x8664);
    put16(&mut out, if library { 4 } else { 3 });
    put32(&mut out, &[0, 0, 0]);
    put16(&mut out, 240);
    // Executable, large addresses; a DLL keeps its relocations, a program has none.
    put16(&mut out, if library { 0x2022 } else { 0x0023 });
    put16(&mut out, 0x020B);
    put16(&mut out, 0x0001);
    put32(&mut out, &[text_raw, rdata_raw, module.bss, if library { 0 } else { text_rva }, text_rva]);
    put64(&mut out, &[base]);
    put32(&mut out, &[SECTION, FILE]);
    for v in [6u16, 0, 0, 0, 6, 0] {
        put16(&mut out, v);
    }
    put32(&mut out, &[0, image_size, headers, 0]);
    put16(&mut out, 3); // console
    // No-execute stack; a DLL can also be moved, anywhere in the address space.
    put16(&mut out, if library { 0x0160 } else { 0x8100 });
    put64(&mut out, &[64 << 20, 0x1000, 1 << 20, 0x1000]);
    put32(&mut out, &[0, 16]);
    for entry in 0..16 {
        match entry {
            0 if library => put32(&mut out, &[exports_rva, exported.len() as u32]),
            1 => put32(&mut out, &[directory.0, directory.1]),
            5 if library => put32(&mut out, &[reloc_rva, 12]),
            12 => put32(&mut out, &[iat.0, iat.1]),
            _ => put32(&mut out, &[0, 0]),
        }
    }
    let mut section = |name: &[u8; 8], size: u32, rva: u32, raw: u32, at: u32, flags: u32| {
        out.extend_from_slice(name);
        put32(&mut out, &[size, rva, raw, at, 0, 0, 0, flags]);
    };
    section(b".text\0\0\0", code.text.len() as u32, text_rva, text_raw, headers, 0x6000_0020);
    section(b".rdata\0\0", rdata_len, rdata_rva, rdata_raw, headers + text_raw, 0x4000_0040);
    section(b".bss\0\0\0\0", module.bss, bss_rva, 0, 0, 0xC000_0080);
    let reloc_at = headers + text_raw + rdata_raw;
    if library {
        section(b".reloc\0\0", 12, reloc_rva, FILE, reloc_at, 0x4200_0040);
    }
    out.resize(headers as usize, 0);
    out.extend_from_slice(&code.text);
    out.resize((headers + text_raw) as usize, 0);
    out.extend_from_slice(&module.data);
    out.resize((headers + text_raw + data_len) as usize, 0);
    out.extend_from_slice(&table);
    if library {
        out.resize((headers + text_raw + (exports_rva - rdata_rva)) as usize, 0);
        out.extend_from_slice(&exported);
    }
    out.resize((headers + text_raw + rdata_raw) as usize, 0);
    if library {
        // One block, for the first page, holding nothing but padding: no address needs fixing.
        put32(&mut out, &[text_rva, 12]);
        put16(&mut out, 0);
        put16(&mut out, 0);
        out.resize((reloc_at + FILE) as usize, 0);
    }
    out
}
