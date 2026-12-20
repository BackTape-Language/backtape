//! `bt same`: are two programs the same after both are put in one normal form? An exact answer for
//! `identical`; anything else is only "cannot tell", because behaving alike is not decidable here.

use crate::compile::{self, Target};
use crate::ir::*;
use crate::{btb, decompile, inspect, opt};
use std::collections::HashMap;
use std::path::Path;

pub enum Outcome {
    Identical,
    CannotTell(String),
}

/// One thing to compare: source text (imports already bundled), or the bytes of a built file.
pub enum Input {
    Source(String),
    File(Vec<u8>, String),
}

/// The name a source is compiled under when no built file says what its source was called. The name
/// is part of a program's stop messages, so both sides must use the same one.
const NAME: &str = "same.bt";

fn name_of(input: &Input) -> Option<String> {
    match input {
        Input::File(bytes, _) => {
            if btb::is_btb(bytes) { btb::decode(bytes).and_then(|b| b.marker) } else { btb::marker(bytes) }.map(|m| m.name)
        }
        Input::Source(_) => None,
    }
}

fn target_of(input: &Input) -> Option<Target> {
    match input {
        Input::Source(_) => None,
        Input::File(bytes, _) => inspect::detect(bytes).map(|k| k.target).filter(|t| *t != Target::Vm),
    }
}

/// The program as IR for `target`, and whether it had to be translated back from machine code.
fn module_of(input: &Input, target: Target, file: &str) -> Result<(Module, bool), String> {
    let build = |source: &str| compile::compile(source, Path::new(file), target).map_err(|e| e.show(file, source));
    let Input::File(bytes, name) = input else {
        let Input::Source(source) = input else { unreachable!() };
        return Ok((build(source)?, false));
    };
    if btb::is_btb(bytes) {
        let file = btb::decode(bytes).ok_or("this .btb file is damaged")?;
        return match file.source {
            Some(source) => Ok((build(&source)?, false)),
            None if target == Target::Vm => Ok((file.module, true)),
            None => Err("a stripped .btb cannot be compared with a native program".into()),
        };
    }
    let kind = inspect::detect(bytes).ok_or("not a BackTape program, library or .btb file")?;
    let stem = name.split('.').next().unwrap_or(name);
    if let Some(source) = btb::embedded_source(bytes) {
        let path = Path::new(file);
        return Ok((
            match kind.kind {
                "library" => {
                    let name = stem.strip_prefix("lib").unwrap_or(stem);
                    compile::compile_clib(&source, path, target, name).map_err(|e| e.show(file, &source))?.0
                }
                "python module" => compile::compile_module(&source, path, target, stem).map_err(|e| e.show(file, &source))?,
                _ => build(&source)?,
            },
            false,
        ));
    }
    let translated = decompile::decompile(bytes, name)?;
    Ok((build(&translated)?, true))
}

/// The module with functions, blocks and registers numbered in the order they are reached, as bytes.
pub fn canonical(m: &Module) -> Vec<u8> {
    let mut out = m.clone();
    // Functions: from the entry points, in the order calls are met.
    let mut order: Vec<usize> = vec![out.main];
    order.extend(out.exports.iter().map(|e| e.1));
    let mut seen: HashMap<usize, usize> = HashMap::new();
    let mut at = 0;
    for &f in &order {
        seen.entry(f).or_insert_with(|| {
            at += 1;
            at - 1
        });
    }
    let mut next = 0;
    while next < seen.len() {
        let id = *seen.iter().find(|(_, n)| **n == next).map(|(f, _)| f).unwrap();
        next += 1;
        for b in &out.funcs[id].blocks {
            for i in &b.insts {
                if let Inst::Call(_, f, _) | Inst::FuncAddr(_, f) = i {
                    let n = seen.len();
                    seen.entry(*f).or_insert(n);
                }
            }
        }
    }
    let mut funcs: Vec<(usize, usize)> = seen.iter().map(|(f, n)| (*n, *f)).collect();
    funcs.sort();
    let renamed: Vec<Func> = funcs.iter().map(|(_, f)| renumber(&out.funcs[*f], &seen)).collect();
    out.main = seen[&out.main];
    for e in &mut out.exports {
        e.1 = seen[&e.1];
    }
    // The handler for a stack that ran out is the runtime's, and a .btb does not keep it.
    out.overflow = None;
    out.guard = vec![false; renamed.len()];
    out.funcs = renamed;
    let mut bytes = btb::encode(&out, None, 0, "");
    for (name, f) in &out.exports {
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&(*f as u64).to_le_bytes());
    }
    bytes
}

