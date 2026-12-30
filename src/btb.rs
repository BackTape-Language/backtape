//! The `.btb` file: portable IR, plus the compressed source unless it was stripped.
//! Also the compression and the marker used to tuck source into native executables.

use crate::ir::*;
use crate::sha256;

const MAGIC: &[u8; 4] = b"BTB\x01";
/// The mark 1.6 and earlier put before embedded source in a native file.
pub const SOURCE_MARK: &[u8; 12] = b"\0\xB7BACKTAPE\x01\0";
/// The mark every build from 1.7 on carries: a [`Marker`], then the source if it was kept.
pub const MARK: &[u8; 12] = b"\0\xB7BACKTAPE\x02\0";
/// Bytes of checksum at the end of a format 3 file.
const CHECK: usize = 8;
const MAX_VREGS: u64 = 1 << 20;

pub struct Btb {
    pub module: Module,
    pub source: Option<String>,
    pub marker: Option<Marker>,
}

/// What a build says about itself. A label anyone can edit, not a proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// The exact source is inside.
    pub mirrored: bool,
    pub version: [u8; 3],
    pub level: u8,
    /// The name of the source file. A program's stop messages carry it, so a rebuild needs it.
    pub name: String,
}

impl Marker {
    pub fn current(mirrored: bool, level: u8, name: &str) -> Marker {
        Marker { mirrored, version: numbers(env!("CARGO_PKG_VERSION")), level, name: name.into() }
    }

    /// Five bytes, then the name's length (two bytes) and the name.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![self.mirrored as u8, self.version[0], self.version[1], self.version[2], self.level];
        // shortcut: a name over 65535 bytes is cut, so such a build cannot be verified.
        let name = &self.name.as_bytes()[..self.name.len().min(65535)];
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name);
        out
    }

    /// The marker and how many bytes it took.
    pub fn from_bytes(b: &[u8]) -> Option<(Marker, usize)> {
        let head: &[u8; 7] = b.get(..7)?.try_into().ok()?;
        let len = u16::from_le_bytes([head[5], head[6]]) as usize;
        let name = String::from_utf8(b.get(7..7 + len)?.to_vec()).ok()?;
        (head[0] <= 1 && head[4] <= 3)
            .then_some((Marker { mirrored: head[0] == 1, version: [head[1], head[2], head[3]], level: head[4], name }, 7 + len))
    }
}

