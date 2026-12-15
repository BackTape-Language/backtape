//! The `.btb` file: portable IR, plus the compressed source unless it was stripped.
//! Also the compression and the marker used to tuck source into native executables.

use crate::ir::*;

const MAGIC: &[u8; 4] = b"BTB\x01";
/// Marks embedded source inside a native executable.
pub const SOURCE_MARK: &[u8; 12] = b"\0\xB7BACKTAPE\x01\0";
const MAX_VREGS: u64 = 1 << 20;

pub struct Btb {
    pub module: Module,
    pub source: Option<String>,
}

pub fn is_btb(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// LZSS: a flag byte, then eight items, each a literal or a (distance, length) pair.
pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_le_bytes().to_vec();
    let mut table = vec![usize::MAX; 1 << 14];
    let (mut i, mut flags, mut bit) = (0, 0, 8);
    while i < data.len() {
        if bit == 8 {
            flags = out.len();
            out.push(0);
            bit = 0;
        }
        let mut found = (0, 0);
        if i + 3 <= data.len() {
            let h = (u32::from_le_bytes([data[i], data[i + 1], data[i + 2], 0]).wrapping_mul(2654435761) >> 18) as usize;
            let at = std::mem::replace(&mut table[h], i);
            if at != usize::MAX && i - at <= 0xFFFF {
                let length = data[at..].iter().zip(&data[i..]).take(258).take_while(|(a, b)| a == b).count();
                if length >= 4 {
                    found = (i - at, length);
                }
            }
        }
        if found.1 > 0 {
            out[flags] |= 1 << bit;
            out.extend_from_slice(&(found.0 as u16).to_le_bytes());
            out.push((found.1 - 4) as u8);
            i += found.1;
        } else {
            out.push(data[i]);
            i += 1;
        }
        bit += 1;
    }
    out
}

pub fn decompress(data: &[u8]) -> Option<Vec<u8>> {
    let size = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
    // Each input byte yields at most 258 output bytes.
    if size > data.len().saturating_mul(258) {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    let mut rest = &data[4..];
    let mut take = |n: usize| {
        let (head, tail) = rest.split_at_checked(n)?;
        rest = tail;
        Some(head)
    };
    while out.len() < size {
        let flags = take(1)?[0];
        for bit in 0..8 {
            if out.len() >= size {
                break;
            }
            if flags & (1 << bit) == 0 {
                out.push(take(1)?[0]);
            } else {
                let pair = take(3)?;
                let distance = u16::from_le_bytes([pair[0], pair[1]]) as usize;
                let start = out.len().checked_sub(distance).filter(|_| distance > 0)?;
                for k in 0..pair[2] as usize + 4 {
                    out.push(out[start + k]);
                }
            }
        }
    }
    (out.len() == size).then_some(out)
}

/// The bytes to append to an executable's constants so that it can be decompiled exactly.
pub fn embed(source: &str) -> Vec<u8> {
    let packed = compress(source.as_bytes());
    let mut out = SOURCE_MARK.to_vec();
    out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&packed);
    out
}

pub fn embedded_source(file: &[u8]) -> Option<String> {
    let at = file.windows(SOURCE_MARK.len()).rposition(|w| w == SOURCE_MARK)? + SOURCE_MARK.len();
    let len = u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize;
    String::from_utf8(decompress(file.get(at + 4..at.checked_add(4 + len)?)?)?).ok()
}

struct Writer(Vec<u8>);

impl Writer {
    fn num(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }

    fn int(&mut self, v: i64) {
        self.num(((v << 1) ^ (v >> 63)) as u64);
    }

    fn bytes(&mut self, b: &[u8]) {
        self.num(b.len() as u64);
        self.0.extend_from_slice(b);
    }

    fn op(&mut self, o: Op) {
        match o {
            Op::V(v) => {
                self.0.push(0);
                self.num(v as u64);
            }
            Op::C(c) => {
                self.0.push(1);
                self.int(c);
            }
        }
    }

    fn ops(&mut self, ops: &[Op]) {
        self.num(ops.len() as u64);
        ops.iter().for_each(|o| self.op(*o));
    }