fn renumber(f: &Func, funcs: &HashMap<usize, usize>) -> Func {
    // Blocks in depth-first order from the entry.
    let mut order = vec![0usize];
    let mut index: HashMap<usize, usize> = HashMap::from([(0, 0)]);
    let mut i = 0;
    while i < order.len() {
        for t in f.blocks[order[i]].term.targets() {
            if let std::collections::hash_map::Entry::Vacant(slot) = index.entry(t) {
                slot.insert(order.len());
                order.push(t);
            }
        }
        i += 1;
    }
    let mut regs: HashMap<V, V> = (0..f.params).map(|p| (p, p)).collect();
    let reg = |v: V, regs: &mut HashMap<V, V>| {
        let n = regs.len() as V;
        *regs.entry(v).or_insert(n)
    };
    let mut blocks = Vec::new();
    for &b in &order {
        let mut block = f.blocks[b].clone();
        for inst in &mut block.insts {
            inst.each_use(&mut |op| {
                if let Op::V(v) = op {
                    *v = reg(*v, &mut regs);
                }
            });
            if let Some(d) = inst.def() {
                let d = reg(d, &mut regs);
                inst.set_def(d);
            }
            match inst {
                Inst::Call(_, g, _) | Inst::FuncAddr(_, g) => *g = funcs[g],
                _ => {}
            }
        }
        block.term.each_use(&mut |op| {
            if let Op::V(v) = op {
                *v = reg(*v, &mut regs);
            }
        });
        block.term.each_target(&mut |t| *t = index[t]);
        blocks.push(block);
    }
    Func { name: String::new(), params: f.params, nvregs: regs.len() as u32, blocks }
}

/// Optimises with every pass until nothing changes any more.
fn normalise(m: &mut Module) {
    let mut before = canonical(m);
    for _ in 0..8 {
        opt::optimize(m);
        let after = canonical(m);
        if after == before {
            break;
        }
        before = after;
    }
}

pub fn same(a: &Input, b: &Input) -> Result<Outcome, String> {
    use Outcome::*;
    let (ta, tb) = (target_of(a), target_of(b));
    let target = match (ta, tb) {
        (Some(x), Some(y)) if x != y => return Ok(CannotTell(format!("built for {} and {}", x.name(), y.name()))),
        (Some(x), _) | (_, Some(x)) => x,
        _ => Target::Vm,
    };
    let saved = opt::level();
    opt::set_level(2);
    let result = (|| {
        let file = name_of(a).or_else(|| name_of(b)).unwrap_or_else(|| NAME.into());
        let ((mut x, lifted_a), (mut y, lifted_b)) = (module_of(a, target, &file)?, module_of(b, target, &file)?);
        normalise(&mut x);
        normalise(&mut y);
        if canonical(&x) == canonical(&y) {
            return Ok(Identical);
        }
        let from = match (lifted_a, lifted_b) {
            (true, true) => " (both were translated back from machine code)",
            (true, false) | (false, true) => " (one was translated back from machine code)",
            _ => "",
        };
        Ok(CannotTell(format!("the normalised code is not the same, which does not say whether the programs behave the same{from}")))
    })();
    opt::set_level(saved);
    result
}
