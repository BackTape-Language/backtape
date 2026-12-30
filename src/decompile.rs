//! Back to BackTape. If the program carries its source, that is the answer. Otherwise a `.btb`
//! is rewritten from its IR, and machine code is translated instruction by instruction.

use crate::btb;
use crate::image;
use crate::ir::*;
use crate::lift;
use crate::unwasm;
use std::fmt::Write;

/// A str from a zero-ended one in raw memory.
pub const LIFTED_TEXT: &str = "\nfn lifted_text(p: int) -> str {
    parts: [str] := []
    i := 0
    while peek8(p + i) != 0 {
        push(parts, chr(peek8(p + i)))
        i += 1
    }
    join(parts, \"\")
}
";

pub fn decompile(file: &[u8], name: &str) -> Result<String, String> {
    if btb::is_btb(file) {
        let program = btb::decode(file).ok_or("this .btb file is damaged")?;
        return Ok(program.source.unwrap_or_else(|| from_ir(&program.module, name)));
    }
    if let Some(source) = btb::embedded_source(file) {
        return Ok(source);
    }
    if file.starts_with(b"\0asm") {
        return unwasm::decompile(file, name);
    }
    lift::lift(&image::load(file)?, name, btb::marker(file).is_some())
}

fn operand(o: Op) -> String {
    match o {
        Op::V(v) => format!("v{v}"),
        Op::C(i64::MIN) => "(-9223372036854775807 - 1)".into(),
        Op::C(c) if c < 0 => format!("({c})"),
        Op::C(c) => c.to_string(),
    }
}

fn choose(condition: String) -> String {
    format!("if {condition} {{ 1 }} else {{ 0 }}")
}

fn binary(k: BinK, a: Op, b: Op) -> String {
    use BinK::*;
    let (x, y) = (operand(a), operand(b));
    let float = |op: &str| format!("bits(frombits({x}) {op} frombits({y}))");
    let test = |op: &str| choose(format!("frombits({x}) {op} frombits({y})"));
    match k {
        Add => format!("{x} + {y}"),
        Sub => format!("{x} - {y}"),
        Mul => format!("{x} * {y}"),
        SDiv => format!("{x} / {y}"),
        SRem => format!("{x} % {y}"),
        UDiv => format!("udiv({x}, {y})"),
        URem => format!("urem({x}, {y})"),
        And => format!("{x} & {y}"),
        Or => format!("{x} | {y}"),
        Xor => format!("{x} ^ {y}"),
        Shl => format!("{x} << {y}"),
        Shr => format!("ushr({x}, {y})"),
        Sar => format!("{x} >> {y}"),
        MulH => format!("mulh({x}, {y})"),
        UMulH => format!("umulh({x}, {y})"),
        FAdd => float("+"),
        FSub => float("-"),
        FMul => float("*"),
        FDiv => float("/"),
        Eq => choose(format!("{x} == {y}")),
        Ne => choose(format!("{x} != {y}")),
        Lt => choose(format!("{x} < {y}")),
        Le => choose(format!("{x} <= {y}")),
        ULt => choose(format!("ult({x}, {y})")),
        ULe => choose(format!("ule({x}, {y})")),
        FEq => test("=="),
        FNe => test("!="),
        FLt => test("<"),
        FLe => test("<="),
    }
}

fn unary(k: UnK, a: Op) -> String {
    let x = operand(a);
    match k {
        UnK::Neg => format!("-{x}"),
        UnK::Not => format!("~{x}"),
        UnK::IToF => format!("bits(float({x}))"),
        UnK::FToI => format!("int(frombits({x}))"),
        UnK::FNeg => format!("bits(-frombits({x}))"),
        UnK::FSqrt => format!("bits(sqrt(frombits({x})))"),
        UnK::FFloor => format!("bits(floor(frombits({x})))"),
        UnK::FAbs => format!("bits(abs(frombits({x})))"),
    }
}

/// Each function keeps its shape: numbered values, and a block number to jump with.
fn from_ir(m: &Module, name: &str) -> String {
    let mut out = header(name);
    functions(&mut out, m, "");
    start(&mut out, m, true);
    out
}

pub fn header(name: &str) -> String {
    let mut out = format!("// Decompiled from {name} by bt {}.\n", env!("CARGO_PKG_VERSION"));
    out.push_str("// 'm' is the program's memory: variables first, then its constants.\n");
    out
}

