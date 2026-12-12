//! Writes a signed Mach-O executable.

use crate::ir::Module;
use crate::native::{Code, Layout};
use crate::sha256::sha256;

const BASE: u64 = 0x1_0000_0000;

fn u32s(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn u64s(out: &mut Vec<u8>, values: &[u64]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn name16(out: &mut Vec<u8>, name: &str) {
    let mut b = [0u8; 16];
    b[..name.len()].copy_from_slice(name.as_bytes());
    out.extend_from_slice(&b);
}

fn pad(out: &mut Vec<u8>, to: usize) {
    while out.len() % to != 0 {
        out.push(0);
    }
}

fn uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        out.push(if v == 0 { b } else { b | 0x80 });
        if v == 0 {
            return;
        }
    }
}

fn dylib_path(lib: &str) -> String {
    match lib {
        "libSystem" | "libc" | "c" => "/usr/lib/libSystem.B.dylib".into(),
        "libobjc" => "/usr/lib/libobjc.A.dylib".into(),
        "Metal" | "CoreGraphics" | "Foundation" | "CoreFoundation" => {
            format!("/System/Library/Frameworks/{lib}.framework/{lib}")
        }
        path if path.contains('/') => path.into(),
        name => format!("/usr/lib/lib{}.dylib", name.strip_prefix("lib").unwrap_or(name)),
    }
}

struct Section {
    name: &'static str,
    addr: u64,
    size: u64,
    offset: u32,
    align: u32,
    flags: u32,
}

#[allow(clippy::too_many_arguments)]
fn segment(out: &mut Vec<u8>, name: &str, vm: (u64, u64), file: (u64, u64), prot: u32, flags: u32, sections: &[Section]) {
    u32s(out, &[0x19, 72 + 80 * sections.len() as u32]);
    name16(out, name);
    u64s(out, &[vm.0, vm.1, file.0, file.1]);
    u32s(out, &[prot, prot, sections.len() as u32, flags]);
    for s in sections {
        name16(out, s.name);
        name16(out, name);
        u64s(out, &[s.addr, s.size]);
        u32s(out, &[s.offset, s.align, 0, 0, s.flags, 0, 0, 0]);
    }
}

pub fn write(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    image(code, module, arm, fixup, false)
}

/// A bundle Python can `dlopen`: the module's exports are found through an export trie, and names
/// from the `python` library are looked up in whatever process loads it.
pub fn write_library(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout)) -> Vec<u8> {
    image(code, module, arm, fixup, true)
}

/// The export trie for exactly one symbol, which is all a module has.
fn export_trie(symbol: &str, address: u64) -> Vec<u8> {
    let mut node = Vec::new();
    uleb(&mut node, 0); // flags
    uleb(&mut node, address);
    let mut child = Vec::new();
    uleb(&mut child, node.len() as u64);
    child.extend_from_slice(&node);
    child.push(0); // no further children
    let edge = symbol.len() + 1;
    let mut at = 2 + edge + 1;
    let mut root = Vec::new();
    loop {
        root.clear();
        root.extend_from_slice(&[0, 1]); // not a symbol itself, one child
        root.extend_from_slice(symbol.as_bytes());
        root.push(0);
        uleb(&mut root, at as u64);
        if root.len() == at {
            break;
        }
        at = root.len();
    }
    root.extend_from_slice(&child);
    root
}

