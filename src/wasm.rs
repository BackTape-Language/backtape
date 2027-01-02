//! WebAssembly output. Every value is an `i64`, as in the IR; a function with more than one block
//! is a loop around a jump table. Programs talk to WASI.

use crate::ir::*;

const I32: u8 = 0x7F;
const I64: u8 = 0x7E;
const F64: u8 = 0x7C;
/// Where the constants go; the zeroed memory follows.
const DATA: u32 = 1024;
// The globals that hold where the constants, the zeroed memory and the functions start.
const CONSTANTS: u8 = 0;
const ZEROED: u8 = 1;
const TABLE: u8 = 2;

/// How the host passes one value, and how it widens to the `i64` used inside.
#[derive(Clone, Copy)]
enum Value {
    Int,
    Float,
    Bool,
    Pointer,
}

impl Value {
    fn kind(self) -> u8 {
        match self {
            Value::Int => I64,
            Value::Float => F64,
            Value::Bool | Value::Pointer => I32,
        }
    }
}

/// What the host calls one export with and gets from it: what C on 32-bit WebAssembly would.
pub struct Signature {
    params: Vec<Value>,
    result: Option<Value>,
}

impl Signature {
    /// From the letters of a library's table: what it gives and what it takes, as in `clib`.
    pub fn of(gives: &str, params: &str) -> Signature {
        let value = |c| match c {
            'i' => Value::Int,
            'f' => Value::Float,
            'b' => Value::Bool,
            _ => Value::Pointer,
        };
        let mut words = Vec::new();
        for c in params.chars().filter(|&c| c != '-') {
            match c {
                'I' | 'F' => words.extend([Value::Pointer, Value::Int]),
                _ => words.push(value(c)),
            }
        }
        // A number or a bool that may be none goes through a pointer, as the length of an array does.
        let through = matches!(gives, "?i" | "?f" | "?b");
        let ret = if through { 'b' } else { gives.trim_start_matches('?').chars().next().unwrap_or('v') };
        if through || matches!(ret, 'I' | 'F') {
            words.push(Value::Pointer);
        }
        let result = (ret != 'v').then(|| value(ret));
        Signature { params: words, result }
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

fn sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
            return;
        }
    }
}