/// The imports and the functions. `prefix` keeps their names clear of a library's own.
pub fn functions(out: &mut String, m: &Module, prefix: &str) {
    for (index, x) in m.imports.iter().enumerate() {
        if x.symbol != "spawn" {
            let signature = match x.symbol.as_str() {
                "write" | "read" => "(a: int, b: int, c: int) -> int",
                "open" => "(a: int, b: int) -> int",
                "close" | "exit" | "sleep" | "join" => "(a: int)",
                "alloc" | "isatty" | "exists" => "(a: int) -> int",
                _ => "() -> int",
            };
            let mut signature = signature.to_string();
            // A WebAssembly import, like a float one, says how many values it takes by its calls.
            if x.float_params != 0 || x.float_ret || x.lib.starts_with("wasi") || x.lib == "wasm" {
                // A library function of the program's own: its calls say how many values it takes.
                let arity = m.funcs.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts).find_map(|i| match i {
                    Inst::CallExt(_, n, args) if *n == index => Some(args.len()),
                    _ => None,
                });
                let list: Vec<String> = (0..arity.unwrap_or(0))
                    .map(|i| format!("a{i}: {}", if x.float_params >> i & 1 != 0 { "float" } else { "int" }))
                    .collect();
                signature = format!("({}) -> {}", list.join(", "), if x.float_ret { "float" } else { "int" });
            }
            let _ = writeln!(out, "extern \"{}\" \"{}\" fn os_{}{signature}", x.lib, x.symbol, x.symbol);
        }
    }

    // Functions that are called through a pointer are known by their number.
    let mut pointed: Vec<usize> = Vec::new();
    let mut arities: Vec<usize> = Vec::new();
    for i in m.funcs.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
        match i {
            Inst::FuncAddr(_, f) if !pointed.contains(f) => pointed.push(*f),
            Inst::CallPtr(_, _, a) if !arities.contains(&a.len()) => arities.push(a.len()),
            // In a library the call that is guarded is one more call through a pointer.
            Inst::Protect(..) if !arities.contains(&1) => arities.push(1),
            _ => {}
        }
    }
    for &n in &arities {
        let params: String = (0..n).map(|i| format!(", p{i}: int")).collect();
        let pass: String = (0..n).map(|i| format!(", p{i}")).collect();
        let _ = write!(out, "\nfn {prefix}call{n}!(m: int, f: int{params}) -> int {{\n    match f {{\n");
        for &f in pointed.iter().filter(|&&f| m.funcs[f].params as usize == n) {
            let _ = writeln!(out, "        {f} => return {prefix}f{f}!(m{pass})");
        }
        out.push_str("        else => exit! 70\n    }\n    0\n}\n");
    }

    for (id, f) in m.funcs.iter().enumerate() {
        let params: String = (0..f.params).map(|i| format!(", p{i}: int")).collect();
        let _ = write!(out, "\nfn {prefix}f{id}!(m: int{params}) -> int {{\n");
        for v in 0..f.nvregs {
            let from = if v < f.params { format!("p{v}") } else { "0".into() };
            let _ = writeln!(out, "    v{v} := {from}");
        }
        out.push_str("    pc := 0\n    while true {\n        match pc {\n");
        for (b, block) in f.blocks.iter().enumerate() {
            let _ = writeln!(out, "            {b} => {{");
            for i in &block.insts {
                let line = statement(m, i, prefix);
                let _ = writeln!(out, "                {line}");
            }
            let end = match &block.term {
                Term::Jmp(t) => format!("pc = {t}"),
                Term::Br(c, a, b) => format!("pc = if {} != 0 {{ {a} }} else {{ {b} }}", operand(*c)),
                Term::Ret(v) => format!("return {}", operand(*v)),
                Term::Switch(v, cases, other) => {
                    let arms: String = cases.iter().map(|(k, t)| format!("{k} => pc = {t}\n                    ")).collect();
                    format!("match {} {{\n                    {arms}else => pc = {other}\n                }}", operand(*v))
                }
                Term::Trap => "exit! 70".into(),
            };
            let _ = write!(out, "                {end}\n            }}\n");
        }
        out.push_str("            else => exit! 70\n        }\n    }\n}\n");
    }
}

/// How many words `data` needs behind the variables.
pub fn size(m: &Module) -> usize {
    m.bss.next_multiple_of(16) as usize + m.data.len() + 8
}

