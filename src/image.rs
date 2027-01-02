//! Reads Mach-O, ELF and PE files far enough to translate them.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Arch {
    Arm64,
    X64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Os {
    Mac,
    Linux,
    Windows,
}

pub struct Import {
    /// Address of the slot the loader fills with the function's address.
    pub slot: u64,
    pub lib: String,
    pub symbol: String,
    /// Added to the symbol's address.
    pub addend: u64,
}

pub struct Segment {
    pub addr: u64,
    pub size: u64,
    pub bytes: Vec<u8>,
    pub executable: bool,
}

pub struct Image {
    pub arch: Arch,
    pub os: Os,
    pub entry: u64,
    pub segments: Vec<Segment>,
    pub imports: Vec<Import>,
    /// (slot, target): pointers within the program, which move when it is loaded.
    pub rebases: Vec<(u64, u64)>,
    /// Where the instructions are, if the file says.
    pub text: Option<(u64, u64)>,
    /// Where each function begins, if the file says.
    pub function_starts: Vec<u64>,
    /// Tables kept among the instructions, as (from, to).
    pub data_in_code: Vec<(u64, u64)>,
    /// A library `bt` built, and what it offers.
    pub library: Option<Library>,
}

pub struct Library {
    pub name: String,
    /// The last two are its `error` and `free`.
    pub functions: Vec<Function>,
}

pub struct Function {
    pub symbol: String,
    pub at: u64,
    pub ret: char,
    /// The result may be none.
    pub optional: bool,
    pub params: String,
    /// Bit `i`: array parameter `i` is written.
    pub writes: u32,
}

impl Function {
    /// The value C finds through the last pointer when a number or a bool may be none, read from
    /// where a translation points it.
    pub fn through(&self) -> Option<&'static str> {
        match self.ret {
            'i' if self.optional => Some("peek64(lifted_state + 8)"),
            'f' if self.optional => Some("frombits(peek64(lifted_state + 8))"),
            'b' if self.optional => Some("peek8(lifted_state + 8) != 0"),
            _ => None,
        }
    }

    /// The last C value is a pointer to where part of the result goes.
    pub fn has_out(&self) -> bool {
        self.through().is_some() || matches!(self.ret, 'I' | 'F')
    }

    /// For a translation: what to write before the result is used, and what the result then is.
    /// `given` is what C would get.
    pub fn or_none(&self, given: String) -> (String, String) {
        if !self.optional {
            return (String::new(), given);
        }
        let none = if self.through().is_some() { "(found & 255) == 0" } else { "found == 0" };
        (format!("    found := {given}\n    if {none} {{\n        return none\n    }}\n"), "found".into())
    }
}

/// The table `bt build --lib` leaves in a library, with addresses from where `code` starts.
pub fn library(file: &[u8], code: u64) -> Option<Library> {
    let mark = crate::clib::TABLE_MARK;
    let from = file.windows(mark.len()).rposition(|w| w == mark)? + mark.len();
    let text = file.get(from..)?;
    let text = std::str::from_utf8(&text[..text.iter().position(|&b| b == 0)?]).ok()?;
    let mut lines = text.lines();
    let name = lines.next()?.to_string();
    let identifier = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let function = |line: &str| {
        let mut words = line.split(' ');
        let symbol = words.next()?.to_string();
        let at = code.checked_add(words.next()?.parse().ok()?)?;
        let gives = words.next()?;
        let optional = gives.starts_with('?');
        let ret = gives.trim_start_matches('?').chars().next().filter(|c| "vifbsIF".contains(*c))?;
        let params = words.next()?.trim_matches('-').to_string();
        let writes = words.next()?.parse().ok()?;
        let good = identifier(&symbol) && params.len() <= 32 && params.chars().all(|c| "ifbsIF".contains(c));
        good.then_some(Function { symbol, at, ret, optional, params, writes })
    };
    let functions: Vec<Function> = lines.map(function).collect::<Option<_>>()?;
    (identifier(&name) && functions.len() > 2).then_some(Library { name, functions })
}

const NOT_OURS: &str = "only executables and libraries that bt built can be decompiled";

impl Image {
    pub fn base(&self) -> u64 {
        self.segments.iter().map(|s| s.addr).min().unwrap_or(0)
    }

    pub fn end(&self) -> u64 {
        self.segments.iter().map(|s| s.addr.saturating_add(s.size)).max().unwrap_or(0)
    }