fn image(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout), library: bool) -> Vec<u8> {
    let base: u64 = if library { 0 } else { BASE };
    let exports = &module.exports;
    assert!(!library || exports.len() == 1, "a module offers exactly one symbol");
    let page: u64 = if arm { 0x4000 } else { 0x1000 };
    // libSystem must be linked even when nothing in it is called.
    let mut dylibs = vec![dylib_path("libSystem")];
    // Library "python" is nowhere in particular: ordinal 0 stands for "look in every image".
    let ordinals: Vec<usize> = module
        .imports
        .iter()
        .map(|i| {
            if i.lib == "python" {
                return 0;
            }
            let path = dylib_path(&i.lib);
            let at = dylibs.iter().position(|d| *d == path).unwrap_or_else(|| {
                dylibs.push(path);
                dylibs.len() - 1
            });
            at + 1
        })
        .collect();

    let dylib_bytes: usize = dylibs.iter().map(|d| 24 + (d.len() + 1).next_multiple_of(8)).sum();
    // pagezero, text (2 sections), data_const (1), data (1), linkedit, then the other commands.
    // A library has no pagezero, no dynamic linker to name and no entry point.
    let cmds_size = (if library { 0 } else { 72 + 32 + 24 })
        + (72 + 160) + (72 + 80) + (72 + 80) + 72 + 48 + 24 + 80 + 24 + 24 + dylib_bytes + 16;
    let ncmds = (if library { 4 + 5 } else { 5 + 7 }) + dylibs.len() as u32 + 1;
    let text_off = (32 + cmds_size).next_multiple_of(16) as u64;
    let data_off = (text_off + code.text.len() as u64).next_multiple_of(16);
    let text_size = (data_off + module.data.len() as u64).next_multiple_of(page);
    let got_size = (module.imports.len() as u64 * 8).next_multiple_of(page).max(page);
    let bss_size = (module.bss as u64).next_multiple_of(page);
    let got_addr = base + text_size;
    let bss_addr = got_addr + got_size;
    let link_addr = bss_addr + bss_size;
    let link_off = text_size + got_size;

    let layout = Layout {
        text: base + text_off,
        data: base + data_off,
        bss: bss_addr,
        imports: (0..module.imports.len() as u64).map(|i| got_addr + 8 * i).collect(),
    };
    fixup(code, &layout);

    // __LINKEDIT: binding instructions, symbols, indirect table, strings.
    let mut link = Vec::new();
    for (i, import) in module.imports.iter().enumerate() {
        link.push(if ordinals[i] == 0 { 0x3E } else { 0x10 | ordinals[i] as u8 }); // -2: flat lookup
        link.push(0x40);
        if import.lib == "python" {
            link.push(b'_');
        }
        link.extend_from_slice(import.symbol.as_bytes());
        link.push(0);
        link.push(0x51);
        link.push(if library { 0x71 } else { 0x72 }); // __DATA_CONST follows __TEXT (and __PAGEZERO)
        uleb(&mut link, 8 * i as u64);
        link.push(0x90);
    }
    link.push(0);
    pad(&mut link, 8);
    let bind_size = link.len() as u32;
    let trie_at = link.len();
    let mut strings = vec![b' ', 0];
    let mut symbols = Vec::new();
    if let Some((name, func)) = exports.first().filter(|_| library) {
        let name = format!("_{name}");
        link.extend_from_slice(&export_trie(&name, text_off + code.starts[*func] as u64));
        pad(&mut link, 8);
        u32s(&mut symbols, &[strings.len() as u32]);
        symbols.extend_from_slice(&[0x0F, 1, 0, 0]); // defined in section 1, external
        u64s(&mut symbols, &[base + text_off + code.starts[*func] as u64]);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
    }
    let trie_size = (link.len() - trie_at) as u32;
    let defined = symbols.len() as u32 / 16;
    let symoff = link.len();
    link.extend_from_slice(&symbols);
    for (i, import) in module.imports.iter().enumerate() {
        u32s(&mut link, &[strings.len() as u32]);
        // Undefined and external; "python" names are looked up everywhere (0xFE).
        link.extend_from_slice(&[1, 0]);
        let ordinal = if ordinals[i] == 0 { 0xFE } else { ordinals[i] as u16 };
        link.extend_from_slice(&(ordinal << 8).to_le_bytes());
        u64s(&mut link, &[0]);
        if import.lib == "python" {
            strings.push(b'_');
        }
        strings.extend_from_slice(import.symbol.as_bytes());
        strings.push(0);
    }
    let indirect = link.len();
    for i in 0..module.imports.len() {
        u32s(&mut link, &[i as u32 + defined]);
    }
    pad(&mut link, 8);
    let stroff = link.len();
    pad(&mut strings, 8);
    link.extend_from_slice(&strings);
    pad(&mut link, 16);

    let code_limit = link_off + link.len() as u64;
    let ident = b"backtape\0";
    let slots = code_limit.div_ceil(4096) as u32;
    let directory = 88 + ident.len() as u32 + 32 * slots;
    let sig_size = 20 + directory;
    let link_file = link.len() as u64 + sig_size as u64;

    let mut out = Vec::with_capacity((link_off + link_file) as usize);
    let cpu = if arm { (0x0100_000C, 0) } else { (0x0100_0007, 3) };
    let (filetype, flags) = if library { (8, 0x84) } else { (2, 0x0020_0085) };
    u32s(&mut out, &[0xfeed_facf, cpu.0, cpu.1, filetype, ncmds, cmds_size as u32, flags, 0]);
    if !library {
        segment(&mut out, "__PAGEZERO", (0, BASE), (0, 0), 0, 0, &[]);
    }
    segment(
        &mut out,
        "__TEXT",
        (base, text_size),
        (0, text_size),
        5,
        0,
        &[
            Section {
                name: "__text",
                addr: base + text_off,
                size: code.text.len() as u64,
                offset: text_off as u32,
                align: 4,
                flags: 0x8000_0400,
            },
            Section {
                name: "__const",
                addr: base + data_off,
                size: module.data.len() as u64,
                offset: data_off as u32,
                align: 3,
                flags: 0,
            },
        ],
    );
    segment(
        &mut out,
        "__DATA_CONST",
        (got_addr, got_size),
        (text_size, got_size),
        3,
        0x10,
        &[Section {
            name: "__got",
            addr: got_addr,
            size: module.imports.len() as u64 * 8,
            offset: text_size as u32,
            align: 3,
            flags: 6,
        }],
    );
    segment(
        &mut out,
        "__DATA",
        (bss_addr, bss_size),
        (0, 0),
        3,
        0,
        &[Section { name: "__bss", addr: bss_addr, size: module.bss as u64, offset: 0, align: 4, flags: 1 }],
    );
    segment(&mut out, "__LINKEDIT", (link_addr, link_file.next_multiple_of(page)), (link_off, link_file), 1, 0, &[]);

    let at = |o: usize| (link_off as usize + o) as u32;
    let n = module.imports.len() as u32;
    let export = if library { (at(trie_at), trie_size) } else { (0, 0) };
    u32s(&mut out, &[0x8000_0022, 48, 0, 0, at(0), bind_size, 0, 0, 0, 0, export.0, export.1]);
    u32s(&mut out, &[0x2, 24, at(symoff), n + defined, at(stroff), strings.len() as u32]);
    u32s(&mut out, &[0xB, 80, 0, 0, 0, defined, defined, n, 0, 0, 0, 0, 0, 0, at(indirect), n, 0, 0, 0, 0]);
    if !library {
        u32s(&mut out, &[0xE, 32, 12]);
        out.extend_from_slice(b"/usr/lib/dyld\0\0\0\0\0\0\0");
    }
    u32s(&mut out, &[0x1B, 24]);
    out.extend_from_slice(&sha256(&code.text)[..16]);
    u32s(&mut out, &[0x32, 24, 1, 0x000C_0000, 0x000E_0000, 0]);
    if !library {
        u32s(&mut out, &[0x8000_0028, 24]);
        u64s(&mut out, &[text_off, 64 << 20]);
    }
    for path in &dylibs {
        let len = 24 + (path.len() + 1).next_multiple_of(8);
        u32s(&mut out, &[0xC, len as u32, 24, 2, 0x0001_0000, 0x0001_0000]);
        out.extend_from_slice(path.as_bytes());
        out.resize(out.len() + len - 24 - path.len(), 0);
    }
    u32s(&mut out, &[0x1D, 16, code_limit as u32, sig_size]);
    assert_eq!(out.len(), 32 + cmds_size, "load command sizes");

    out.resize(text_off as usize, 0);
    out.extend_from_slice(&code.text);
    out.resize(data_off as usize, 0);
    out.extend_from_slice(&module.data);
    out.resize(link_off as usize, 0);
    out.extend_from_slice(&link);

    // The signature: a hash of every 4 KiB page before it, big-endian headers.
    let mut sig = Vec::new();
    let be = |sig: &mut Vec<u8>, values: &[u32]| values.iter().for_each(|v| sig.extend_from_slice(&v.to_be_bytes()));
    be(&mut sig, &[0xfade_0cc0, sig_size, 1, 0, 20]);
    let hash_at = 88 + ident.len() as u32;
    be(&mut sig, &[0xfade_0c02, directory, 0x20400, 0x2_0002, hash_at, 88, 0, slots, code_limit as u32]);
    sig.extend_from_slice(&[32, 2, 0, 12]);
    be(&mut sig, &[0, 0, 0, 0]);
    for v in [0u64, 0, text_size, u64::from(!library)] {
        sig.extend_from_slice(&v.to_be_bytes());
    }
    sig.extend_from_slice(ident);
    for chunk in out.chunks(4096) {
        sig.extend_from_slice(&sha256(chunk));
    }
    debug_assert_eq!(sig.len(), sig_size as usize);
    out.extend_from_slice(&sig);
    out
}
