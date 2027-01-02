//! Reads the WebAssembly `bt` wrote back into IR, for `bt decompile`. It knows the shapes
//! `wasm.rs` writes and no others: any other module is refused.

use crate::clib::bt_type;
use crate::decompile::{self, LIFTED_TEXT};
use crate::image::{self, Library};
use crate::ir::*;
use std::fmt::Write;

const NOT_OURS: &str = "only WebAssembly that bt built can be decompiled";

struct Bytes<'a> {
    at: usize,
    data: &'a [u8],
}

impl<'a> Bytes<'a> {
    fn byte(&mut self) -> Option<u8> {
        let b = *self.data.get(self.at)?;
        self.at += 1;
        Some(b)
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    /// Passes over `wanted`, or gives up.
    fn expect(&mut self, wanted: &[u8]) -> Option<()> {
        let found = self.data.get(self.at..self.at + wanted.len())? == wanted;
        self.at += wanted.len();
        found.then_some(())
    }

    fn leb(&mut self, signed: bool) -> Option<i64> {
        let (mut v, mut shift) = (0i64, 0);
        loop {
            let b = self.byte()?;
            if shift > 63 {
                return None;
            }
            v |= i64::from(b & 0x7F) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                if signed && shift < 64 && b & 0x40 != 0 {
                    v |= -1 << shift;
                }
                return Some(v);
            }
        }
    }

    fn number(&mut self) -> Option<usize> {
        usize::try_from(self.leb(false)?).ok()
    }

    fn take(&mut self) -> Option<&'a [u8]> {
        let n = self.number()?;
        let out = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(out)
    }

    fn name(&mut self) -> Option<String> {
        String::from_utf8(self.take()?.to_vec()).ok()
    }

    /// A list: how many, then each.
    fn each<T>(&mut self, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n = self.number()?;
        (0..n).map(|_| item(self)).collect()
    }

    /// `local.get` or `i64.const`.
    fn operand(&mut self) -> Option<Op> {
        match self.byte()? {
            0x20 => Some(Op::V(self.number()? as V)),
            0x42 => Some(Op::C(self.leb(true)?)),
            _ => None,
        }
    }
}

/// What an instruction has left on the stack, waiting to be given a name.
enum Item {
    Value(Op),
    /// Wrapped to an address: the value and what is added to it.
    Address(Op, i64),
    Bin(BinK, Op, Op),
    Un(UnK, Op),
    Load(Op, i64, u8),
    Call(usize, Vec<Op>),
    CallPtr(Op, Vec<Op>),
    CallExt(usize, Vec<Op>),
}

struct Shapes {
    /// Parameters and results of each type.
    types: Vec<(usize, usize)>,
    /// Parameters of each of the module's functions.
    params: Vec<usize>,
    /// For each import: its number of parameters and results.
    imports: Vec<(usize, usize)>,
    /// How many of the functions are the program's; the two after them multiply.
    own: usize,
}

fn operand_of(item: Item) -> Option<Op> {
    match item {
        Item::Value(o) | Item::Address(o, 0) => Some(o),
        _ => None,
    }
}

fn arguments(stack: &mut Vec<Item>, n: usize) -> Option<Vec<Op>> {
    let from = stack.len().checked_sub(n)?;
    stack.drain(from..).map(operand_of).collect()
}

fn named(item: Item, d: Option<V>) -> Option<Inst> {
    Some(match (item, d) {
        (Item::Call(f, a), d) => Inst::Call(d, f, a),
        (Item::CallPtr(f, a), d) => Inst::CallPtr(d, f, a),
        (Item::CallExt(x, a), d) => Inst::CallExt(d, x, a),
        (Item::Value(o), Some(d)) => Inst::Mov(d, o),
        (Item::Bin(k, a, b), Some(d)) => Inst::Bin(k, d, a, b),
        (Item::Un(k, a), Some(d)) => Inst::Un(k, d, a),
        (Item::Load(a, offset, size), Some(d)) => Inst::Load(d, a, offset, size),
        _ => return None,
    })
}

/// `pc = to`, then the branch back to the top.
fn jump(c: &mut Bytes) -> Option<usize> {
    c.expect(&[0x41])?;
    let to = usize::try_from(c.leb(true)?).ok()?;
    c.expect(&[0x21])?;
    c.number()?;
    c.expect(&[0x0C])?;
    c.number()?;
    Some(to)
}