    fn dest(&mut self, d: &Option<V>) {
        self.num(d.map_or(0, |v| v as u64 + 1));
    }

    fn inst(&mut self, i: &Inst) {
        let tag = |w: &mut Writer, t: u8, d: V| {
            w.0.push(t);
            w.num(d as u64);
        };
        match i {
            Inst::Mov(d, a) => {
                tag(self, 0, *d);
                self.op(*a);
            }
            Inst::Bin(k, d, a, b) => {
                tag(self, 1, *d);
                self.0.push(BIN_KINDS.iter().position(|x| x == k).unwrap() as u8);
                self.op(*a);
                self.op(*b);
            }
            Inst::Un(k, d, a) => {
                tag(self, 2, *d);
                self.0.push(UN_KINDS.iter().position(|x| x == k).unwrap() as u8);
                self.op(*a);
            }
            Inst::Load(d, a, off, size) => {
                tag(self, 3, *d);
                self.op(*a);
                self.int(*off);
                self.0.push(*size);
            }
            Inst::Store(a, off, v, size) => {
                self.0.push(4);
                self.op(*a);
                self.int(*off);
                self.op(*v);
                self.0.push(*size);
            }
            Inst::Call(d, f, args) => {
                self.0.push(5);
                self.dest(d);
                self.num(*f as u64);
                self.ops(args);
            }
            Inst::CallPtr(d, p, args) => {
                self.0.push(6);
                self.dest(d);
                self.op(*p);
                self.ops(args);
            }
            Inst::CallExt(d, x, args) => {
                self.0.push(7);
                self.dest(d);
                self.num(*x as u64);
                self.ops(args);
            }
            Inst::Syscall(d, args) => {
                tag(self, 8, *d);
                self.ops(args);
            }
            Inst::FuncAddr(d, f) => {
                tag(self, 9, *d);
                self.num(*f as u64);
            }
            Inst::Data(d, off) => {
                tag(self, 10, *d);
                self.num(*off as u64);
            }
            Inst::Bss(d, off) => {
                tag(self, 11, *d);
                self.num(*off as u64);
            }
            Inst::Clone(d, f, a, s, c) => {
                tag(self, 12, *d);
                [f, a, s, c].into_iter().for_each(|o| self.op(*o));
            }
            Inst::Protect(d, f, a, s, c) => {
                tag(self, 13, *d);
                [f, a, s, c].into_iter().for_each(|o| self.op(*o));
            }
            Inst::Escape(a) => {
                self.0.push(14);
                self.op(*a);
            }
        }
    }

    fn term(&mut self, t: &Term) {
        match t {
            Term::Jmp(to) => {
                self.0.push(0);
                self.num(*to as u64);
            }
            Term::Br(c, a, b) => {
                self.0.push(1);
                self.op(*c);
                self.num(*a as u64);
                self.num(*b as u64);
            }
            Term::Ret(v) => {
                self.0.push(2);
                self.op(*v);
            }
            Term::Switch(v, cases, other) => {
                self.0.push(3);
                self.op(*v);
                self.num(cases.len() as u64);
                for (k, to) in cases {
                    self.int(*k);
                    self.num(*to as u64);
                }
                self.num(*other as u64);
            }
            Term::Trap => self.0.push(4),
        }
    }
}

pub fn encode(m: &Module, source: Option<&str>) -> Vec<u8> {
    let mut w = Writer(MAGIC.to_vec());
    match source {
        Some(s) => {
            w.0.push(1);
            w.bytes(&compress(s.as_bytes()));
        }
        None => w.0.push(0),
    }
    w.num(m.main as u64);
    w.num(m.bss as u64);
    w.bytes(&m.data);
    w.num(m.imports.len() as u64);
    for i in &m.imports {
        w.bytes(i.lib.as_bytes());
        // Only float imports say so, which keeps older files readable.
        if i.float_params == 0 && !i.float_ret {
            w.bytes(i.symbol.as_bytes());
        } else {
            w.bytes(format!("{}\t{}:{}", i.symbol, i.float_params, u8::from(i.float_ret)).as_bytes());
        }
    }
    w.num(m.funcs.len() as u64);
    for f in &m.funcs {
        w.num(f.params as u64);
        w.num(f.nvregs as u64);
        w.num(f.blocks.len() as u64);
        for b in &f.blocks {
            w.num(b.insts.len() as u64);
            b.insts.iter().for_each(|i| w.inst(i));
            w.term(&b.term);
        }
    }
    w.0
}