/// The lines that put the constants into `memory`.
pub fn constants(out: &mut String, m: &Module, memory: &str) {
    let bss = m.bss.next_multiple_of(16) as usize;
    for (i, word) in m.data.chunks(8).enumerate() {
        let mut b = [0; 8];
        b[..word.len()].copy_from_slice(word);
        if u64::from_le_bytes(b) != 0 {
            let _ = writeln!(out, "poke64({memory} + {}, {:#x})", bss + i * 8, u64::from_le_bytes(b));
        }
    }
}

/// The top-level code of a program. `arguments`: hand them over as a native system would.
pub fn start(out: &mut String, m: &Module, arguments: bool) {
    let _ = write!(out, "\n// ---- start ----\nm := bytes({})\n", size(m));
    constants(out, m, "m");
    if arguments {
        out.push_str(
            "words := args!()\nargv := bytes((len(words) + 2) * 8)\npoke64(argv, addr(\"program\") + 16)\nfor i in 0..len(words) {\n    poke64(argv + (i + 1) * 8, addr(words[i]) + 16)\n}\npoke64(m + 8, len(words) + 1)\npoke64(m + 16, argv)\n",
        );
    }
    let _ = writeln!(out, "f{}!(m)", m.main);
}

fn statement(m: &Module, i: &Inst, prefix: &str) -> String {
    let bss = m.bss.next_multiple_of(16);
    let args = |a: &[Op]| a.iter().map(|o| operand(*o)).collect::<Vec<_>>().join(", ");
    let more = |a: &[Op]| a.iter().map(|o| format!(", {}", operand(*o))).collect::<String>();
    let assign = |d: &Option<V>, call: String| d.map_or(call.clone(), |d| format!("v{d} = {call}"));
    match i {
        #[cfg(feature = "hypo")]
        Inst::Lanes(..) | Inst::Entry(..) | Inst::Race(..) | Inst::Lane(..) | Inst::Pick(..) => unreachable!("only made right before machine code"),
        Inst::Mov(d, a) => format!("v{d} = {}", operand(*a)),
        Inst::Bin(k, d, a, b) => format!("v{d} = {}", binary(*k, *a, *b)),
        Inst::Un(k, d, a) => format!("v{d} = {}", unary(*k, *a)),
        Inst::Load(d, a, off, size) => format!("v{d} = peek{}({} + {off})", size * 8, operand(*a)),
        Inst::Store(a, off, v, size) => format!("poke{}({} + {off}, {})", size * 8, operand(*a), operand(*v)),
        Inst::Call(d, f, a) => assign(d, format!("{prefix}f{f}!(m{})", more(a))),
        Inst::CallPtr(d, p, a) => assign(d, format!("{prefix}call{}!(m, {}{})", a.len(), operand(*p), more(a))),
        Inst::CallExt(d, x, a) => {
            let symbol = &m.imports[*x].symbol;
            // No threads here: reporting failure makes the runtime do that share itself.
            let import = &m.imports[*x];
            let call = if symbol == "spawn" {
                "0".into()
            } else if import.float_params == 0 {
                format!("os_{symbol}({})", args(a))
            } else {
                let list: Vec<String> = a
                    .iter()
                    .enumerate()
                    .map(|(i, &o)| match import.float_params >> i & 1 {
                        0 => operand(o),
                        _ => format!("frombits({})", operand(o)),
                    })
                    .collect();
                format!("os_{symbol}({})", list.join(", "))
            };
            assign(d, if import.float_ret { format!("bits({call})") } else { call })
        }
        Inst::Syscall(d, a) => format!("v{d} = syscall!({})", args(a)),
        Inst::FuncAddr(d, f) => format!("v{d} = {f}"),
        Inst::Data(d, off) => format!("v{d} = m + {}", bss + off),
        Inst::Bss(d, off) => format!("v{d} = m + {off}"),
        Inst::Clone(d, ..) => format!("v{d} = -11"),
        // Only a library has these: the call runs plainly, and an escape ends it with the message.
        Inst::Protect(d, f, a, ..) if !prefix.is_empty() => {
            format!("{prefix}call1!(m, {}, {})\n                v{d} = 0", operand(*f), operand(*a))
        }
        Inst::Protect(d, ..) => format!("v{d} = 1"),
        Inst::Escape(area) if !prefix.is_empty() => format!("{prefix}escaped!({})", operand(*area)),
        Inst::Escape(..) => "exit! 70".to_string(),
    }
}
