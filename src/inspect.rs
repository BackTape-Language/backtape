//! `bt inspect`: what a compiled file says about itself.

use crate::{btb, hypo};
use crate::compile::Target;
use crate::image::{self, Arch, Os};

pub struct Kind {
    pub kind: &'static str,
    pub target: Target,
}

/// What sort of file this is and what it was built for, from its headers.
pub fn detect(file: &[u8]) -> Option<Kind> {
    if btb::is_btb(file) {
        return Some(Kind { kind: "btb", target: Target::Vm });
    }
    if file.starts_with(b"\0asm") {
        return Some(Kind { kind: "wasm", target: Target::Wasm });
    }
    let python = file.windows(7).any(|w| w == b"PyInit_");
    let Ok(image) = image::load(file) else {
        // The reader above handles programs and libraries; a Python module is a plain bundle or DLL.
        return python.then(|| header_target(file)).flatten().map(|target| Kind { kind: "python module", target });
    };
    let target = match (image.os, image.arch) {
        (Os::Mac, Arch::Arm64) => Target::MacArm,
        (Os::Mac, Arch::X64) => Target::MacX64,
        (Os::Linux, Arch::Arm64) => Target::LinuxArm,
        (Os::Linux, Arch::X64) => Target::LinuxX64,
        (Os::Windows, Arch::Arm64) => Target::WindowsArm,
        (Os::Windows, Arch::X64) => Target::WindowsX64,
    };
    let kind = if image.library.is_some() {
        "library"
    } else if python {
        "python module"
    } else {
        "program"
    };
    Some(Kind { kind, target })
}

pub fn inspect(file: &[u8]) -> Result<String, String> {
    let kind = detect(file);
    let marker = btb::marker(file);
    if kind.is_none() && marker.is_none() {
        return Err("not a BackTape or native program file".into());
    }
    let mut out = String::new();
    if let Some(k) = &kind {
        out += &format!("kind: {}\ntarget: {}\n", k.kind, k.target.name());
    }
    let Some(m) = marker else {
        out += "no BackTape marker (not built by BackTape, or built by 1.6 or earlier)\n";
        return Ok(out);
    };
    out += &format!("built from: {}\n", m.name);
    out += &format!("built by: bt {}.{}.{}\noptimisation: -O{}", m.version[0], m.version[1], m.version[2], m.level);
    let parts = hypo::recorded(file);
    if parts != hypo::Parts::NONE {
        out += &format!(", Hyper-O {parts}");
    }
    out += "\n";
    if hypo::ran_ahead(file) {
        out += "result: worked out while it was built, so running it measures nothing but starting\n";
    }
    let source = if btb::is_btb(file) { btb::decode(file).and_then(|b| b.source) } else { btb::embedded_source(file) };
    out += &match source {
        Some(s) if m.mirrored => format!("source: mirrored, {} bytes inside\n", s.len()),
        _ if m.mirrored => "source: marker says mirrored, but no readable source is inside\n".into(),
        _ => "source: stripped\n".into(),
    };
    out += "note: the marker is a label; use 'bt verify' to check it\n";
    Ok(out)
}

/// The target named by a Mach-O, ELF or PE header, for files the translator does not read.
fn header_target(file: &[u8]) -> Option<Target> {
    let u16_at = |at: usize| file.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    match file.get(..4)? {
        [0xcf, 0xfa, 0xed, 0xfe] => match u32_at(4)? {
            0x0100_000C => Some(Target::MacArm),
            0x0100_0007 => Some(Target::MacX64),
            _ => None,
        },
        [0x7f, b'E', b'L', b'F'] => match u16_at(18)? {
            0xB7 => Some(Target::LinuxArm),
            0x3E => Some(Target::LinuxX64),
            _ => None,
        },
        [b'M', b'Z', ..] => match u16_at(u32_at(0x3C)? as usize + 4)? {
            0x8664 => Some(Target::WindowsX64),
            0xAA64 => Some(Target::WindowsArm),
            _ => None,
        },
        _ => None,
    }
}