fn block(c: &mut Bytes, shapes: &Shapes, memory_grow: usize, next: usize) -> Option<Block> {
    let mut insts = Vec::new();
    let mut stack: Vec<Item> = Vec::new();
    let mut cases = Vec::new();
    let mut switched = None;
    loop {
        // The jump to the block that follows is left out.
        if c.peek()? == 0x0B {
            return Some(Block { insts, term: Term::Jmp(next) });
        }
        let op = c.byte()?;
        let bin = match op {
            0x7C => Some(BinK::Add),
            0x7D => Some(BinK::Sub),
            0x7E => Some(BinK::Mul),
            0x80 => Some(BinK::UDiv),
            0x81 => Some(BinK::SRem),
            0x82 => Some(BinK::URem),
            0x83 => Some(BinK::And),
            0x84 => Some(BinK::Or),
            0x85 => Some(BinK::Xor),
            0x86 => Some(BinK::Shl),
            0x87 => Some(BinK::Sar),
            0x88 => Some(BinK::Shr),
            0x51 => Some(BinK::Eq),
            0x52 => Some(BinK::Ne),
            0x53 => Some(BinK::Lt),
            0x54 => Some(BinK::ULt),
            0x57 => Some(BinK::Le),
            0x58 => Some(BinK::ULe),
            0x61 => Some(BinK::FEq),
            0x62 => Some(BinK::FNe),
            0x63 => Some(BinK::FLt),
            0x65 => Some(BinK::FLe),
            0xA0 => Some(BinK::FAdd),
            0xA1 => Some(BinK::FSub),
            0xA2 => Some(BinK::FMul),
            0xA3 => Some(BinK::FDiv),
            _ => None,
        };
        if let Some(k) = bin {
            let b = operand_of(stack.pop()?)?;
            let a = operand_of(stack.pop()?)?;
            stack.push(Item::Bin(k, a, b));
            continue;
        }
        let un = match op {
            0xB9 => Some(UnK::IToF),
            0x9A => Some(UnK::FNeg),
            0x9F => Some(UnK::FSqrt),
            0x9C => Some(UnK::FFloor),
            0x99 => Some(UnK::FAbs),
            0xFC => {
                c.expect(&[0x06])?;
                Some(UnK::FToI)
            }
            _ => None,
        };
        if let Some(k) = un {
            let a = operand_of(stack.pop()?)?;
            stack.push(Item::Un(k, a));
            continue;
        }
        match op {
            0x20 => stack.push(Item::Value(Op::V(c.number()? as V))),
            0x42 => stack.push(Item::Value(Op::C(c.leb(true)?))),
            0x21 => {
                let d = c.number()? as V;
                insts.push(named(stack.pop()?, Some(d))?);
            }
            // Only the type changes.
            0xAC | 0xAD | 0xBD | 0xBF => {}
            0x23 => {
                let base = c.byte()?;
                c.expect(&[0x42])?;
                let offset = u32::try_from(c.leb(true)?).ok()?;
                c.expect(&[0x7C, 0x21])?;
                let d = c.number()? as V;
                insts.push(match base {
                    0 => Inst::Data(d, offset),
                    1 => Inst::Bss(d, offset),
                    2 => Inst::FuncAddr(d, offset as usize),
                    _ => return None,
                });
            }
            0xA7 => {
                let address = match stack.pop()? {
                    Item::Bin(BinK::Add, a, Op::C(offset)) => Item::Address(a, offset),
                    item => Item::Address(operand_of(item)?, 0),
                };
                stack.push(address);
            }
            0x31 | 0x33 | 0x35 | 0x29 | 0x3C | 0x3D | 0x3E | 0x37 => {
                c.expect(&[0])?;
                let more = c.leb(false)?;
                let size = match op {
                    0x31 | 0x3C => 1,
                    0x33 | 0x3D => 2,
                    0x35 | 0x3E => 4,
                    _ => 8,
                };
                if matches!(op, 0x31 | 0x33 | 0x35 | 0x29) {
                    let Item::Address(a, offset) = stack.pop()? else { return None };
                    stack.push(Item::Load(a, offset.checked_add(more)?, size));
                } else {
                    let v = operand_of(stack.pop()?)?;
                    let Item::Address(a, offset) = stack.pop()? else { return None };
                    insts.push(Inst::Store(a, offset.checked_add(more)?, v, size));
                }
            }
            0x10 => {
                let f = c.number()?;
                if let Some(&(params, results)) = shapes.imports.get(f) {
                    let call = Item::CallExt(f, arguments(&mut stack, params)?);
                    if results == 0 {
                        insts.push(named(call, None)?);
                    } else {
                        stack.push(call);
                    }
                    continue;
                }
                let f = f - shapes.imports.len();
                if f < shapes.own {
                    let call = Item::Call(f, arguments(&mut stack, shapes.params[f])?);
                    stack.push(call);
                } else {
                    let mut a = arguments(&mut stack, 2)?.into_iter();
                    let k = if f == shapes.own { BinK::UMulH } else { BinK::MulH };
                    stack.push(Item::Bin(k, a.next()?, a.next()?));
                }
            }
            0x11 => {
                let kind = c.number()?;
                c.expect(&[0])?;
                let f = operand_of(stack.pop()?)?;
                let args = arguments(&mut stack, shapes.types.get(kind)?.0)?;
                stack.push(Item::CallPtr(f, args));
            }
            0x40 => {
                c.expect(&[0])?;
                let a = operand_of(stack.pop()?)?;
                stack.push(Item::CallExt(memory_grow, vec![a]));
            }
            // A division that may be the smallest int over -1.
            0x04 if c.peek()? == 0x7E => {
                c.expect(&[0x7E, 0x42, 0])?;
                c.operand()?;
                c.expect(&[0x7D, 0x05])?;
                let (a, b) = (c.operand()?, c.operand()?);
                c.expect(&[0x7F, 0x0B])?;
                stack.pop()?;
                stack.push(Item::Bin(BinK::SDiv, a, b));
            }
            // One case of a switch.
            0x04 => {
                c.expect(&[0x40])?;
                let Item::Bin(BinK::Eq, v, Op::C(key)) = stack.pop()? else { return None };
                switched = Some(v);
                cases.push((key, jump(c)?));
                c.expect(&[0x0B])?;
            }
            0x41 => {
                c.at -= 1;
                let Bytes { at, data } = *c;
                let mut ahead = Bytes { at, data };
                ahead.expect(&[0x41])?;
                ahead.leb(true)?;
                let term = if ahead.peek()? == 0x41 {
                    let mut both = [0; 2];
                    for to in &mut both {
                        c.expect(&[0x41])?;
                        *to = usize::try_from(c.leb(true)?).ok()?;
                    }
                    let condition = c.operand()?;
                    c.expect(&[0x42, 0, 0x52, 0x1B, 0x21])?;
                    c.number()?;
                    c.expect(&[0x0C])?;
                    c.number()?;
                    Term::Br(condition, both[0], both[1])
                } else {
                    let to = jump(c)?;
                    match switched {
                        Some(v) => Term::Switch(v, cases, to),
                        None => Term::Jmp(to),
                    }
                };
                return Some(Block { insts, term });
            }
            0x0F => {
                let v = operand_of(stack.pop()?)?;
                return Some(Block { insts, term: Term::Ret(v) });
            }
            0x00 => return Some(Block { insts, term: Term::Trap }),
            // A call whose result nobody wants, or the area of a `throw`.
            0x1A => {
                let item = stack.pop()?;
                if c.peek()? == 0x08 {
                    c.expect(&[0x08, 0])?;
                    insts.push(Inst::Escape(operand_of(item)?));
                } else {
                    insts.push(named(item, None)?);
                }
            }
            // A protected call. The result was set to 1 just before.
            0x02 => {
                c.expect(&[0x40, 0x1F, 0x40, 1, 0, 0, 0])?;
                let (arg, f) = (c.operand()?, c.operand()?);
                c.expect(&[0xA7, 0x11])?;
                c.number()?;
                c.expect(&[0, 0x1A, 0x42, 0, 0x21])?;
                let d = c.number()? as V;
                c.expect(&[0x0B, 0x0B])?;
                insts.pop()?;
                insts.push(Inst::Protect(d, f, arg, Op::C(0), Op::C(0)));
            }
            _ => return None,
        }
    }
}