/// X, Y and Z of a version such as `2.1.3` or `2.1.3-beta.2`.
fn numbers(version: &str) -> [u8; 3] {
    let mut parts = version.split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    [next(), next(), next()]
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

/// The bytes to append to an executable's constants: the marker, and the source if it is kept,
/// so that the file can be decompiled exactly.
pub fn embed(source: Option<&str>, level: u8, name: &str) -> Vec<u8> {
    let mut out = MARK.to_vec();
    out.extend_from_slice(&Marker::current(source.is_some(), level, name).to_bytes());
    if let Some(source) = source {
        let packed = compress(source.as_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
    }
    out
}

/// Where the last [`MARK`] ends, and the marker after it.
fn marked(file: &[u8]) -> Option<(usize, Marker)> {
    let at = file.windows(MARK.len()).rposition(|w| w == MARK)? + MARK.len();
    let (marker, used) = Marker::from_bytes(file.get(at..)?)?;
    Some((at + used, marker))
}

/// The marker of a build from 1.7 or later: a program, library, Python module, wasm or `.btb`.
pub fn marker(file: &[u8]) -> Option<Marker> {
    if is_btb(file) {
        return decode(file)?.marker;
    }
    marked(file).map(|m| m.1)
}

fn unpack(file: &[u8], at: usize) -> Option<String> {
    let len = u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize;
    String::from_utf8(decompress(file.get(at + 4..at.checked_add(4 + len)?)?)?).ok()
}

pub fn embedded_source(file: &[u8]) -> Option<String> {
    if let Some((at, marker)) = marked(file) {
        return if marker.mirrored { unpack(file, at) } else { None };
    }
    let at = file.windows(SOURCE_MARK.len()).rposition(|w| w == SOURCE_MARK)? + SOURCE_MARK.len();
    unpack(file, at)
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
            #[cfg(feature = "hypo")]
            Inst::Lanes(..) | Inst::Entry(..) | Inst::Race(..) | Inst::Lane(..) | Inst::Pick(..) => unreachable!("only made right before machine code"),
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

pub fn encode(m: &Module, source: Option<&str>, level: u8, name: &str) -> Vec<u8> {
    let mut w = Writer(MAGIC.to_vec());
    w.0.push(3);
    w.0.extend_from_slice(&Marker::current(source.is_some(), level, name).to_bytes());
    if let Some(s) = source {
        w.bytes(&compress(s.as_bytes()));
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
    // Format 3: the first bytes of the SHA-256 of everything before them, so damage is noticed.
    let sum = sha256::sha256(&w.0);
    w.0.extend_from_slice(&sum[..CHECK]);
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
    let body = file.strip_prefix(MAGIC)?;
    // Format 2 (2.0) has no checksum and still loads; format 3 must match its own.
    let body = if body.first() == Some(&3) {
        let (rest, sum) = file.split_at(file.len().checked_sub(CHECK)?);
        if sha256::sha256(rest)[..CHECK] != *sum {
            return None;
        }
        rest.get(MAGIC.len()..)?
    } else {
        body
    };
    let mut r = Reader { data: body };
    // Files from 1.6 and earlier have format 0 or 1 and no marker.
    let (marker, source) = match r.byte()? {
        0 => (None, None),
        1 => (None, Some(String::from_utf8(decompress(&r.bytes()?)?).ok()?)),
        2 | 3 => {
            let mut raw = Vec::new();
            for _ in 0..7 {
                raw.push(r.byte()?);
            }
            let name_len = u16::from_le_bytes([raw[5], raw[6]]);
            for _ in 0..name_len {
                raw.push(r.byte()?);
            }
            let (marker, _) = Marker::from_bytes(&raw)?;
            let source = if marker.mirrored { Some(String::from_utf8(decompress(&r.bytes()?)?).ok()?) } else { None };
            (Some(marker), source)
        }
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
    Some(Btb { module: Module { exports: Vec::new(), floats: Vec::new(), funcs, imports, data, bss, main, guard, ..Module::default() }, source, marker })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_prerelease_keeps_its_patch_number() {
        assert_eq!(super::numbers("2.0.3-beta.1"), [2, 0, 3]);
        assert_eq!(super::numbers("2.1.0-nightly.20261217.5"), [2, 1, 0]);
    }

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
        let good = encode(&module, Some(source), 2, "t.bt");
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

    #[test]
    fn any_changed_byte_is_noticed_and_files_without_a_checksum_still_load() {
        let module = crate::compile::compile("print! \"hi\"", std::path::Path::new("t.bt"), crate::compile::Target::Vm).unwrap();
        let good = encode(&module, None, 2, "t.bt");
        assert!(decode(&good).is_some());
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x01;
            assert!(decode(&bad).is_none(), "a change at byte {at} went unnoticed");
        }
        // Format 2 is what 2.0 wrote: the same file, without the checksum at the end.
        let mut before = good[..good.len() - 8].to_vec();
        before[MAGIC.len()] = 2;
        assert!(decode(&before).is_some());
    }

    #[test]
    fn marker_round_trips() {
        let m = Marker { mirrored: true, version: [1, 7, 0], level: 3, name: "hello.bt".into() };
        let bytes = m.to_bytes();
        assert_eq!(Marker::from_bytes(&bytes), Some((m, bytes.len())));
        assert_eq!(Marker::from_bytes(&[2, 1, 7, 0, 3, 0, 0]), None);
        assert_eq!(Marker::from_bytes(&[1, 1, 7, 0, 4, 0, 0]), None);
        assert_eq!(Marker::from_bytes(&[1, 1, 7, 0, 3, 5, 0, b'a']), None);
    }

    #[test]
    fn old_source_mark_still_decodes() {
        let packed = compress(b"print! \"old\"");
        let mut file = b"junk".to_vec();
        file.extend_from_slice(SOURCE_MARK);
        file.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        file.extend_from_slice(&packed);
        assert_eq!(embedded_source(&file).as_deref(), Some("print! \"old\""));
        assert_eq!(marker(&file), None);
    }

    #[test]
    fn stripped_embed_has_marker_and_no_source() {
        let file = [&b"code"[..], &embed(None, 1, "x.bt")].concat();
        let m = marker(&file).unwrap();
        assert!(!m.mirrored);
        assert_eq!(m.level, 1);
        assert_eq!(embedded_source(&file), None);
        let kept = [&b"code"[..], &embed(Some("x := 1"), 3, "y.bt")].concat();
        assert_eq!(marker(&kept).map(|m| (m.mirrored, m.level)), Some((true, 3)));
        assert_eq!(embedded_source(&kept).as_deref(), Some("x := 1"));
    }

    #[test]
    fn btb_with_and_without_source_keeps_marker() {
        let module = crate::compile::compile("print! \"hi\"", std::path::Path::new("t.bt"), crate::compile::Target::Vm).unwrap();
        let with = decode(&encode(&module, Some("print! \"hi\""), 2, "t.bt")).unwrap();
        assert_eq!(with.marker.map(|m| m.mirrored), Some(true));
        assert!(with.source.is_some());
        let without = decode(&encode(&module, None, 0, "t.bt")).unwrap();
        assert_eq!(without.marker.map(|m| (m.mirrored, m.level)), Some((false, 0)));
        assert!(without.source.is_none());
        assert_eq!(marker(&encode(&module, None, 1, "t.bt")).map(|m| m.level), Some(1));
    }

    #[test]
    fn old_btb_formats_zero_and_one_still_decode() {
        let module = crate::compile::compile("print! \"hi\"", std::path::Path::new("t.bt"), crate::compile::Target::Vm).unwrap();
        // Files of the old formats have no checksum at the end.
        let new = encode(&module, None, 2, "");
        let new = &new[..new.len() - CHECK];
        // Rebuild the old layout: format byte 0, no marker.
        let mut old = MAGIC.to_vec();
        old.push(0);
        old.extend_from_slice(&new[MAGIC.len() + 1 + 7..]);
        let d = decode(&old).unwrap();
        assert!(d.marker.is_none() && d.source.is_none());
        let src = "print! \"hi\"";
        let mut old1 = MAGIC.to_vec();
        old1.push(1);
        let packed = compress(src.as_bytes());
        old1.push(packed.len() as u8);
        old1.extend_from_slice(&packed);
        old1.extend_from_slice(&new[MAGIC.len() + 1 + 7..]);
        let d = decode(&old1).unwrap();
        assert!(d.marker.is_none());
        assert_eq!(d.source.as_deref(), Some(src));
    }
}
