//! `bt inspect`: what a compiled file says about itself.

use crate::btb;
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
    let image = image::load(file).ok()?;
    let target = match (image.os, image.arch) {
        (Os::Mac, Arch::Arm64) => Target::MacArm,
        (Os::Mac, Arch::X64) => Target::MacX64,
        (Os::Linux, Arch::Arm64) => Target::LinuxArm,
        (Os::Linux, Arch::X64) => Target::LinuxX64,
        (Os::Windows, _) => Target::WindowsX64,
    };
    let python = file.windows(7).any(|w| w == b"PyInit_");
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
    out += &format!("built by: bt {}.{}.{}\noptimisation: -O{}\n", m.version[0], m.version[1], m.version[2], m.level);
    let source = if btb::is_btb(file) { btb::decode(file).and_then(|b| b.source) } else { btb::embedded_source(file) };
    out += &match source {
        Some(s) if m.mirrored => format!("source: mirrored, {} bytes inside\n", s.len()),
        _ if m.mirrored => "source: marker says mirrored, but no readable source is inside\n".into(),
        _ => "source: stripped\n".into(),
    };
    out += "note: the marker is a label; use 'bt verify' to check it\n";
    Ok(out)
}