/// Every read is checked: the file may be anything.
struct Reader<'a> {
    data: &'a [u8],
}

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.data.split_first()?;
        self.data = rest;
        Some(b)
    }

    fn num(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= ((b & 0x7F) as u64) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }

    fn int(&mut self) -> Option<i64> {
        let v = self.num()?;
        Some((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    fn below(&mut self, limit: usize) -> Option<usize> {
        let v = self.num()?;
        (v < limit as u64).then_some(v as usize)
    }

    /// A count of things that each take at least one byte.
    fn count(&mut self) -> Option<usize> {
        let n = self.num()?;
        (n <= self.data.len() as u64).then_some(n as usize)
    }

    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = self.count()?;
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Some(head.to_vec())
    }

    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?).ok()
    }
}

struct FuncLimits {
    vregs: usize,
    blocks: usize,
    funcs: usize,
    imports: usize,
}

impl FuncLimits {
    fn reg(&self, r: &mut Reader) -> Option<V> {
        r.below(self.vregs).map(|v| v as V)
    }

    fn op(&self, r: &mut Reader) -> Option<Op> {
        match r.byte()? {
            0 => Some(Op::V(self.reg(r)?)),
            1 => Some(Op::C(r.int()?)),
            _ => None,
        }
    }

    fn ops(&self, r: &mut Reader) -> Option<Vec<Op>> {
        (0..r.count()?).map(|_| self.op(r)).collect()
    }

    fn dest(&self, r: &mut Reader) -> Option<Option<V>> {
        let v = r.below(self.vregs + 1)?;
        Some(v.checked_sub(1).map(|v| v as V))
    }

    fn size(&self, r: &mut Reader) -> Option<u8> {
        r.byte().filter(|s| matches!(s, 1 | 2 | 4 | 8))
    }

    fn inst(&self, r: &mut Reader) -> Option<Inst> {
        Some(match r.byte()? {
            0 => Inst::Mov(self.reg(r)?, self.op(r)?),
            1 => {
                let d = self.reg(r)?;
                let k = *BIN_KINDS.get(r.byte()? as usize)?;
                Inst::Bin(k, d, self.op(r)?, self.op(r)?)
            }
            2 => {
                let d = self.reg(r)?;
                let k = *UN_KINDS.get(r.byte()? as usize)?;
                Inst::Un(k, d, self.op(r)?)
            }
            3 => Inst::Load(self.reg(r)?, self.op(r)?, r.int()?, self.size(r)?),
            4 => Inst::Store(self.op(r)?, r.int()?, self.op(r)?, self.size(r)?),
            5 => Inst::Call(self.dest(r)?, r.below(self.funcs)?, self.ops(r)?),
            6 => Inst::CallPtr(self.dest(r)?, self.op(r)?, self.ops(r)?),
            7 => Inst::CallExt(self.dest(r)?, r.below(self.imports)?, self.ops(r)?),
            8 => Inst::Syscall(self.reg(r)?, self.ops(r)?),
            9 => Inst::FuncAddr(self.reg(r)?, r.below(self.funcs)?),
            10 => Inst::Data(self.reg(r)?, u32::try_from(r.num()?).ok()?),
            11 => Inst::Bss(self.reg(r)?, u32::try_from(r.num()?).ok()?),
            12 => Inst::Clone(self.reg(r)?, self.op(r)?, self.op(r)?, self.op(r)?, self.op(r)?),
            13 => Inst::Protect(self.reg(r)?, self.op(r)?, self.op(r)?, self.op(r)?, self.op(r)?),
            14 => Inst::Escape(self.op(r)?),
            _ => return None,
        })
    }

