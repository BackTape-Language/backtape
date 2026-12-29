//! Hyper-O, part 5: a program that asks for nothing from outside is run while it is built.
//!
//! The interpreter runs it. If it ends without asking for input, arguments, files, the clock or anything
//! else that is only known later, the program that is built just writes the same bytes and stops with the
//! same code. The limits count steps and bytes, not time, so every computer builds the same file.

use crate::ast::{Expr, ExprKind, Stmt};
use crate::compile::{self, Target};
use crate::ir::*;
use crate::lower::Lowerer;
use crate::opt;
use crate::vm::{Ahead, Stop, Vm};
use std::path::Path;
use std::sync::Mutex;

/// What a finished program wrote, in order, and its exit code.
#[derive(Clone)]
struct Done {
    said: Vec<(i64, Vec<u8>)>,
    code: i32,
}

struct Last {
    source: String,
    path: std::path::PathBuf,
    done: Option<Done>,
    limit: Option<&'static str>,
}

/// One build can make programs for several targets; the source runs once.
static LAST: Mutex<Option<Last>> = Mutex::new(None);

/// The program that says what `source` would say, or None if that is not known yet.
pub fn run(source: &str, path: &Path, target: Target, normal: &Module) -> Option<Module> {
    // A graphics card may round in another way than the interpreter.
    if normal.funcs.iter().any(|f| f.name == "__gpu_each") {
        return None;
    }
    let mut last = LAST.lock().unwrap();
    if last.as_ref().is_none_or(|l| l.source != source || l.path != path) {
        let (done, limit) = work_out(source, path);
        *last = Some(Last { source: source.into(), path: path.into(), done, limit });
    }
    replay(last.as_ref()?.done.as_ref()?, target)
}

/// Which limit the last program reached.
pub fn limit() -> Option<&'static str> {
    LAST.lock().unwrap().as_ref()?.limit
}

fn work_out(source: &str, path: &Path) -> (Option<Done>, Option<&'static str>) {
    let Ok(module) = compile::compile(source, path, Target::Vm) else { return (None, None) };
    let mut vm = Vm::new(&module, &[]);
    vm.ahead = Some(Ahead::default());
    let stop = vm.run();
    let ahead = vm.ahead.take().unwrap();
    match stop {
        Err(Stop::Exit(code)) => (Some(Done { said: ahead.said, code }), None),
        _ => (None, ahead.limit),
    }
}

fn replay(done: &Done, target: Target) -> Option<Module> {
    let mut said = Vec::new();
    for (to, bytes) in &done.said {
        said.extend(to.to_le_bytes());
        said.extend((bytes.len() as i64).to_le_bytes());
        said.extend(bytes);
        said.resize(said.len().next_multiple_of(8), 0);
    }
    let (prog, checked) = compile::front("", target).ok()?;
    let number = |n: i64| Expr::new(ExprKind::Int(n), 1, 1);
    let args = vec![number(0), number(said.len() as i64), number(done.code as i64)];
    let main = [Stmt::Expr(Expr::new(ExprKind::Call("__replay".into(), args), 1, 1))];
    let mut m = Lowerer::run(&prog, &checked, &main, "", false).ok()?;
    m.data.extend(crate::hypo::AHEAD);
    m.data.resize(m.data.len().next_multiple_of(8), 0);
    let at = m.data.len() as u32;
    m.data.extend(said);
    // The place of the bytes is only known now.
    let id = m.funcs.iter().position(|f| f.name == "__replay")?;
    let main = &mut m.funcs[m.main];
    let place = main.nvregs;
    main.nvregs += 1;
    let (block, i) = main.blocks.iter().enumerate().find_map(|(b, block)| {
        block.insts.iter().position(|i| matches!(i, Inst::Call(_, f, _) if *f == id)).map(|i| (b, i))
    })?;
    let insts = &mut main.blocks[block].insts;
    if let Inst::Call(_, _, args) = &mut insts[i] {
        args[0] = Op::V(place);
    }
    insts.insert(i, Inst::Data(place, at));
    opt::optimize(&mut m);
    Some(m)
}
