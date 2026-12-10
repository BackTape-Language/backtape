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
}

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
            let pick = (0..count)
                .map(|i| 8 + 20 * i)
                .find(|&e| matches!(be(e), Ok(0x0100_000C | 0x0100_0007)))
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
    if u32_at(file, 12)? != 2 {
        return Err("only executables can be decompiled, not libraries or object files".into());
    }
    let mut segments = Vec::new();
    // (vmaddr, fileoff) of every segment, in load-command order, for the binding tables.
    let mut order = Vec::new();
    let mut dylibs = Vec::new();
    let mut entry = None;
    let (mut bind, mut chained) = (None, None);
    let mut at = 32;
    for _ in 0..u32_at(file, 16)?.min(1000) {
        let (cmd, size) = (u32_at(file, at)?, u32_at(file, at + 4)? as u64);
        match cmd {
            0x19 => {
                let name = text_at(slice(file, at + 8, 16)?, 0).unwrap_or_default();
                let (vmaddr, vmsize) = (u64_at(file, at + 24)?, u64_at(file, at + 32)?);
                let (offset, filesize) = (u64_at(file, at + 40)?, u64_at(file, at + 48)?);
                order.push((vmaddr, offset));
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
            0x8000_0022 => bind = Some((u32_at(file, at + 16)? as u64, u32_at(file, at + 20)? as u64)),
            0x8000_0034 => chained = Some(u32_at(file, at + 8)? as u64),
            0xC | 0x8000_0018 => dylibs.push(text_at(file, at + u32_at(file, at + 8)? as u64)?),
            _ => {}
        }
        at += size.max(8);
    }
    let text = segments.iter().find(|s| s.executable).ok_or("no code in this file")?.addr;
    let entry = text + entry.ok_or("this program has no entry point we understand")?;
    let library = |ordinal: u64| {
        let path = dylibs.get((ordinal as usize).wrapping_sub(1)).map_or("libSystem", String::as_str);
        let name = path.rsplit('/').next().unwrap_or(path);
        name.split('.').next().unwrap_or(name).to_string()
    };

    let mut imports = Vec::new();
    if let Some((off, len)) = bind {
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
                imports.push(Import { slot: base.wrapping_add(offset), lib: library(lib), symbol: symbol.clone() });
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
            let page_size = u16_at(file, info + 4)? as u64;
            if !matches!(u16_at(file, info + 6)?, 2 | 6) {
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
                    if value >> 63 != 0 {
                        let entry = u32_at(file, table + 4 * (value & 0xFF_FFFF))?;
                        imports.push(Import {
                            slot: vmaddr + at,
                            lib: library((entry & 0xFF) as u64),
                            symbol: text_at(file, names + (entry >> 9) as u64)?,
                        });
                    }
                    let next = (value >> 51) & 0xFFF;
                    if next == 0 {
                        break;
                    }
                    at += next * 4;
                }
            }
        }
    }
    Ok(Image { arch, os: Os::Mac, entry, segments, imports })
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
    let entry = u64_at(file, 24)?;
    let (table, count) = (u64_at(file, 32)?, u16_at(file, 56)? as u64);
    let mut segments = Vec::new();
    for i in 0..count {
        let at = table.checked_add(56 * i).ok_or(BROKEN)?;
        match u32_at(file, at)? {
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
    Ok(Image { arch, os: Os::Linux, entry, segments, imports: Vec::new() })
}

fn pe(file: &[u8]) -> Result<Image, String> {
    let header = u32_at(file, 60)? as u64;
    if slice(file, header, 4)? != b"PE\0\0" {
        return Err("this is not a Windows program".into());
    }
    let arch = match u16_at(file, header + 4)? {
        0x8664 => Arch::X64,
        _ => return Err("only x86-64 Windows programs can be decompiled".into()),
    };
    let optional = header + 24;
    if u16_at(file, optional)? != 0x20B {
        return Err("only 64-bit Windows programs can be decompiled".into());
    }
    let entry = u32_at(file, optional + 16)? as u64;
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
            imports.push(Import { slot: base + first + 8 * i, lib: lib.clone(), symbol: name(thunk + 2)? });
        }
        descriptor += 20;
    }
    Ok(Image { arch, os: Os::Windows, entry: base + entry, segments, imports })
}