    fn term(&self, r: &mut Reader) -> Option<Term> {
        Some(match r.byte()? {
            0 => Term::Jmp(r.below(self.blocks)?),
            1 => Term::Br(self.op(r)?, r.below(self.blocks)?, r.below(self.blocks)?),
            2 => Term::Ret(self.op(r)?),
            3 => {
                let v = self.op(r)?;
                let mut cases = Vec::new();
                for _ in 0..r.count()? {
                    cases.push((r.int()?, r.below(self.blocks)?));
                }
                Term::Switch(v, cases, r.below(self.blocks)?)
            }
            4 => Term::Trap,
            _ => return None,
        })
    }
}

pub fn decode(file: &[u8]) -> Option<Btb> {
    let mut r = Reader { data: file.strip_prefix(MAGIC)? };
    let source = match r.byte()? {
        0 => None,
        1 => Some(String::from_utf8(decompress(&r.bytes()?)?).ok()?),
        _ => return None,
    };
    let main = r.num()? as usize;
    let bss = u32::try_from(r.num()?).ok().filter(|&b| b <= 1 << 24)?;
    let data = r.bytes()?;
    let mut imports = Vec::new();
    for _ in 0..r.count()? {
        let (lib, mut symbol) = (r.text()?, r.text()?);
        let (mut float_params, mut float_ret) = (0, false);
        if let Some((name, kinds)) = symbol.split_once('\t') {
            let (mask, ret) = kinds.split_once(':')?;
            (float_params, float_ret) = (mask.parse().ok()?, ret == "1");
            symbol = name.to_string();
        }
        imports.push(Import { lib, symbol, float_params, float_ret });
    }
    let nfuncs = r.count()?;
    let mut funcs = Vec::new();
    for id in 0..nfuncs {
        let params = r.below(MAX_VREGS as usize)? as u32;
        let nvregs = r.below(MAX_VREGS as usize)? as u32;
        let nblocks = r.count()?;
        if params > nvregs || nblocks == 0 {
            return None;
        }
        let limits = FuncLimits { vregs: nvregs as usize, blocks: nblocks, funcs: nfuncs, imports: imports.len() };
        let mut blocks = Vec::new();
        for _ in 0..nblocks {
            let mut insts = Vec::new();
            for _ in 0..r.count()? {
                insts.push(limits.inst(&mut r)?);
            }
            blocks.push(Block { insts, term: limits.term(&mut r)? });
        }
        funcs.push(Func { name: format!("f{id}"), params, nvregs, blocks });
    }
    // Calls must pass what the callee expects to find in its registers.
    let params: Vec<u32> = funcs.iter().map(|f| f.params).collect();
    let fits = funcs.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts).all(|i| match i {
        Inst::Call(_, f, args) => args.len() == params[*f] as usize,
        _ => true,
    });
    if main >= funcs.len() || funcs[main].params != 0 || !fits || !r.data.is_empty() {
        return None;
    }
    let guard = vec![false; funcs.len()];
    Some(Btb { module: Module { exports: Vec::new(), floats: Vec::new(), funcs, imports, data, bss, main, guard, overflow: None }, source })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_round_trips() {
        let mut data = b"print! \"tape tape tape tape\"\n".repeat(500);
        data.extend((0..=255u8).cycle().take(3000));
        for input in [&data[..], b"", b"a", &[0; 100_000]] {
            assert_eq!(decompress(&compress(input)).as_deref(), Some(input));
        }
        assert!(compress(&data).len() < data.len() / 4);
    }

    #[test]
    fn damaged_files_are_refused_not_trusted() {
        let source = "print! \"hi\"";
        let module = crate::compile::compile(source, std::path::Path::new("t.bt"), crate::compile::Target::Vm).unwrap();
        let good = encode(&module, Some(source));
        assert_eq!(decode(&good).unwrap().source.as_deref(), Some(source));
        for cut in 0..good.len() {
            assert!(decode(&good[..cut]).is_none());
        }
        // Flipped bytes may or may not still parse; they must never panic.
        for at in (0..good.len()).step_by(7) {
            let mut bad = good.clone();
            bad[at] ^= 0x5A;
            let _ = decode(&bad);
        }
    }
}
