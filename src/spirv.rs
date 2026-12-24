//! A kernel (`kernel.rs`) as a SPIR-V compute shader, which is what Vulkan reads. One loop over the
//! kernel's operations keeps a stack of value ids and writes one instruction for each. The shader is for
//! Vulkan 1.1 (SPIR-V 1.3) and needs the `Int64` capability, because a BackTape `int` is 64 bits.
//!
//! The module comes as words to hand to Vulkan, and as a text listing (`%5 = OpIAdd %3 %4`, one
//! instruction per line) for `bt shader --spirv`. Both are made from the same list of instructions.
//!
//! Bindings, set 0: 0 the output (read and write), 1 the input, 2 the captured ints, each a runtime array of
//! `i64`. A thread whose index is past the end of the output does nothing. Without a list, item 0 of the
//! input is the start of the range and the item is that plus the thread's index.

use crate::kernel::{Bin, Kernel, Op};
use std::collections::HashMap;

#[derive(Clone)]
enum Arg {
    Id(u32),
    Word(u32),
    /// A word that the listing writes as its name, such as `StorageBuffer`.
    Name(u32, &'static str),
    /// A 64-bit number: two words in the module, one signed number in the listing.
    Wide(u64),
    Text(String),
}

struct Inst {
    name: &'static str,
    code: u16,
    /// Result type, when the instruction has one.
    ty: Option<u32>,
    res: Option<u32>,
    args: Vec<Arg>,
}

impl Inst {
    fn words(&self) -> Vec<u32> {
        let mut w = Vec::new();
        w.extend(self.ty);
        w.extend(self.res);
        for a in &self.args {
            match a {
                Arg::Id(v) | Arg::Word(v) | Arg::Name(v, _) => w.push(*v),
                Arg::Wide(v) => w.extend([*v as u32, (*v >> 32) as u32]),
                Arg::Text(s) => {
                    let mut bytes = s.as_bytes().to_vec();
                    bytes.push(0);
                    while bytes.len() % 4 != 0 {
                        bytes.push(0);
                    }
                    w.extend(bytes.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])));
                }
            }
        }
        let mut out = vec![((w.len() as u32 + 1) << 16) | self.code as u32];
        out.extend(w);
        out
    }

    fn text(&self) -> String {
        let mut s = String::new();
        if let Some(r) = self.res {
            s.push_str(&format!("%{r} = "));
        }
        s.push_str(self.name);
        s.extend(self.ty.map(|t| format!(" %{t}")));
        for a in &self.args {
            match a {
                Arg::Id(v) => s.push_str(&format!(" %{v}")),
                Arg::Word(v) => s.push_str(&format!(" {v}")),
                Arg::Name(_, n) => s.push_str(&format!(" {n}")),
                Arg::Wide(v) => s.push_str(&format!(" {}", *v as i64)),
                Arg::Text(t) => s.push_str(&format!(" \"{t}\"")),
            }
        }
        s
    }
}

pub struct Shader {
    pub words: Vec<u32>,
    pub listing: String,
}

#[derive(Clone, Copy, PartialEq)]
enum V {
    Int,
    Bool,
}

struct Writer {
    next: u32,
    annotations: Vec<Inst>,
    globals: Vec<Inst>,
    body: Vec<Inst>,
    /// Constants made so far: type, value.
    consts: HashMap<(u32, u64), u32>,
}

impl Writer {
    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    fn global(&mut self, name: &'static str, code: u16, ty: Option<u32>, args: Vec<Arg>) -> u32 {
        let res = self.id();
        self.globals.push(Inst { name, code, ty, res: Some(res), args });
        res
    }

    fn decorate(&mut self, name: &'static str, code: u16, args: Vec<Arg>) {
        self.annotations.push(Inst { name, code, ty: None, res: None, args });
    }

    fn constant(&mut self, ty: u32, wide: bool, value: u64) -> u32 {
        if let Some(id) = self.consts.get(&(ty, value)) {
            return *id;
        }
        let args = vec![if wide { Arg::Wide(value) } else { Arg::Word(value as u32) }];
        let id = self.global("OpConstant", 43, Some(ty), args);
        self.consts.insert((ty, value), id);
        id
    }

    fn op(&mut self, name: &'static str, code: u16, ty: u32, args: Vec<u32>) -> u32 {
        let res = self.id();
        self.body.push(Inst { name, code, ty: Some(ty), res: Some(res), args: args.into_iter().map(Arg::Id).collect() });
        res
    }

    fn plain(&mut self, name: &'static str, code: u16, args: Vec<Arg>) {
        self.body.push(Inst { name, code, ty: None, res: None, args });
    }