fn name(out: &mut Vec<u8>, s: &str) {
    uleb(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// A section or function body: its length, then its bytes.
fn sized(out: &mut Vec<u8>, bytes: &[u8]) {
    uleb(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A section that is a list.
fn section(out: &mut Vec<u8>, id: u8, items: &[Vec<u8>]) {
    let mut body = Vec::new();
    uleb(&mut body, items.len() as u64);
    items.iter().for_each(|i| body.extend_from_slice(i));
    out.push(id);
    sized(out, &body);
}

/// The WASI calls the runtime makes: symbol, parameters, result.
const WASI: &[(&str, &[u8], Option<u8>)] = &[
    ("args_get", &[I32, I32], Some(I32)),
    ("args_sizes_get", &[I32, I32], Some(I32)),
    ("clock_time_get", &[I32, I64, I32], Some(I32)),
    ("fd_close", &[I32], Some(I32)),
    ("fd_fdstat_get", &[I32, I32], Some(I32)),
    ("fd_read", &[I32, I32, I32, I32], Some(I32)),
    ("fd_write", &[I32, I32, I32, I32], Some(I32)),
    ("path_filestat_get", &[I32, I32, I32, I32, I32], Some(I32)),
    ("path_open", &[I32, I32, I32, I32, I32, I64, I64, I32, I32], Some(I32)),
    ("poll_oneoff", &[I32, I32, I32, I32], Some(I32)),
    ("proc_exit", &[I32], None),
];

/// An imported function: its number, parameters and result.
type Imported = (u32, &'static [u8], Option<u8>);

struct Writer<'a> {
    types: Vec<Vec<u8>>,
    module: &'a Module,
    /// For each import: its function number and signature, or `None` for `memory.grow`.
    imports: Vec<Option<Imported>>,
    /// The number of the first of the module's own functions.
    first: u32,
    bss: u32,
    /// Something is thrown, so the module declares the one tag it throws.
    throws: bool,
}

impl Writer<'_> {
    fn kind(&mut self, params: &[u8], results: &[u8]) -> u32 {
        let mut t = vec![0x60];
        sized(&mut t, params);
        sized(&mut t, results);
        let found = self.types.iter().position(|x| *x == t);
        found.unwrap_or_else(|| {
            self.types.push(t);
            self.types.len() - 1
        }) as u32
    }

    fn helper(&self, k: BinK) -> u32 {
        let after = self.first + self.module.funcs.len() as u32;
        after + u32::from(k == BinK::MulH)
    }

    fn get(&self, out: &mut Vec<u8>, o: Op) {
        match o {
            Op::V(v) => {
                out.push(0x20);
                uleb(out, v as u64);
            }
            Op::C(c) => {
                out.push(0x42);
                sleb(out, c);
            }
        }
    }

    fn set(out: &mut Vec<u8>, v: V) {
        out.push(0x21);
        uleb(out, v as u64);
    }

    /// Leaves the address as an `i32` and gives the offset to put in the instruction.
    fn address(&self, out: &mut Vec<u8>, at: Op, offset: i64) -> u32 {
        self.get(out, at);
        let small = u32::try_from(offset).ok();
        if small.is_none() {
            out.push(0x42);
            sleb(out, offset);
            out.push(0x7C);
        }
        out.push(0xA7);
        small.unwrap_or(0)
    }

    fn binary(&self, out: &mut Vec<u8>, k: BinK, a: Op, b: Op) {
        use BinK::*;
        let code = match k {
            Add => 0x7C,
            Sub => 0x7D,
            Mul => 0x7E,
            SDiv => 0x7F,
            UDiv => 0x80,
            SRem => 0x81,
            URem => 0x82,
            And => 0x83,
            Or => 0x84,
            Xor => 0x85,
            Shl => 0x86,
            Sar => 0x87,
            Shr => 0x88,
            Eq => 0x51,
            Ne => 0x52,
            Lt => 0x53,
            ULt => 0x54,
            Le => 0x57,
            ULe => 0x58,
            FEq => 0x61,
            FNe => 0x62,
            FLt => 0x63,
            FLe => 0x65,
            FAdd => 0xA0,
            FSub => 0xA1,
            FMul => 0xA2,
            FDiv => 0xA3,
            MulH | UMulH => {
                self.get(out, a);
                self.get(out, b);
                out.push(0x10);
                uleb(out, self.helper(k) as u64);
                return;
            }
        };
        let floats = matches!(k, FEq | FNe | FLt | FLe | FAdd | FSub | FMul | FDiv);
        if k == SDiv {
            // The smallest int over -1 traps here; the other targets wrap around.
            self.get(out, b);
            out.extend_from_slice(&[0x42, 0x7F, 0x51, 0x04, I64, 0x42, 0]);
            self.get(out, a);
            out.extend_from_slice(&[0x7D, 0x05]);
        }
        for side in [a, b] {
            self.get(out, side);
            if floats {
                out.push(0xBF);
            }
        }
        out.push(code);
        if k == SDiv {
            out.push(0x0B);
        }
        if k.is_compare() {
            out.push(0xAD);
        } else if floats {
            out.push(0xBD);
        }
    }

    fn unary(&self, out: &mut Vec<u8>, k: UnK, a: Op) {
        match k {
            UnK::Neg => {
                out.extend_from_slice(&[0x42, 0]);
                self.get(out, a);
                out.push(0x7D);
                return;
            }
            UnK::Not => {
                self.get(out, a);
                out.extend_from_slice(&[0x42, 0x7F, 0x85]);
                return;
            }
            _ => self.get(out, a),
        }
        match k {
            UnK::IToF => out.extend_from_slice(&[0xB9, 0xBD]),
            UnK::FToI => out.extend_from_slice(&[0xBF, 0xFC, 0x06]),
            UnK::FNeg => out.extend_from_slice(&[0xBF, 0x9A, 0xBD]),
            UnK::FSqrt => out.extend_from_slice(&[0xBF, 0x9F, 0xBD]),
            UnK::FFloor => out.extend_from_slice(&[0xBF, 0x9C, 0xBD]),
            UnK::FAbs => out.extend_from_slice(&[0xBF, 0x99, 0xBD]),
            UnK::Neg | UnK::Not => unreachable!(),
        }
    }

    /// A base global plus `offset`: how an address is told from a number when reading back.
    fn based(&self, out: &mut Vec<u8>, base: u8, offset: i64, d: V) {
        out.extend_from_slice(&[0x23, base]);
        self.get(out, Op::C(offset));
        out.push(0x7C);
        Self::set(out, d);
    }

    fn instruction(&mut self, out: &mut Vec<u8>, i: &Inst) {
        match i {
            #[cfg(feature = "hypo")]
            Inst::Lanes(..) | Inst::Entry(..) | Inst::Race(..) | Inst::Lane(..) | Inst::Pick(..) => unreachable!("only made right before machine code"),
            Inst::Mov(d, a) => {
                self.get(out, *a);
                Self::set(out, *d);
            }
            Inst::Bin(k, d, a, b) => {
                self.binary(out, *k, *a, *b);
                Self::set(out, *d);
            }
            Inst::Un(k, d, a) => {
                self.unary(out, *k, *a);
                Self::set(out, *d);
            }
            Inst::Load(d, a, offset, size) => {
                let offset = self.address(out, *a, *offset);
                out.push(match size {
                    1 => 0x31,
                    2 => 0x33,
                    4 => 0x35,
                    _ => 0x29,
                });
                out.push(0);
                uleb(out, offset as u64);
                Self::set(out, *d);
            }
            Inst::Store(a, offset, v, size) => {
                let offset = self.address(out, *a, *offset);
                self.get(out, *v);
                out.push(match size {
                    1 => 0x3C,
                    2 => 0x3D,
                    4 => 0x3E,
                    _ => 0x37,
                });
                out.push(0);
                uleb(out, offset as u64);
            }
            Inst::Call(d, f, args) => {
                args.iter().for_each(|&a| self.get(out, a));
                out.push(0x10);
                uleb(out, (self.first as usize + f) as u64);
                match d {
                    Some(d) => Self::set(out, *d),
                    None => out.push(0x1A),
                }
            }
            Inst::CallPtr(d, f, args) => {
                args.iter().for_each(|&a| self.get(out, a));
                self.get(out, *f);
                out.extend_from_slice(&[0xA7, 0x11]);
                let kind = self.kind(&vec![I64; args.len()], &[I64]);
                uleb(out, kind as u64);
                out.push(0);
                match d {
                    Some(d) => Self::set(out, *d),
                    None => out.push(0x1A),
                }
            }
            Inst::CallExt(d, x, args) => match self.imports[*x] {
                None => {
                    self.get(out, args[0]);
                    out.extend_from_slice(&[0xA7, 0x40, 0, 0xAC]);
                    match d {
                        Some(d) => Self::set(out, *d),
                        None => out.push(0x1A),
                    }
                }
                Some((number, params, result)) => {
                    for (&a, &t) in args.iter().zip(params) {
                        self.get(out, a);
                        if t == I32 {
                            out.push(0xA7);
                        }
                    }
                    out.push(0x10);
                    uleb(out, number as u64);
                    if result.is_some() {
                        out.push(0xAD);
                        match d {
                            Some(d) => Self::set(out, *d),
                            None => out.push(0x1A),
                        }
                    }
                }
            },
            // Entry 0 of the table stays empty, so that no function is "null".
            Inst::FuncAddr(d, f) => self.based(out, TABLE, *f as i64, *d),
            Inst::Data(d, offset) => self.based(out, CONSTANTS, *offset as i64, *d),
            Inst::Bss(d, offset) => self.based(out, ZEROED, *offset as i64, *d),
            // The result is 1 unless the call comes back: an escape lands after the block.
            Inst::Protect(d, f, a, ..) => {
                self.get(out, Op::C(1));
                Self::set(out, *d);
                // It names the tag, whether or not anything throws it.
                self.throws = true;
                out.extend_from_slice(&[0x02, 0x40, 0x1F, 0x40, 1, 0, 0, 0]);
                self.get(out, *a);
                self.get(out, *f);
                out.extend_from_slice(&[0xA7, 0x11]);
                let kind = self.kind(&[I64], &[I64]);
                uleb(out, kind as u64);
                out.extend_from_slice(&[0, 0x1A]);
                self.get(out, Op::C(0));
                Self::set(out, *d);
                out.extend_from_slice(&[0x0B, 0x0B]);
            }
            // The area is of no use to `throw`, but reading back needs it.
            Inst::Escape(area) => {
                self.throws = true;
                self.get(out, *area);
                out.extend_from_slice(&[0x1A, 0x08, 0]);
            }
            Inst::Syscall(..) | Inst::Clone(..) => out.push(0x00),
        }
    }

    fn function(&mut self, f: &Func) -> Vec<u8> {
        let mut out = Vec::new();
        let locals = f.nvregs - f.params;
        let count = f.blocks.len() as u32;
        // The other values, then the number of the block to run.
        let label = f.nvregs;
        out.push(2);
        uleb(&mut out, locals as u64);
        out.push(I64);
        out.extend_from_slice(&[1, I32]);
        let looped = count > 1;
        if looped {
            out.extend_from_slice(&[0x03, 0x40]);
            (0..count).for_each(|_| out.extend_from_slice(&[0x02, 0x40]));
            out.push(0x20);
            uleb(&mut out, label as u64);
            out.push(0x0E);
            uleb(&mut out, count as u64);
            (0..count).for_each(|i| uleb(&mut out, i as u64));
            uleb(&mut out, 0);
        }
        for (b, block) in f.blocks.iter().enumerate() {
            if looped {
                out.push(0x0B);
            }
            block.insts.iter().for_each(|i| self.instruction(&mut out, i));
            // How many blocks are still open: that is how far out the loop is.
            let depth = count - 1 - b as u32;
            let go = |out: &mut Vec<u8>, to: usize, deeper: u32| {
                out.push(0x41);
                sleb(out, to as i64);
                out.push(0x21);
                uleb(out, label as u64);
                out.push(0x0C);
                uleb(out, (depth + deeper) as u64);
            };
            match &block.term {
                // The next block is what follows anyway.
                Term::Jmp(t) if *t == b + 1 => {}
                Term::Jmp(t) => go(&mut out, *t, 0),
                Term::Br(c, yes, no) => {
                    for to in [yes, no] {
                        out.push(0x41);
                        sleb(&mut out, *to as i64);
                    }
                    self.get(&mut out, *c);
                    out.extend_from_slice(&[0x42, 0, 0x52, 0x1B, 0x21]);
                    uleb(&mut out, label as u64);
                    out.push(0x0C);
                    uleb(&mut out, depth as u64);
                }
                Term::Ret(v) => {
                    self.get(&mut out, *v);
                    out.push(0x0F);
                }
                Term::Switch(v, cases, other) => {
                    for (key, to) in cases {
                        self.get(&mut out, *v);
                        self.get(&mut out, Op::C(*key));
                        out.extend_from_slice(&[0x51, 0x04, 0x40]);
                        go(&mut out, *to, 1);
                        out.push(0x0B);
                    }
                    go(&mut out, *other, 0);
                }
                Term::Trap => out.push(0x00),
            }
        }
        if looped {
            out.push(0x0B);
        }
        out.extend_from_slice(&[0x00, 0x0B]);
        out
    }
}

/// The high half of a 64 by 64 bit product, without and with signs.
fn high_products(first: u32) -> [Vec<u8>; 2] {
    let get = |out: &mut Vec<u8>, v: u8| out.extend_from_slice(&[0x20, v]);
    let number = |out: &mut Vec<u8>, c: i64| {
        out.push(0x42);
        sleb(out, c);
    };
    // Locals 2..8: the four halves, then the two middle products.
    let mut unsigned = vec![1, 6, I64];
    for (from, high, to) in [(0, false, 2), (0, true, 3), (1, false, 4), (1, true, 5)] {
        get(&mut unsigned, from);
        number(&mut unsigned, if high { 32 } else { 0xFFFF_FFFF });
        unsigned.push(if high { 0x88 } else { 0x83 });
        unsigned.extend_from_slice(&[0x21, to]);
    }
    for (a, b, to) in [(2, 5, 6), (3, 4, 7)] {
        get(&mut unsigned, a);
        get(&mut unsigned, b);
        unsigned.extend_from_slice(&[0x7E, 0x21, to]);
    }
    // (low*low >> 32) + low halves of the middle ones, whose carry joins the top.
    get(&mut unsigned, 2);
    get(&mut unsigned, 4);
    unsigned.push(0x7E);
    number(&mut unsigned, 32);
    unsigned.push(0x88);
    for middle in [6, 7] {
        get(&mut unsigned, middle);
        number(&mut unsigned, 0xFFFF_FFFF);
        unsigned.extend_from_slice(&[0x83, 0x7C]);
    }
    number(&mut unsigned, 32);
    unsigned.push(0x88);
    get(&mut unsigned, 3);
    get(&mut unsigned, 5);
    unsigned.extend_from_slice(&[0x7E, 0x7C]);
    for middle in [6, 7] {
        get(&mut unsigned, middle);
        number(&mut unsigned, 32);
        unsigned.extend_from_slice(&[0x88, 0x7C]);
    }
    unsigned.push(0x0B);

    // Signed: take back what each negative operand added.
    let mut signed = vec![0];
    get(&mut signed, 0);
    get(&mut signed, 1);
    signed.push(0x10);
    uleb(&mut signed, first as u64);
    for (a, b) in [(0, 1), (1, 0)] {
        get(&mut signed, a);
        number(&mut signed, 63);
        signed.push(0x87);
        get(&mut signed, b);
        signed.extend_from_slice(&[0x83, 0x7D]);
    }
    signed.push(0x0B);
    [unsigned, signed]
}

/// What is written around the module's functions.
pub enum Kind<'a> {
    /// A program: `_start` runs `main`.
    Program,
    /// A library: each of the module's exports, with what the host passes and gets; and the table
    /// `bt decompile` reads, when `bt` is to translate it later.
    Library(&'a [Signature], &'a [u8]),
}

pub fn write(module: &Module, kind: Kind) -> Result<Vec<u8>, String> {
    let mut w = Writer { types: Vec::new(), module, imports: Vec::new(), first: 0, bss: 0, throws: false };
    w.bss = (DATA + module.data.len() as u32).next_multiple_of(16);
    let mut imports = Vec::new();
    for import in &module.imports {
        if import.lib == "wasm" && import.symbol == "memory_grow" {
            w.imports.push(None);
            continue;
        }
        let known = WASI.iter().find(|x| import.lib == "wasi_snapshot_preview1" && x.0 == import.symbol);
        let Some(&(symbol, params, result)) = known else {
            return Err(format!("WebAssembly has no C libraries: extern \"{}\" \"{}\" cannot be used", import.lib, import.symbol));
        };
        let number = imports.len() as u32;
        let mut entry = Vec::new();
        name(&mut entry, &import.lib);
        name(&mut entry, symbol);
        entry.push(0);
        let results: Vec<u8> = result.into_iter().collect();
        uleb(&mut entry, w.kind(params, &results) as u64);
        imports.push(entry);
        w.imports.push(Some((number, params, result)));
    }
    w.first = imports.len() as u32;

    let mut functions = Vec::new();
    let mut bodies = Vec::new();
    let mut add = |w: &mut Writer, functions: &mut Vec<Vec<u8>>, kind: u32, body: Vec<u8>| {
        let mut entry = Vec::new();
        uleb(&mut entry, kind as u64);
        functions.push(entry);
        let mut whole = Vec::new();
        sized(&mut whole, &body);
        bodies.push(whole);
        w.first + functions.len() as u32 - 1
    };
    for f in &module.funcs {
        let kind = w.kind(&vec![I64; f.params as usize], &[I64]);
        let body = w.function(f);
        add(&mut w, &mut functions, kind, body);
    }
    let two = w.kind(&[I64, I64], &[I64]);
    for body in high_products(w.first + module.funcs.len() as u32) {
        add(&mut w, &mut functions, two, body);
    }

    if let Kind::Library(..) = kind
        && let Some((taken, _)) = module.exports.iter().find(|e| e.0 == "memory")
    {
        return Err(format!("'{taken}' is a name WebAssembly already uses, so call it something else"));
    }
    let mut exports = Vec::new();
    let export = |label: &str, what: u8, number: u32, exports: &mut Vec<Vec<u8>>| {
        let mut entry = Vec::new();
        name(&mut entry, label);
        entry.push(what);
        uleb(&mut entry, number as u64);
        exports.push(entry);
    };
    export("memory", 2, 0, &mut exports);
    match &kind {
        Kind::Program => {
            let mut body = vec![0, 0x10];
            uleb(&mut body, (w.first as usize + module.main) as u64);
            body.extend_from_slice(&[0x1A, 0x0B]);
            let none = w.kind(&[], &[]);
            let number = add(&mut w, &mut functions, none, body);
            export("_start", 0, number, &mut exports);
        }
        Kind::Library(signatures, _) => {
            for ((label, func), signature) in module.exports.iter().zip(signatures.iter()) {
                let mut body = vec![0];
                for (i, &t) in signature.params.iter().enumerate() {
                    body.push(0x20);
                    uleb(&mut body, i as u64);
                    match t {
                        Value::Bool => body.push(0xAC),
                        Value::Pointer => body.push(0xAD),
                        Value::Float => body.push(0xBD),
                        Value::Int => {}
                    }
                }
                body.push(0x10);
                uleb(&mut body, (w.first as usize + func) as u64);
                match signature.result {
                    None => body.push(0x1A),
                    Some(Value::Bool | Value::Pointer) => body.push(0xA7),
                    Some(Value::Float) => body.push(0xBF),
                    Some(Value::Int) => {}
                }
                body.push(0x0B);
                let results: Vec<u8> = signature.result.map(Value::kind).into_iter().collect();
                let params: Vec<u8> = signature.params.iter().map(|v| v.kind()).collect();
                let shape = w.kind(&params, &results);
                let number = add(&mut w, &mut functions, shape, body);
                export(label, 0, number, &mut exports);
            }
        }
    }

    // The table, for calls through a function's address.
    let mut table = vec![0x70, 0];
    uleb(&mut table, module.funcs.len() as u64 + 1);
    let mut elements = vec![0, 0x41, 1, 0x0B];
    uleb(&mut elements, module.funcs.len() as u64);
    (0..module.funcs.len() as u64).for_each(|f| uleb(&mut elements, w.first as u64 + f));

    let mut memory = vec![0];
    uleb(&mut memory, (w.bss as u64 + module.bss as u64).div_ceil(65536) + 1);
    let tag = w.throws.then(|| {
        let mut tag = vec![0];
        uleb(&mut tag, w.kind(&[], &[]) as u64);
        tag
    });
    let mut data = vec![0, 0x41];
    sleb(&mut data, DATA as i64);
    data.push(0x0B);
    sized(&mut data, &module.data);

    let mut out = b"\0asm\x01\0\0\0".to_vec();
    section(&mut out, 1, &w.types);
    section(&mut out, 2, &imports);
    section(&mut out, 3, &functions);
    section(&mut out, 4, &[table]);
    section(&mut out, 5, &[memory]);
    if let Some(tag) = tag {
        section(&mut out, 13, &[tag]);
    }
    let global = |value: i64| {
        let mut g = vec![I64, 0, 0x42];
        sleb(&mut g, value);
        g.push(0x0B);
        g
    };
    // The last is how much zeroed memory there is, which only reading back asks.
    let zeroed = module.bss as i64;
    section(&mut out, 6, &[global(DATA as i64), global(w.bss as i64), global(1), global(zeroed)]);
    section(&mut out, 7, &exports);
    section(&mut out, 9, &[elements]);
    section(&mut out, 10, &bodies);
    section(&mut out, 11, &[data]);
    if let Kind::Library(_, table) = kind {
        let mut custom = Vec::new();
        name(&mut custom, "backtape.lib");
        custom.extend_from_slice(table);
        out.push(0);
        sized(&mut out, &custom);
    }
    Ok(out)
}
