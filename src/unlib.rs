//! The library half of the translation. The machine code becomes one function holding the
//! registers, and each function the library offered becomes an `export fn` that puts its values
//! where C would, runs the machine from there and takes the result out.

use crate::clib::bt_type;
use crate::decompile::LIFTED_TEXT;
use crate::image::{Arch, Function, Library, Os};
use crate::native::{Place, places};
use std::fmt::Write;

/// The stack the translated code starts on; the library moves to its own almost at once.
pub(super) const STACK: u64 = 1 << 20;
const TOP: u64 = STACK - 4096;

/// Int and float argument registers, and the room Windows wants below stack arguments.
fn convention(arch: Arch, os: Os) -> (Vec<String>, Vec<String>, u64) {
    let named = |p: &str, n: usize| (0..n).map(|i| format!("{p}{i}")).collect();
    match (arch, os) {
        (Arch::Arm64, _) => (named("x", 8), named("d", 8), 0),
        (Arch::X64, Os::Windows) => (["rcx", "rdx", "r8", "r9"].map(String::from).to_vec(), named("xmm", 4), 32),
        (Arch::X64, _) => (["rdi", "rsi", "rdx", "rcx", "r8", "r9"].map(String::from).to_vec(), named("xmm", 8), 0),
    }
}

/// The names the machine function needs declared, however little the code itself uses them.
pub(super) fn registers(arch: Arch, os: Os) -> Vec<String> {
    let (ints, floats, _) = convention(arch, os);
    let result = if arch == Arch::Arm64 { vec!["x30"] } else { vec!["rax"] };
    // Windows on arm64 keeps the thread block's address in x18.
    let block = (arch == Arch::Arm64 && os == Os::Windows).then_some("x18");
    ints.into_iter().chain(floats).chain(result.into_iter().chain(block).map(String::from)).collect()
}

struct Writer {
    arch: Arch,
    os: Os,
}

impl Writer {
    fn stub(&self, out: &mut String, f: &Function) {
        let (ints, floats, shadow) = convention(self.arch, self.os);
        let params: Vec<String> = f.params.chars().enumerate().map(|(i, c)| format!("p{i}: {}", bt_type(c))).collect();
        let arrow = if f.ret == 'v' { String::new() } else { format!(" -> {}{}", bt_type(f.ret), if f.optional { "?" } else { "" }) };
        let _ = writeln!(out, "\nexport fn {}!({}){arrow} {{\n    lifted_ready()", f.symbol, params.join(", "));

        // What C would pass, and which of it is floating point.
        let mut words = Vec::new();
        let mut mask = 0u32;
        for (i, c) in f.params.chars().enumerate() {
            if c == 'f' {
                mask |= 1 << words.len();
            }
            // Handing over `addr` of an array would count as writing it: one that is only read
            // goes as a copy, so that the header keeps its `const`.
            let list = if f.writes >> i & 1 == 0 && matches!(c, 'I' | 'F') {
                let _ = writeln!(out, "    c{i} := copy(p{i})");
                format!("c{i}")
            } else {
                format!("p{i}")
            };
            match c {
                'f' => words.push(format!("bits(p{i})")),
                'b' => words.push(format!("if p{i} {{ 1 }} else {{ 0 }}")),
                's' => words.push(format!("addr(p{i}) + 16")),
                'I' | 'F' => words.extend([format!("peek64(addr({list}) + 24)"), format!("len(p{i})")]),
                _ => words.push(format!("p{i}")),
            }
            // So that the header of the rebuilt library says `const` where the first one did.
            if f.writes >> i & 1 != 0 && matches!(c, 'I' | 'F') {
                let _ = writeln!(out, "    if len(p{i}) < 0 {{\n        p{i}[0] = p{i}[0]\n    }}");
            }
        }
        if f.has_out() {
            words.push("lifted_state + 8".into());
        }
        let _ = writeln!(out, "    values := lifted_values()");
        let found = places(words.len(), mask, ints.len(), floats.len(), self.os == Os::Windows && self.arch == Arch::X64);
        for (word, place) in words.iter().zip(found) {
            let _ = match place {
                Place::Int(k) => writeln!(out, "    values[{k}] = {word}"),
                Place::Float(k) => writeln!(out, "    values[{}] = {word}", ints.len() + k),
                Place::Stack(k) => writeln!(out, "    poke64(lifted_stack + {}, {word})", TOP + shadow + 8 * k as u64),
            };
        }
        let _ = writeln!(out, "    r := lifted_machine!({:#x}, values)\n    lifted_check!()", f.at);
        let (before, given) = f.or_none("r[0]".into());
        out.push_str(&before);
        if let Some(value) = f.through() {
            let _ = writeln!(out, "    {value}\n}}");
            return;
        }
        match f.ret {
            'i' => out.push_str("    r[0]\n"),
            'b' => out.push_str("    (r[0] & 255) != 0\n"),
            'f' => out.push_str("    frombits(r[1])\n"),
            's' => {
                let _ = writeln!(out, "    given := {given}\n    text := lifted_text(given)\n    lifted_free!(given)\n    text");
            }
            'I' | 'F' => {
                let item = if f.ret == 'F' { "frombits(peek64(given + 8 * i))" } else { "peek64(given + 8 * i)" };
                let _ = writeln!(out, "    given := {given}\n    count := peek64(lifted_state + 8)\n    result := each i in 0..count -> {item}\n    lifted_free!(given)\n    result");
            }
            _ => {}
        }
        out.push_str("}\n");
    }
}