    /// Bytes of code at `addr`, if `addr` is in an executable segment.
    pub fn code(&self, addr: u64) -> Option<&[u8]> {
        self.segments
            .iter()
            .filter(|s| s.executable && addr >= s.addr)
            .find_map(|s| s.bytes.get((addr - s.addr) as usize..).filter(|b| !b.is_empty()))
    }
}

const BROKEN: &str = "the file is damaged or cut short";

fn slice(file: &[u8], at: u64, len: u64) -> Result<&[u8], String> {
    let end = at.checked_add(len).ok_or(BROKEN)?;
    file.get(at as usize..end as usize).ok_or_else(|| BROKEN.to_string())
}

fn u16_at(file: &[u8], at: u64) -> Result<u16, String> {
    Ok(u16::from_le_bytes(slice(file, at, 2)?.try_into().unwrap()))
}

fn u32_at(file: &[u8], at: u64) -> Result<u32, String> {
    Ok(u32::from_le_bytes(slice(file, at, 4)?.try_into().unwrap()))
}

fn u64_at(file: &[u8], at: u64) -> Result<u64, String> {
    Ok(u64::from_le_bytes(slice(file, at, 8)?.try_into().unwrap()))
}

fn text_at(file: &[u8], at: u64) -> Result<String, String> {
    let rest = file.get(at as usize..).ok_or(BROKEN)?;
    let end = rest.iter().position(|&b| b == 0).ok_or(BROKEN)?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

pub fn load(file: &[u8]) -> Result<Image, String> {
    let image = match file.get(..4) {
        Some([0xcf, 0xfa, 0xed, 0xfe]) => macho(file)?,
        Some([0xca, 0xfe, 0xba, 0xbe]) => {
            // A universal file: take the first slice we understand.
            let be = |at: u64| u32_at(file, at).map(u32::swap_bytes);
            let count = be(4)?.min(16) as u64;
            let (here, other) = if cfg!(target_arch = "x86_64") {
                (0x0100_0007, 0x0100_000C)
            } else {
                (0x0100_000C, 0x0100_0007)
            };
            let entries = || (0..count).map(|i| 8 + 20 * i);
            let pick = entries()
                .find(|&e| be(e).is_ok_and(|cpu| cpu == here))
                .or_else(|| entries().find(|&e| be(e).is_ok_and(|cpu| cpu == other)))
                .ok_or("this universal file has no arm64 or x86-64 program")?;
            macho(slice(file, be(pick + 8)? as u64, be(pick + 12)? as u64)?)?
        }
        Some([0x7f, b'E', b'L', b'F']) => elf(file)?,
        Some([b'M', b'Z', ..]) => pe(file)?,
        _ => return Err("not a Mach-O, ELF, PE or .btb file".into()),
    };
    if image.end() - image.base() > 256 << 20 {
        return Err("the program is too large to translate".into());
    }
    Ok(image)
}

fn macho(file: &[u8]) -> Result<Image, String> {
    let arch = match u32_at(file, 4)? {
        0x0100_000C => Arch::Arm64,
        0x0100_0007 => Arch::X64,
        _ => return Err("only arm64 and x86-64 Mach-O files can be decompiled".into()),
    };
    if u32_at(file, 12)? == 7 {
        return Err("this is the dynamic linker, which starts other programs; only programs can be decompiled".into());
    }
    let shared = u32_at(file, 12)? == 6;
    if u32_at(file, 12)? != 2 && !shared {
        return Err("only executables and libraries can be decompiled, not plug-ins or object files".into());
    }
    let mut segments = Vec::new();
    // (vmaddr, fileoff) of every segment, in load-command order, for the binding tables.
    let mut order = Vec::new();
    let mut dylibs = Vec::new();
    let mut entry = None;
    let (mut bind, mut chained, mut starts_at) = (None, None, None);
    let (mut rebase, mut lazy, mut tables) = (None, None, None);
    let mut text_section = None;
    let mut at = 32;
    for _ in 0..u32_at(file, 16)?.min(1000) {
        let (cmd, size) = (u32_at(file, at)?, u32_at(file, at + 4)? as u64);
        match cmd {
            0x19 => {
                let name = text_at(slice(file, at + 8, 16)?, 0).unwrap_or_default();
                let (vmaddr, vmsize) = (u64_at(file, at + 24)?, u64_at(file, at + 32)?);
                let (offset, filesize) = (u64_at(file, at + 40)?, u64_at(file, at + 48)?);
                order.push((vmaddr, offset));
                for i in 0..(u32_at(file, at + 64)? as u64).min(256) {
                    let section = at + 72 + 80 * i;
                    if slice(file, section, 16)?.starts_with(b"__text\0") && name == "__TEXT" {
                        let from = u64_at(file, section + 32)?;
                        text_section = Some((from, from.saturating_add(u64_at(file, section + 40)?)));
                    }
                }
                if name != "__PAGEZERO" && name != "__LINKEDIT" {
                    let mut bytes = slice(file, offset, filesize)?.to_vec();
                    // The header and load commands are not part of the program.
                    if name == "__TEXT" {
                        let end = (32 + u32_at(file, 20)? as usize).min(bytes.len());
                        bytes[..end].fill(0);
                    }
                    segments.push(Segment { addr: vmaddr, size: vmsize, bytes, executable: name == "__TEXT" });
                }
            }
            0x8000_0028 => entry = Some(u64_at(file, at + 8)?),
            0x22 | 0x8000_0022 => {
                let part = |i: u64| Ok::<_, String>((u32_at(file, at + i)? as u64, u32_at(file, at + i + 4)? as u64));
                (rebase, bind, lazy) = (Some(part(8)?), Some(part(16)?), Some(part(32)?));
            }
            0x29 => tables = Some((u32_at(file, at + 8)? as u64, u32_at(file, at + 12)? as u64)),
            0x26 => starts_at = Some((u32_at(file, at + 8)? as u64, u32_at(file, at + 12)? as u64)),
            0x8000_0034 => chained = Some(u32_at(file, at + 8)? as u64),
            0xC | 0x8000_0018 => dylibs.push(text_at(file, at + u32_at(file, at + 8)? as u64)?),
            _ => {}
        }
        at += size.max(8);
    }
    let text = segments.iter().find(|s| s.executable).ok_or("no code in this file")?.addr;
    let found = match shared {
        true => Some(library(file, text_section.ok_or(NOT_OURS)?.0).ok_or(NOT_OURS)?),
        false => None,
    };
    let entry = match &found {
        Some(l) => l.functions[0].at,
        None => text + entry.ok_or("this program has no entry point we understand")?,
    };
    let library = |ordinal: u64| {
        let path = dylibs.get((ordinal as usize).wrapping_sub(1)).map_or("libSystem", String::as_str);
        let name = path.rsplit('/').next().unwrap_or(path);
        name.split('.').next().unwrap_or(name).to_string()
    };

    let mut imports = Vec::new();
    let mut rebases = Vec::new();
    for (off, len) in bind.into_iter().chain(lazy) {
        let code = slice(file, off, len)?;
        let (mut i, mut symbol, mut lib, mut segment, mut offset) = (0, String::new(), 0, 0usize, 0u64);
        let uleb = |i: &mut usize| {
            let (mut v, mut shift) = (0u64, 0);
            while let Some(&b) = code.get(*i) {
                *i += 1;
                v |= ((b & 0x7F) as u64) << shift.min(63);
                shift += 7;
                if b < 0x80 {
                    break;
                }
            }
            v
        };
        while i < code.len() {
            let (op, imm) = (code[i] & 0xF0, code[i] & 0x0F);
            i += 1;
            let mut times = 0;
            let mut skip = 0;
            match op {
                0x10 => lib = imm as u64,
                0x20 => lib = uleb(&mut i),
                0x40 => {
                    symbol = text_at(code, i as u64)?;
                    i += symbol.len() + 1;
                }
                0x60 => drop(uleb(&mut i)),
                0x70 => {
                    segment = imm as usize;
                    offset = uleb(&mut i);
                }
                0x80 => offset = offset.wrapping_add(uleb(&mut i)),
                0x90 => times = 1,
                0xA0 => {
                    times = 1;
                    skip = uleb(&mut i);
                }
                0xB0 => {
                    times = 1;
                    skip = imm as u64 * 8;
                }
                0xC0 => {
                    times = uleb(&mut i).min(10_000);
                    skip = uleb(&mut i);
                }
                _ => {}
            }
            for _ in 0..times {
                let base = order.get(segment).ok_or(BROKEN)?.0;
                let (slot, lib) = (base.wrapping_add(offset), library(lib));
                imports.push(Import { slot, lib, symbol: symbol.clone(), addend: 0 });
                offset = offset.wrapping_add(8).wrapping_add(skip);
            }
        }
    }
    if let Some((off, len)) = rebase {
        let code = slice(file, off, len)?;
        let (mut i, mut segment, mut offset) = (0, 0usize, 0u64);
        let uleb = |i: &mut usize| {
            let (mut v, mut shift) = (0u64, 0);
            while let Some(&b) = code.get(*i) {
                *i += 1;
                v |= ((b & 0x7F) as u64) << shift.min(63);
                shift += 7;
                if b < 0x80 {
                    break;
                }
            }
            v
        };
        while i < code.len() {
            let (op, imm) = (code[i] & 0xF0, code[i] & 0x0F);
            i += 1;
            let (mut times, mut skip) = (0, 0);
            match op {
                0x20 => {
                    segment = imm as usize;
                    offset = uleb(&mut i);
                }
                0x30 => offset = offset.wrapping_add(uleb(&mut i)),
                0x40 => offset = offset.wrapping_add(imm as u64 * 8),
                0x50 => times = imm as u64,
                0x60 => times = uleb(&mut i),
                0x70 => (times, skip) = (1, uleb(&mut i)),
                0x80 => (times, skip) = (uleb(&mut i), uleb(&mut i)),
                _ => {}
            }
            for _ in 0..times.min(100_000) {
                let &(vmaddr, fileoff) = order.get(segment).ok_or(BROKEN)?;
                rebases.push((vmaddr.wrapping_add(offset), u64_at(file, fileoff.wrapping_add(offset))?));
                offset = offset.wrapping_add(8).wrapping_add(skip);
            }
        }
    }
    if let Some(off) = chained {
        let starts = off + u32_at(file, off + 4)? as u64;
        let table = off + u32_at(file, off + 8)? as u64;
        let names = off + u32_at(file, off + 12)? as u64;
        if u32_at(file, off + 20)? != 1 {
            return Err("this program uses a linking format we cannot read yet".into());
        }
        for seg in 0..u32_at(file, starts)?.min(64) as u64 {
            let info = u32_at(file, starts + 4 + 4 * seg)? as u64;
            if info == 0 {
                continue;
            }
            let info = starts + info;
            // Layouts from <mach-o/fixup-chains.h>.
            let page_size = u16_at(file, info + 4)? as u64;
            let format = u16_at(file, info + 6)?;
            let signed_pointers = matches!(format, 1 | 9 | 12);
            if !signed_pointers && !matches!(format, 2 | 6) {
                return Err("this program uses a pointer format we cannot read yet".into());
            }
            let &(vmaddr, fileoff) = order.get(seg as usize).ok_or(BROKEN)?;
            for page in 0..u16_at(file, info + 20)? as u64 {
                let first = u16_at(file, info + 22 + 2 * page)?;
                if first == 0xFFFF {
                    continue;
                }
                let mut at = page * page_size + first as u64;
                loop {
                    let value = u64_at(file, fileoff + at)?;
                    let field = |from: u32, bits: u32| value >> from & ((1u64 << bits) - 1);
                    let (is_bind, next, stride) = if signed_pointers {
                        (field(62, 1) != 0, field(51, 11), 8)
                    } else {
                        (field(63, 1) != 0, field(51, 12), 4)
                    };
                    let authenticated = signed_pointers && field(63, 1) != 0;
                    if is_bind {
                        let ordinal = match format {
                            1 | 9 => field(0, 16),
                            _ => field(0, 24),
                        };
                        let addend = match (signed_pointers, authenticated) {
                            (true, false) => ((field(32, 19) << 45) as i64 >> 45) as u64,
                            (true, true) => 0,
                            _ => field(24, 8),
                        };
                        let entry = u32_at(file, table + 4 * ordinal)?;
                        imports.push(Import {
                            slot: vmaddr + at,
                            lib: library((entry & 0xFF) as u64),
                            symbol: text_at(file, names + (entry >> 9) as u64)?,
                            addend,
                        });
                    } else {
                        // Where the pointer leads: an address, or a distance from the start.
                        let target = if authenticated {
                            text + field(0, 32)
                        } else if signed_pointers {
                            let t = field(0, 43) | field(43, 8) << 56;
                            if format == 1 { t } else { text + t }
                        } else {
                            let t = field(0, 36) | field(36, 8) << 56;
                            if format == 2 { t } else { text + t }
                        };
                        rebases.push((vmaddr + at, target));
                    }
                    if next == 0 {
                        break;
                    }
                    at += next * stride;
                }
            }
        }
    }
    let mut function_starts = Vec::new();
    if let Some((off, len)) = starts_at {
        let (mut addr, mut value, mut shift) = (text, 0u64, 0);
        for &b in slice(file, off, len)? {
            value |= ((b & 0x7F) as u64) << shift.min(63);
            shift += 7;
            if b < 0x80 {
                if value == 0 {
                    break;
                }
                addr = addr.wrapping_add(value);
                function_starts.push(addr);
                (value, shift) = (0, 0);
            }
        }
    }
    let mut data_in_code = Vec::new();
    if let Some((off, len)) = tables {
        for entry in slice(file, off, len)?.chunks_exact(8) {
            // Each entry: where in the file, and how long.
            let from = text + u32::from_le_bytes(entry[..4].try_into().unwrap()) as u64;
            data_in_code.push((from, from + u16::from_le_bytes([entry[4], entry[5]]) as u64));
        }
    }
    let text = text_section;
    Ok(Image { arch, os: Os::Mac, entry, segments, imports, rebases, text, function_starts, data_in_code, library: found })
}

fn elf(file: &[u8]) -> Result<Image, String> {
    if slice(file, 4, 2)? != [2, 1] {
        return Err("only 64-bit little-endian ELF files can be decompiled".into());
    }
    let arch = match u16_at(file, 18)? {
        183 => Arch::Arm64,
        62 => Arch::X64,
        _ => return Err("only arm64 and x86-64 ELF files can be decompiled".into()),
    };
    let mut entry = u64_at(file, 24)?;
    let (table, count) = (u64_at(file, 32)?, u16_at(file, 56)? as u64);
    let shared = u16_at(file, 16)? == 3;
    let mut dynamic = None;
    let mut segments = Vec::new();
    for i in 0..count {
        let at = table.checked_add(56 * i).ok_or(BROKEN)?;
        match u32_at(file, at)? {
            2 if shared => dynamic = Some((u64_at(file, at + 8)?, u64_at(file, at + 32)?)),
            2 | 3 => return Err("this program is dynamically linked; only static ELF files can be decompiled".into()),
            1 => {
                let (offset, addr) = (u64_at(file, at + 8)?, u64_at(file, at + 16)?);
                let (filesize, size) = (u64_at(file, at + 32)?, u64_at(file, at + 40)?);
                let mut bytes = slice(file, offset, filesize)?.to_vec();
                if offset == 0 {
                    let headers = (table + 56 * count).min(bytes.len() as u64) as usize;
                    bytes[..headers].fill(0);
                }
                segments.push(Segment { addr, size, bytes, executable: u32_at(file, at + 4)? & 1 != 0 });
            }
            _ => {}
        }
    }
    let (mut imports, mut found, mut text) = (Vec::new(), None, None);
    if shared {
        // The code is the section that can be run.
        let (sections, many) = (u64_at(file, 40)?, u16_at(file, 60)? as u64);
        for i in 0..many {
            let at = sections.checked_add(64 * i).ok_or(BROKEN)?;
            if u64_at(file, at + 8)? & 4 != 0 {
                let from = u64_at(file, at + 16)?;
                text = Some((from, from.saturating_add(u64_at(file, at + 32)?)));
            }
        }
        let l = library(file, text.ok_or(NOT_OURS)?.0).ok_or(NOT_OURS)?;
        entry = l.functions[0].at;
        found = Some(l);
        // In a library bt writes, an address and its place in the file are the same number.
        let (at, size) = dynamic.ok_or(NOT_OURS)?;
        let entries: Vec<(u64, u64)> = slice(file, at, size)?
            .chunks_exact(16)
            .map(|e| (u64::from_le_bytes(e[..8].try_into().unwrap()), u64::from_le_bytes(e[8..].try_into().unwrap())))
            .collect();
        let tag = |t: u64| entries.iter().find(|e| e.0 == t).map(|e| e.1).ok_or(NOT_OURS);
        let (symbols, strings, relocations) = (tag(6)?, tag(5)?, tag(7)?);
        for r in slice(file, relocations, tag(8)?)?.chunks_exact(24) {
            let slot = u64::from_le_bytes(r[..8].try_into().unwrap());
            let symbol = u64::from_le_bytes(r[8..16].try_into().unwrap()) >> 32;
            let name = u32_at(file, symbols.checked_add(24 * symbol).ok_or(BROKEN)?)?;
            let symbol = text_at(file, strings.checked_add(name as u64).ok_or(BROKEN)?)?;
            let lib = if symbol.starts_with("pthread_") { "libpthread" } else { "libc" };
            imports.push(Import { slot, lib: lib.into(), symbol, addend: 0 });
        }
    }
    Ok(Image {
        arch,
        os: Os::Linux,
        entry,
        segments,
        imports,
        rebases: Vec::new(),
        text,
        function_starts: Vec::new(),
        data_in_code: Vec::new(),
        library: found,
    })
}

fn pe(file: &[u8]) -> Result<Image, String> {
    let header = u32_at(file, 60)? as u64;
    if slice(file, header, 4)? != b"PE\0\0" {
        return Err("this is not a Windows program".into());
    }
    let arch = match u16_at(file, header + 4)? {
        0x8664 => Arch::X64,
        0xAA64 => Arch::Arm64,
        _ => return Err("only x86-64 and arm64 Windows programs can be decompiled".into()),
    };
    let optional = header + 24;
    if u16_at(file, optional)? != 0x20B {
        return Err("only 64-bit Windows programs can be decompiled".into());
    }
    let entry = u32_at(file, optional + 16)? as u64;
    let shared = u16_at(file, header + 22)? & 0x2000 != 0;
    let base = u64_at(file, optional + 24)?;
    let mut segments = Vec::new();
    let first = optional + u16_at(file, header + 20)? as u64;
    for i in 0..u16_at(file, header + 6)? as u64 {
        let at = first + 40 * i;
        let (size, rva) = (u32_at(file, at + 8)? as u64, u32_at(file, at + 12)? as u64);
        let (raw, offset) = (u32_at(file, at + 16)? as u64, u32_at(file, at + 20)? as u64);
        let bytes = slice(file, offset, raw.min(size))?.to_vec();
        let executable = u32_at(file, at + 36)? & 0x2000_0000 != 0;
        segments.push(Segment { addr: base.checked_add(rva).ok_or(BROKEN)?, size, bytes, executable });
    }
    // Where a relative address lands in the loaded image.
    let read = |rva: u64, len: usize| -> Result<Vec<u8>, String> {
        let addr = base + rva;
        segments
            .iter()
            .filter(|s| addr >= s.addr)
            .find_map(|s| s.bytes.get((addr - s.addr) as usize..))
            .map(|b| b[..len.min(b.len())].to_vec())
            .ok_or_else(|| BROKEN.to_string())
    };
    let word = |rva: u64, n: usize| -> Result<u64, String> {
        let mut b = [0u8; 8];
        let got = read(rva, n)?;
        b[..got.len()].copy_from_slice(&got);
        Ok(u64::from_le_bytes(b))
    };
    let name = |rva: u64| -> Result<String, String> { text_at(&read(rva, 512)?, 0) };

    let mut imports = Vec::new();
    let mut descriptor = u32_at(file, optional + 120)? as u64;
    for _ in 0..256 {
        if descriptor == 0 || word(descriptor + 12, 4)? == 0 {
            break;
        }
        let dll = name(word(descriptor + 12, 4)?)?;
        let lib = dll.rsplit_once('.').map_or(dll.clone(), |p| p.0.to_string()).to_ascii_lowercase();
        let first = word(descriptor + 16, 4)?;
        let lookup = match word(descriptor, 4)? {
            0 => first,
            l => l,
        };
        for i in 0..4096 {
            let thunk = word(lookup + 8 * i, 8)?;
            if thunk == 0 {
                break;
            }
            if thunk >> 63 != 0 {
                return Err(format!("it imports from {dll} by number, which cannot be translated"));
            }
            let (slot, symbol) = (base + first + 8 * i, name(thunk + 2)?);
            imports.push(Import { slot, lib: lib.clone(), symbol, addend: 0 });
        }
        descriptor += 20;
    }
    let (mut found, mut entry_at, mut text) = (None, base + entry, None);
    if shared {
        let code = segments.iter().find(|s| s.executable).ok_or(NOT_OURS)?;
        text = Some((code.addr, code.addr + code.size));
        let l = library(file, code.addr).ok_or(NOT_OURS)?;
        entry_at = l.functions[0].at;
        found = Some(l);
    }
    Ok(Image {
        arch,
        os: Os::Windows,
        data_in_code: Vec::new(),
        entry: entry_at,
        segments,
        imports,
        rebases: Vec::new(),
        text,
        function_starts: Vec::new(),
        library: found,
    })
}