fn function(body: &[u8], params: usize, shapes: &Shapes, memory_grow: usize) -> Option<Func> {
    let mut c = Bytes { at: 0, data: body };
    c.expect(&[2])?;
    let locals = c.number()?;
    c.expect(&[0x7E, 1, 0x7F])?;
    let looped = c.peek()? == 0x03;
    let mut count = 1;
    if looped {
        c.expect(&[0x03, 0x40])?;
        count = 0;
        while c.data.get(c.at..c.at + 2)? == [0x02, 0x40] && c.data.get(c.at + 2) != Some(&0x1F) {
            c.at += 2;
            count += 1;
        }
        c.expect(&[0x20])?;
        c.number()?;
        c.expect(&[0x0E])?;
        c.each(Bytes::number)?;
        c.number()?;
    }
    let mut blocks = Vec::new();
    for b in 0..count {
        if looped {
            c.expect(&[0x0B])?;
        }
        blocks.push(block(&mut c, shapes, memory_grow, b + 1)?);
    }
    let nvregs = u32::try_from(params.checked_add(locals)?).ok()?;
    Some(Func { name: String::new(), params: params as u32, nvregs, blocks })
}

fn read(file: &[u8]) -> Option<(Module, Option<Library>)> {
    let mut c = Bytes { at: 0, data: file };
    c.expect(b"\0asm\x01\0\0\0")?;
    let mut module = Module::default();
    let mut shapes = Shapes { types: Vec::new(), params: Vec::new(), imports: Vec::new(), own: 0 };
    let (mut bodies, mut start, mut library) = (Vec::new(), None, None);
    while c.at < file.len() {
        let id = c.byte()?;
        let mut s = Bytes { at: 0, data: c.take()? };
        match id {
            0 => {
                if s.name()? == "backtape.lib" {
                    library = image::library(&s.data[s.at..], 0);
                }
            }
            1 => {
                shapes.types = s.each(|s| {
                    s.expect(&[0x60])?;
                    Some((s.take()?.len(), s.take()?.len()))
                })?;
            }
            2 => {
                for (lib, symbol, kind) in s.each(|s| {
                    let entry = (s.name()?, s.name()?);
                    s.expect(&[0])?;
                    Some((entry.0, entry.1, s.number()?))
                })? {
                    shapes.imports.push(*shapes.types.get(kind)?);
                    module.imports.push(Import { lib, symbol, float_params: 0, float_ret: false });
                }
            }
            3 => {
                for kind in s.each(Bytes::number)? {
                    shapes.params.push(shapes.types.get(kind)?.0);
                }
            }
            6 => {
                let values = s.each(|s| {
                    s.expect(&[0x7E, 0, 0x42])?;
                    let value = s.leb(true)?;
                    s.expect(&[0x0B])?;
                    Some(value)
                })?;
                module.bss = u32::try_from(*values.get(3)?).ok()?;
            }
            7 => {
                for (label, what, number) in s.each(|s| Some((s.name()?, s.byte()?, s.number()?)))? {
                    if what == 0 && label == "_start" {
                        start = Some(number);
                    }
                }
            }
            9 => {
                s.expect(&[1, 0, 0x41, 1, 0x0B])?;
                shapes.own = s.number()?;
            }
            10 => bodies = s.each(Bytes::take)?,
            11 => {
                s.expect(&[1, 0, 0x41])?;
                s.leb(true)?;
                s.expect(&[0x0B])?;
                module.data = s.take()?.to_vec();
            }
            _ => {}
        }
    }
    let memory_grow = module.imports.len();
    if shapes.own > bodies.len() || shapes.own > shapes.params.len() {
        return None;
    }
    for i in 0..shapes.own {
        let f = function(bodies[i], shapes.params[i], &shapes, memory_grow)?;
        module.funcs.push(f);
    }
    module.imports.push(Import { lib: "wasm".into(), symbol: "memory_grow".into(), float_params: 0, float_ret: false });
    for (id, f) in module.funcs.iter_mut().enumerate() {
        f.name = format!("f{id}");
    }
    if let Some(start) = start {
        let mut body = Bytes { at: 0, data: bodies.get(start.checked_sub(shapes.imports.len())?)? };
        body.expect(&[0, 0x10])?;
        module.main = body.number()?.checked_sub(shapes.imports.len())?;
    }
    // Every number that names something must name something that is there.
    let mut insts = module.funcs.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts);
    if insts.any(|i| matches!(i, Inst::FuncAddr(_, f) if *f >= module.funcs.len())) {
        return None;
    }
    let known = |at: u64| (at as usize) < module.funcs.len();
    let sound = module.main < module.funcs.len() && library.as_ref().is_none_or(|l| l.functions.iter().all(|f| known(f.at)));
    (sound && (start.is_some() || library.is_some())).then_some((module, library))
}