/// Everything after the memory: the helpers and the functions the library offers.
pub(super) fn exports(arch: Arch, os: Os, library: &Library) -> String {
    let (ints, floats, _) = convention(arch, os);
    let count = ints.len() + floats.len();
    let n = library.functions.len();
    let (offered, own) = library.functions.split_at(n - 2);
    let (error, free) = (&own[0], &own[1]);
    let zeros = vec!["0"; count].join(", ");
    let mut out = format!(
        "\nfn lifted_values() -> [int] {{\n    [{zeros}]\n}}\n\
         \nfn lifted_ready() {{\n    if peek64(lifted_state) == 0 {{\n        lifted_load()\n        poke64(lifted_state, 1)\n    }}\n}}\n\
         {LIFTED_TEXT}\n// The library's own last error, passed on as this one's.\nfn lifted_check!() {{\n    r := lifted_machine!({:#x}, lifted_values())\n    if r[0] != 0 {{\n        message := lifted_text(r[0])\n        if slice(message, 0, 5) == \"exit \" {{\n            code := 0\n            for i in 5..len(message) {{\n                code = code * 10 + ord(slice(message, i, i + 1)) - 48\n            }}\n            exit! code\n        }}\n        assert(false, message)\n    }}\n}}\n\
         \nfn lifted_free!(given: int) {{\n    values := lifted_values()\n    values[0] = given\n    lifted_machine!({:#x}, values)\n}}\n",
        error.at, free.at
    );
    let writer = Writer { arch, os };
    for f in offered {
        writer.stub(&mut out, f);
    }
    out
}

/// The top of the machine function: where its stack is, what it was given, and where it returns.
pub(super) fn entry(arch: Arch, os: Os, finish: &str) -> Vec<String> {
    let (ints, floats, _) = convention(arch, os);
    let mut setup = vec![format!("sp := lifted_stack + {TOP}")];
    setup.extend(ints.iter().chain(&floats).enumerate().map(|(i, r)| format!("{r} = values[{i}]")));
    match arch {
        Arch::Arm64 => {
            setup.push(format!("x30 = {finish}"));
            if os == Os::Windows {
                setup.push("x18 = lifted_teb".into());
            }
        }
        Arch::X64 => setup.extend(["sp = sp - 8".into(), format!("poke64(sp, {finish})")]),
    }
    setup
}