    fn label(&mut self, id: u32) {
        self.body.push(Inst { name: "OpLabel", code: 248, ty: None, res: Some(id), args: vec![] });
    }
}

pub fn shader(kernel: &Kernel) -> Result<Shader, String> {
    let mut w = Writer { next: 0, annotations: vec![], globals: vec![], body: vec![], consts: HashMap::new() };
    let id = Arg::Id;
    let word = Arg::Word;
    let name = Arg::Name;
    const BUFFER: u32 = 12;

    // Types.
    let void = w.global("OpTypeVoid", 19, None, vec![]);
    let boolean = w.global("OpTypeBool", 20, None, vec![]);
    let i64t = w.global("OpTypeInt", 21, None, vec![word(64), word(1)]);
    let u32t = w.global("OpTypeInt", 21, None, vec![word(32), word(0)]);
    let u64t = w.global("OpTypeInt", 21, None, vec![word(64), word(0)]);
    let v3 = w.global("OpTypeVector", 23, None, vec![id(u32t), word(3)]);
    let func = w.global("OpTypeFunction", 33, None, vec![id(void)]);
    let array = w.global("OpTypeRuntimeArray", 29, None, vec![id(i64t)]);
    let rw = w.global("OpTypeStruct", 30, None, vec![id(array)]);
    let ro = w.global("OpTypeStruct", 30, None, vec![id(array)]);
    let ptr_rw = w.global("OpTypePointer", 32, None, vec![name(12, "StorageBuffer"), id(rw)]);
    let ptr_ro = w.global("OpTypePointer", 32, None, vec![name(12, "StorageBuffer"), id(ro)]);
    let ptr_elem = w.global("OpTypePointer", 32, None, vec![name(12, "StorageBuffer"), id(i64t)]);
    let ptr_in = w.global("OpTypePointer", 32, None, vec![name(1, "Input"), id(v3)]);
    let output = w.global("OpVariable", 59, Some(ptr_rw), vec![name(BUFFER, "StorageBuffer")]);
    let input = w.global("OpVariable", 59, Some(ptr_ro), vec![name(BUFFER, "StorageBuffer")]);
    let captured = w.global("OpVariable", 59, Some(ptr_ro), vec![name(BUFFER, "StorageBuffer")]);
    let thread = w.global("OpVariable", 59, Some(ptr_in), vec![name(1, "Input")]);
    let zero = w.constant(u32t, false, 0);

    // Annotations.
    w.decorate("OpDecorate", 71, vec![id(array), name(6, "ArrayStride"), word(8)]);
    for s in [rw, ro] {
        w.decorate("OpDecorate", 71, vec![id(s), name(2, "Block")]);
        w.decorate("OpMemberDecorate", 72, vec![id(s), word(0), name(35, "Offset"), word(0)]);
    }
    w.decorate("OpMemberDecorate", 72, vec![id(ro), word(0), name(24, "NonWritable")]);
    for (var, binding) in [(output, 0), (input, 1), (captured, 2)] {
        w.decorate("OpDecorate", 71, vec![id(var), name(34, "DescriptorSet"), word(0)]);
        w.decorate("OpDecorate", 71, vec![id(var), name(33, "Binding"), word(binding)]);
    }
    w.decorate("OpDecorate", 71, vec![id(thread), name(11, "BuiltIn"), name(28, "GlobalInvocationId")]);

    // The function: a thread past the end of the output does nothing.
    let main = w.id();
    let (entry, work, end) = (w.id(), w.id(), w.id());
    w.body.push(Inst { name: "OpFunction", code: 54, ty: Some(void), res: Some(main), args: vec![name(0, "None"), id(func)] });
    w.label(entry);
    let all = w.op("OpLoad", 61, v3, vec![thread]);
    let index = w.id();
    w.body.push(Inst { name: "OpCompositeExtract", code: 81, ty: Some(u32t), res: Some(index), args: vec![id(all), word(0)] });
    let len = w.id();
    w.body.push(Inst { name: "OpArrayLength", code: 68, ty: Some(u32t), res: Some(len), args: vec![id(output), word(0)] });
    let inside = w.op("OpULessThan", 176, boolean, vec![index, len]);
    w.plain("OpSelectionMerge", 247, vec![id(end), name(0, "None")]);
    w.plain("OpBranchConditional", 250, vec![id(inside), id(work), id(end)]);
    w.label(work);

    let item = if kernel.from_list {
        let at = w.op("OpAccessChain", 65, ptr_elem, vec![input, zero, index]);
        w.op("OpLoad", 61, i64t, vec![at])
    } else {
        let at = w.op("OpAccessChain", 65, ptr_elem, vec![input, zero, zero]);
        let start = w.op("OpLoad", 61, i64t, vec![at]);
        let wide = w.op("OpUConvert", 113, u64t, vec![index]);
        let signed = w.op("OpBitcast", 124, i64t, vec![wide]);
        w.op("OpIAdd", 128, i64t, vec![start, signed])
    };

    let mut stack: Vec<(u32, V)> = Vec::new();
    let broken = || "the kernel does not balance".to_string();
    for op in &kernel.ops {
        match *op {
            Op::Item => stack.push((item, V::Int)),
            Op::Captured(i) => {
                if i >= kernel.captured {
                    return Err(format!("the kernel reads captured value {i} but has {}", kernel.captured));
                }
                let n = w.constant(u32t, false, i as u64);
                let at = w.op("OpAccessChain", 65, ptr_elem, vec![captured, zero, n]);
                let v = w.op("OpLoad", 61, i64t, vec![at]);
                stack.push((v, V::Int));
            }
            Op::Const(v) => {
                let c = w.constant(i64t, true, v as u64);
                stack.push((c, V::Int));
            }
            Op::Neg | Op::BitNot | Op::Abs => {
                let (x, t) = stack.pop().ok_or_else(broken)?;
                if t != V::Int {
                    return Err("a number is needed here, found a truth value".into());
                }
                let r = match op {
                    Op::Neg => w.op("OpSNegate", 126, i64t, vec![x]),
                    Op::BitNot => w.op("OpNot", 200, i64t, vec![x]),
                    _ => {
                        let zero64 = w.constant(i64t, true, 0);
                        let below = w.op("OpSLessThan", 177, boolean, vec![x, zero64]);
                        let minus = w.op("OpSNegate", 126, i64t, vec![x]);
                        w.op("OpSelect", 169, i64t, vec![below, minus, x])
                    }
                };
                stack.push((r, V::Int));
            }
            Op::Not => {
                let (x, t) = stack.pop().ok_or_else(broken)?;
                if t != V::Bool {
                    return Err("a truth value is needed here, found a number".into());
                }
                let r = w.op("OpLogicalNot", 168, boolean, vec![x]);
                stack.push((r, V::Bool));
            }
            Op::Select => {
                let ((no, t1), (yes, t2), (cond, t3)) = (stack.pop().ok_or_else(broken)?, stack.pop().ok_or_else(broken)?, stack.pop().ok_or_else(broken)?);
                if t1 != V::Int || t2 != V::Int || t3 != V::Bool {
                    return Err("an 'if' on the GPU needs a truth value and two numbers".into());
                }
                let r = w.op("OpSelect", 169, i64t, vec![cond, yes, no]);
                stack.push((r, V::Int));
            }
            Op::Min | Op::Max => {
                let ((b, t1), (a, t2)) = (stack.pop().ok_or_else(broken)?, stack.pop().ok_or_else(broken)?);
                if t1 != V::Int || t2 != V::Int {
                    return Err("'min' and 'max' on the GPU need numbers".into());
                }
                let (name, code) = if *op == Op::Min { ("OpSLessThan", 177) } else { ("OpSGreaterThan", 173) };
                let pick_a = w.op(name, code, boolean, vec![a, b]);
                let r = w.op("OpSelect", 169, i64t, vec![pick_a, a, b]);
                stack.push((r, V::Int));
            }
            Op::Bin(b) => {
                let ((y, ty), (x, tx)) = (stack.pop().ok_or_else(broken)?, stack.pop().ok_or_else(broken)?);
                if tx != ty {
                    return Err("both sides of an operator must be numbers, or both truth values".into());
                }
                let both = tx;
                // The name, the code, and what the result is.
                let (name, code, out): (&str, u16, V) = match (b, both) {
                    (Bin::Add, V::Int) => ("OpIAdd", 128, V::Int),
                    (Bin::Sub, V::Int) => ("OpISub", 130, V::Int),
                    (Bin::Mul, V::Int) => ("OpIMul", 132, V::Int),
                    (Bin::Div, V::Int) => ("OpSDiv", 135, V::Int),
                    (Bin::Rem, V::Int) => ("OpSRem", 138, V::Int),
                    (Bin::BitAnd, V::Int) => ("OpBitwiseAnd", 199, V::Int),
                    (Bin::BitOr, V::Int) => ("OpBitwiseOr", 197, V::Int),
                    (Bin::BitXor, V::Int) => ("OpBitwiseXor", 198, V::Int),
                    (Bin::Shl, V::Int) => ("OpShiftLeftLogical", 196, V::Int),
                    (Bin::Shr, V::Int) => ("OpShiftRightArithmetic", 195, V::Int),
                    (Bin::Eq, V::Int) => ("OpIEqual", 170, V::Bool),
                    (Bin::Ne, V::Int) => ("OpINotEqual", 171, V::Bool),
                    (Bin::Lt, V::Int) => ("OpSLessThan", 177, V::Bool),
                    (Bin::Le, V::Int) => ("OpSLessThanEqual", 179, V::Bool),
                    (Bin::Gt, V::Int) => ("OpSGreaterThan", 173, V::Bool),
                    (Bin::Ge, V::Int) => ("OpSGreaterThanEqual", 175, V::Bool),
                    (Bin::And | Bin::BitAnd, V::Bool) => ("OpLogicalAnd", 167, V::Bool),
                    (Bin::Or | Bin::BitOr, V::Bool) => ("OpLogicalOr", 166, V::Bool),
                    (Bin::BitXor | Bin::Ne, V::Bool) => ("OpLogicalNotEqual", 165, V::Bool),
                    (Bin::Eq, V::Bool) => ("OpLogicalEqual", 164, V::Bool),
                    _ => return Err("that operator does not work on these values on the GPU".into()),
                };
                let result_type = if out == V::Int { i64t } else { boolean };
                let r = w.op(name, code, result_type, vec![x, y]);
                stack.push((r, out));
            }
        }
    }
    let [(value, V::Int)] = stack[..] else { return Err("the kernel must leave one number".into()) };
    let at = w.op("OpAccessChain", 65, ptr_elem, vec![output, zero, index]);
    w.plain("OpStore", 62, vec![id(at), id(value)]);
    w.plain("OpBranch", 249, vec![id(end)]);
    w.label(end);
    w.plain("OpReturn", 253, vec![]);
    w.plain("OpFunctionEnd", 56, vec![]);

    // The sections, in the order the format needs.
    let head = [
        Inst { name: "OpCapability", code: 17, ty: None, res: None, args: vec![name(1, "Shader")] },
        Inst { name: "OpCapability", code: 17, ty: None, res: None, args: vec![name(11, "Int64")] },
        Inst { name: "OpMemoryModel", code: 14, ty: None, res: None, args: vec![name(0, "Logical"), name(1, "GLSL450")] },
        Inst { name: "OpEntryPoint", code: 15, ty: None, res: None, args: vec![name(5, "GLCompute"), id(main), Arg::Text("main".into()), id(thread)] },
        Inst { name: "OpExecutionMode", code: 16, ty: None, res: None, args: vec![id(main), name(17, "LocalSize"), word(64), word(1), word(1)] },
    ];
    let all: Vec<&Inst> = head.iter().chain(&w.annotations).chain(&w.globals).chain(&w.body).collect();
    let mut words = vec![0x0723_0203, 0x0001_0300, 0, w.next + 1, 0];
    words.extend(all.iter().flat_map(|i| i.words()));
    let listing = all.iter().map(|i| i.text()).collect::<Vec<_>>().join("\n") + "\n";
    Ok(Shader { words, listing })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernel_becomes_a_module_with_the_right_header() {
        let k = Kernel::from_text("item int:2 mul cap:0 add", 1, true).unwrap();
        let s = shader(&k).unwrap();
        assert_eq!(s.words[0], 0x0723_0203);
        assert!(s.listing.contains("OpIMul") && s.listing.contains("OpIAdd") && s.listing.contains("OpEntryPoint"));
        // The first instruction after the header is `OpCapability Shader`.
        assert_eq!(s.words[5], (2 << 16) | 17);
    }

    /// The packed words, not only the listing, pass the validator (skipped when it is not installed).
    #[test]
    fn the_packed_words_pass_the_validator() {
        let k = Kernel::from_text("item cap:0 mul int:3 gt item item select abs", 1, false).unwrap();
        let s = shader(&k).unwrap();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bt-spirv-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("k.spv");
        std::fs::write(&file, s.words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let out = std::process::Command::new("spirv-val").args(["--target-env", "vulkan1.1"]).arg(&file).output();
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(out) = out else { return };
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn a_kernel_that_does_not_balance_or_mixes_types_is_refused() {
        assert!(shader(&Kernel::from_text("add", 0, false).unwrap()).is_err());
        assert!(shader(&Kernel::from_text("item item", 0, false).unwrap()).is_err());
        assert!(shader(&Kernel::from_text("item not", 0, false).unwrap()).is_err());
        assert!(shader(&Kernel::from_text("cap:3", 1, false).unwrap()).is_err());
    }
}