/// The library's table as `export fn`s, each calling what the host called.
fn stubs(out: &mut String, m: &Module, library: &Library) {
    // The last three are its `alloc`, `error` and `free`.
    let (offered, own) = library.functions.split_at(library.functions.len() - 3);
    let free = own[2].at;
    let _ = write!(
        out,
        "\n// ---- what the library offers ----\nmem := $ bytes({})\nlifted_state := $ bytes(16)\n\
         \nfn lifted_load() {{\n",
        decompile::size(m)
    );
    let mut memory = String::new();
    decompile::constants(&mut memory, m, "mem");
    memory.lines().for_each(|l| {
        let _ = writeln!(out, "    {l}");
    });
    out.push_str("}\n\nfn lifted_ready() {\n    if peek64(lifted_state) == 0 {\n        lifted_load()\n        poke64(lifted_state, 1)\n    }\n}\n");
    out.push_str(LIFTED_TEXT);
    // Where the glue keeps what went wrong, counted from the area an escape goes to.
    out.push_str("\n// What the call that escaped would have reported.\nfn lifted_escaped!(area: int) {\n    if peek64(area - 32) == 2 {\n        exit! peek64(area - 24)\n    }\n    assert(false, lifted_text(peek64(area - 24)))\n}\n");
    for f in offered {
        let params: Vec<String> = f.params.chars().enumerate().map(|(i, c)| format!("p{i}: {}", bt_type(c))).collect();
        let arrow = if f.ret == 'v' { String::new() } else { format!(" -> {}{}", bt_type(f.ret), if f.optional { "?" } else { "" }) };
        let _ = writeln!(out, "\nexport fn {}!({}){arrow} {{\n    lifted_ready()", f.symbol, params.join(", "));
        let mut words = vec!["mem".to_string()];
        for (i, c) in f.params.chars().enumerate() {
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
        let call = format!("lifted_f{}!({})", f.at, words.join(", "));
        let (before, call) = f.or_none(call);
        out.push_str(&before);
        if let Some(value) = f.through() {
            let _ = writeln!(out, "    {value}\n}}");
            continue;
        }
        let _ = match f.ret {
            'v' => writeln!(out, "    {call}"),
            'i' => writeln!(out, "    {call}"),
            'b' => writeln!(out, "    r := {call}\n    (r & 255) != 0"),
            'f' => writeln!(out, "    frombits({call})"),
            's' => writeln!(out, "    given := {call}\n    text := lifted_text(given)\n    lifted_f{free}!(mem, given)\n    text"),
            _ => {
                let item = if f.ret == 'F' { "frombits(peek64(given + 8 * i))" } else { "peek64(given + 8 * i)" };
                writeln!(out, "    given := {call}\n    count := peek64(lifted_state + 8)\n    result := each i in 0..count -> {item}\n    lifted_f{free}!(mem, given)\n    result")
            }
        };
        out.push_str("}\n");
    }
}

pub fn decompile(file: &[u8], name: &str) -> Result<String, String> {
    let (module, library) = read(file).ok_or(NOT_OURS)?;
    let mut out = decompile::header(name);
    let flag = if library.is_some() { " --lib" } else { "" };
    let _ = writeln!(out, "// It only builds for WebAssembly:  bt build FILE{flag} --target wasm");
    match library {
        Some(library) => {
            decompile::functions(&mut out, &module, "lifted_");
            stubs(&mut out, &module, &library);
        }
        None => {
            decompile::functions(&mut out, &module, "");
            // The arguments come from WebAssembly's own imports.
            decompile::start(&mut out, &module, false);
        }
    }
    Ok(out)
}
