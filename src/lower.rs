//! Checked syntax tree to IR. Runtime behaviour that is not a handful of instructions is a call into
//! the prelude; per-type copy and print routines are generated here as BackTape source.

use crate::Error;
use crate::ast::*;
use crate::check::{Reader, Checked, expr_unshareable, walk_expr};
use crate::ir::{BinK, Block, Import, Inst, Module, Op, Term, UnK, V};
use crate::ir;
use crate::trips::{Trips, print_frees};
use std::collections::{HashMap, HashSet};

/// Bss slot 0 holds the current rewind depth.
const DEPTH_SLOT: u32 = 0;
/// Size of the zeroed memory the runtime lays out for itself (see prelude.bt).
pub const BSS_SIZE: u32 = 256 * 1024;
/// A parallel `each` over cheap work needs at least this many items to be worth threads.
const PARALLEL_MIN: i64 = 20_000;

type R<T> = Result<T, Error>;

#[derive(Clone)]
struct Local {
    name: String,
    v: V,
    ty: Ty,
    /// Number of rewind blocks open where it was declared.
    level: u32,
}

struct Cx {
    blocks: Vec<Block>,
    cur: usize,
    nv: u32,
    scopes: Vec<Vec<Local>>,
    /// continue target, break target, rewind level
    loops: Vec<(usize, usize, u32)>,
    level: u32,
    /// Files opened by the `with` blocks being lowered, and how many loops were open then.
    withs: Vec<(V, usize)>,
    ret: Ty,
    /// Whole-number arithmetic wraps around instead of stopping the program: the runtime, and
    /// translations of machine code.
    wrap: bool,
    /// Lowering runtime code, which never means a function of the program's.
    runtime: bool,
    /// The program's function this is part of, empty for its top level. None for the runtime's, whose loops
    /// free nothing by themselves.
    owner: Option<String>,
}

impl Cx {
    fn new(params: u32) -> Cx {
        Cx {
            blocks: vec![Block { insts: Vec::new(), term: Term::Trap }],
            cur: 0,
            nv: params,
            scopes: vec![Vec::new()],
            loops: Vec::new(),
            level: 0,
            withs: Vec::new(),
            ret: Ty::Unit,
            wrap: false,
            runtime: false,
            owner: None,
        }
    }

    fn reg(&mut self) -> V {
        self.nv += 1;
        self.nv - 1
    }

    fn block(&mut self) -> usize {
        self.blocks.push(Block { insts: Vec::new(), term: Term::Trap });
        self.blocks.len() - 1
    }

    fn emit(&mut self, i: Inst) {
        self.blocks[self.cur].insts.push(i);
    }

    /// Ends the current block and continues in `next`.
    fn end(&mut self, term: Term, next: usize) {
        self.blocks[self.cur].term = term;
        self.cur = next;
    }

    /// Ends the current block; whatever follows is unreachable.
    fn leave_flow(&mut self, term: Term) {
        let dead = self.block();
        self.end(term, dead);
    }

    fn bin(&mut self, k: BinK, a: Op, b: Op) -> Op {
        let d = self.reg();
        self.emit(Inst::Bin(k, d, a, b));
        Op::V(d)
    }

    fn un(&mut self, k: UnK, a: Op) -> Op {
        let d = self.reg();
        self.emit(Inst::Un(k, d, a));
        Op::V(d)
    }

    fn load(&mut self, addr: Op, off: i64, size: u8) -> Op {
        let d = self.reg();
        self.emit(Inst::Load(d, addr, off, size));
        Op::V(d)
    }

    fn copy(&mut self, a: Op) -> V {
        let d = self.reg();
        self.emit(Inst::Mov(d, a));
        d
    }

    fn find(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.iter().rev().find(|l| l.name == name))
    }

    fn declare(&mut self, name: &str, v: V, ty: Ty) {
        let level = self.level;
        self.scopes.last_mut().unwrap().push(Local { name: name.into(), v, ty, level });
    }
}

#[derive(Clone, Copy)]
enum Helper {
    Promote,
    Show,
    Equal,
}

/// `for i in a..b { list.push(value) }`, where the value only computes with numbers and elements of lists.
#[cfg(feature = "hypo")]
struct Fill<'a> {
    list: &'a Expr,
    value: &'a Expr,
    /// The lists the value takes elements of.
    reads: Vec<&'a Expr>,
    /// The value is the same on every trip.
    steady: bool,
}

#[cfg(feature = "hypo")]
impl<'a> Fill<'a> {
    fn of(var: &str, body: &'a [Stmt]) -> Option<Fill<'a>> {
        if crate::opt::hypo().0 & crate::hypo::Parts::DEEP == 0 {
            return None;
        }
        let [Stmt::Expr(Expr { kind: ExprKind::Call(name, args), .. })] = body else { return None };
        let [list, value] = args.as_slice() else { return None };
        if name.strip_prefix(BUILT_IN).unwrap_or(name) != "push" || !matches!(&list.kind, ExprKind::Var(l) if l != var) || !matches!(list.ty, Ty::List(_)) {
            return None;
        }
        let mut fill = Fill { list, value, reads: Vec::new(), steady: true };
        fill.plain(value, var).then_some(fill)
    }

    /// Whether `e` can be computed without changing anything or asking for memory.
    fn plain(&mut self, e: &'a Expr, var: &str) -> bool {
        if !matches!(e.ty, Ty::Int | Ty::Float | Ty::Bool) {
            return false;
        }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => true,
            ExprKind::Var(name) => {
                self.steady &= name != var;
                true
            }
            ExprKind::Unary(_, a) => self.plain(a, var),
            ExprKind::Binary(_, a, b) => self.plain(a, var) && self.plain(b, var),
            ExprKind::Index(list, i) if matches!(list.kind, ExprKind::Var(_)) && matches!(list.ty, Ty::List(_)) => {
                self.reads.push(list);
                self.plain(i, var)
            }
            _ => false,
        }
    }
}

pub struct Lowerer<'a> {
    prog: &'a Program,
    checked: &'a Checked,
    module: Module,
    ids: HashMap<String, usize>,
    sources: HashMap<String, &'a Func>,
    /// Functions referenced but not lowered yet.
    queue: Vec<usize>,
    generated: HashMap<String, Func>,
    strings: HashMap<Vec<u8>, u32>,
    users: HashSet<String>,
    file: String,
    /// In a Python module: functions that can reach recursion. An `each` whose body calls one runs
    /// on the calling thread, where the module's stack guard watches it.
    serial: HashSet<String>,
    trips: Trips,
    clib: bool,
    library: bool,
}

fn mangle(t: &Ty) -> String {
    match t {
        Ty::Int => "i".into(),
        Ty::Float => "f".into(),
        Ty::Bool => "b".into(),
        Ty::Str => "s".into(),
        Ty::List(t) => format!("L{}", mangle(t)),
        Ty::Rec(i) => format!("R{i}_"),
        Ty::Map(k, v) => format!("M{}{}", mangle(k), mangle(v)),
        Ty::Fn(params, ret) => format!("F{}_{}_", params.iter().map(mangle).collect::<String>(), mangle(ret)),
        _ => "x".into(),
    }
}

fn internal<T>(line: u32, msg: String) -> R<T> {
    Err(Error::new(line, 1, msg))
}

impl<'a> Lowerer<'a> {
    /// Lowers `main` and everything reachable from it.
    pub fn run(prog: &'a Program, checked: &'a Checked, main: &[Stmt], file: &str, comptime: bool) -> R<Module> {
        Self::build(prog, checked, main, file, comptime, None)
    }

    /// A shared library: no entry point. `exports` are the names offered to the loader and the
    /// functions behind them. The program's own top-level code is reached with `__top_level()`.
    pub fn library(prog: &'a Program, checked: &'a Checked, main: &[Stmt], file: &str, exports: &[(String, String)]) -> R<Module> {
        Self::build(prog, checked, main, file, false, Some(exports))
    }

    fn build(
        prog: &'a Program,
        checked: &'a Checked,
        main: &[Stmt],
        file: &str,
        comptime: bool,
        library: Option<&[(String, String)]>,
    ) -> R<Module> {
        let mut lw = Lowerer {
            prog,
            checked,
            // Each `$` constant has a word after the runtime's own memory.
            module: Module { bss: BSS_SIZE + 8 * checked.consts.len() as u32, ..Module::default() },
            ids: HashMap::new(),
            sources: prog.funcs.iter().map(|f| (f.name.clone(), f)).collect(),
            queue: Vec::new(),
            generated: HashMap::new(),
            strings: HashMap::new(),
            users: prog.funcs.iter().map(|f| f.name.clone()).collect(),
            file: file.to_string(),
            serial: if library.is_some() { recursive(prog) } else { HashSet::new() },
            trips: Trips::new(prog, checked),
            library: library.is_some(),
            clib: library.is_some_and(|x| !x[0].0.starts_with("PyInit_")),
        };
        lw.module.imports =
            prog
            .externs
            .iter()
            .map(|x| Import {
                lib: x.lib.clone(),
                symbol: x.symbol.clone(),
                float_params: x.float_params,
                float_ret: x.float_ret,
            })
            .collect();

        let main_id = lw.add_func("main");
        lw.module.main = main_id;
        let mut cx = Cx::new(0);
        cx.owner = Some(String::new());
        cx.wrap = prog.wrapping;
        if !comptime && library.is_none() {
            lw.call(&mut cx, "__rt_init", vec![], false)?;
        }
        // Constants first, so that code that runs before their line can already call readers.
        let is_const = |s: &&Stmt| matches!(s, Stmt::Let { name, .. } if checked.consts.iter().any(|c| c.0 == *name));
        for s in main.iter().filter(is_const) {
            lw.stmt(&mut cx, s)?;
            let Stmt::Let { name, .. } = s else { continue };
            let value = Op::V(cx.find(name).expect("just declared").v);
            let at = lw.const_slot(&mut cx, name);
            cx.emit(Inst::Store(at, 0, value, 8));
        }
        for s in main.iter().filter(|s| !is_const(s)) {
            lw.stmt(&mut cx, s)?;
        }
        if let Some(exports) = library {
            cx.leave_flow(Term::Ret(Op::C(0)));
            for (symbol, func) in exports {
                let id = lw.func_id(func)?;
                lw.module.exports.push((symbol.clone(), id));
            }
            lw.module.overflow = Some(lw.func_id("__stack_overflow")?);
        } else if !comptime {
            lw.call(&mut cx, "__rt_exit", vec![Op::C(0)], false)?;
            lw.module.overflow = Some(lw.func_id("__stack_overflow")?);
            #[cfg(feature = "hypo")]
            if lw.sources.contains_key("__hypo_run") {
                lw.module.hypo_run = Some((lw.func_id("__hypo_run")?, lw.func_id("__hypo_go_on")?));
            }
        }
        lw.module.funcs[main_id] = ir::Func { name: "main".into(), params: 0, nvregs: cx.nv, blocks: cx.blocks };
        lw.module.main = main_id;

        let mut reader = None;
        while let Some(id) = lw.queue.pop() {
            let name = lw.module.funcs[id].name.clone();
            if let Some(f) = lw.generated.get(&name).cloned() {
                lw.func(id, &f)?;
            } else {
                let f = lw.sources[&name];
                match f.unread {
                    Some(source) => {
                        let f = reader.get_or_insert_with(|| Reader::new(&prog.externs, checked)).read(f, source)?;
                        lw.func(id, &f)?;
                    }
                    None => lw.func(id, f)?,
                }
            }
        }
        Ok(lw.module)
    }

    fn add_func(&mut self, name: &str) -> usize {
        let id = self.module.funcs.len();
        self.module.funcs.push(ir::Func { name: name.into(), params: 0, nvregs: 0, blocks: Vec::new() });
        self.ids.insert(name.into(), id);
        id
    }

    fn func_id(&mut self, name: &str) -> R<usize> {
        if let Some(id) = self.ids.get(name) {
            return Ok(*id);
        }
        if !self.sources.contains_key(name) && !self.generated.contains_key(name) {
            return internal(1, format!("internal: missing function '{name}'"));
        }
        let id = self.add_func(name);
        self.queue.push(id);
        Ok(id)
    }

    fn call(&mut self, cx: &mut Cx, name: &str, args: Vec<Op>, value: bool) -> R<Op> {
        let f = self.func_id(name)?;
        let d = value.then(|| cx.reg());
        cx.emit(Inst::Call(d, f, args));
        Ok(d.map_or(Op::C(0), Op::V))
    }

    fn func(&mut self, id: usize, f: &Func) -> R<()> {
        let params = f.params.len() as u32;
        let mut cx = Cx::new(params);
        cx.wrap = f.prelude || self.prog.wrapping;
        cx.runtime = f.runtime();
        cx.owner = (!f.prelude).then(|| f.name.clone());
        let sig = self.checked.sigs.get(&f.name);
        for (i, (name, _)) in f.params.iter().enumerate() {
            let ty = sig.map_or(Ty::Int, |s| s.params[i].clone());
            cx.declare(name, i as V, ty);
        }
        cx.ret = sig.map_or(Ty::Int, |s| s.ret.clone());
        // Generated helpers have no signature; their last expression is their value.
        let returns = sig.is_none_or(|s| s.ret != Ty::Unit);

        // `$` constants are visible in every function: it reads the one `main` built.
        if !f.prelude {
            let used = used_names(&f.body);
            let consts = &self.checked.consts;
            for (name, ty) in consts.iter().filter(|c| used.contains(&c.0)) {
                if cx.find(name).is_none() {
                    let at = self.const_slot(&mut cx, name);
                    let v = cx.load(at, 0, 8);
                    let v = cx.copy(v);
                    cx.declare(name, v, ty.clone());
                }
            }
        }

        let value = self.body_value(&mut cx, &f.body)?;
        let value = if returns { value.unwrap_or(Op::C(0)) } else { Op::C(0) };
        cx.leave_flow(Term::Ret(value));
        self.module.funcs[id] = ir::Func { name: f.name.clone(), params, nvregs: cx.nv, blocks: cx.blocks };
        Ok(())
    }

    fn const_slot(&mut self, cx: &mut Cx, name: &str) -> Op {
        let i = self.checked.consts.iter().position(|c| c.0 == name).expect("a constant");
        let d = cx.reg();
        cx.emit(Inst::Bss(d, BSS_SIZE + 8 * i as u32));
        Op::V(d)
    }

    /// Runs a block in its own scope and returns the value of its last expression.
    fn body_value(&mut self, cx: &mut Cx, body: &[Stmt]) -> R<Option<Op>> {
        cx.scopes.push(Vec::new());
        let mut value = None;
        for (i, s) in body.iter().enumerate() {
            if i + 1 == body.len()
                && let Stmt::Expr(e) = s
            {
                value = Some(self.expr(cx, e)?);
            } else {
                self.stmt(cx, s)?;
            }
        }
        cx.scopes.pop();
        Ok(value)
    }

    /// The body of a loop, in a rewind block of its own where nobody can tell.
    fn trip(&mut self, cx: &mut Cx, body: &[Stmt]) -> R<()> {
        let free = cx.owner.as_ref().is_some_and(|owner| self.trips.free(owner, body, self.checked, |name| cx.find(name).is_some()));
        if free {
            self.rewind(cx, &Ty::Unit, |lw, cx| lw.body_value(cx, body))?;
        } else {
            self.body_value(cx, body)?;
        }
        Ok(())
    }

    fn depth(&mut self, cx: &mut Cx) -> Op {
        let a = cx.reg();
        cx.emit(Inst::Bss(a, DEPTH_SLOT));
        cx.load(Op::V(a), 0, 8)
    }

    /// Where item `i` of a list is, given its data: a bool takes one byte, anything else a word.
    fn element(&mut self, cx: &mut Cx, data: Op, i: Op, bytes: bool) -> Op {
        if bytes {
            return cx.bin(BinK::Add, data, i);
        }
        let off = cx.bin(BinK::Shl, i, Op::C(3));
        cx.bin(BinK::Add, data, off)
    }

    /// Hyper-O, part 1: a loop that only pushes. It asks once for each batch how many more fit, and grows
    /// the list when and as `push` would, so running out of memory looks the same.
    #[cfg(feature = "hypo")]
    fn fill(&mut self, cx: &mut Cx, var: &str, from: &Expr, to: &Expr, fill: Fill) -> R<()> {
        let bytes = fill.value.ty == Ty::Bool;
        let (size, shift) = if bytes { (1, 0) } else { (8, 3) };
        let from = self.expr(cx, from)?;
        let i = cx.copy(from);
        let to = self.expr(cx, to)?;
        let to = Op::V(cx.copy(to));
        let list = self.expr(cx, fill.list)?;
        let (head, batch, done) = (cx.block(), cx.block(), cx.block());
        // If the value reads the list that grows, under whatever name, each batch is one push.
        let mut own = Op::C(0);
        for other in &fill.reads {
            let other = self.expr(cx, other)?;
            let same = cx.bin(BinK::Eq, list, other);
            own = cx.bin(BinK::Or, own, same);
        }
        cx.end(Term::Jmp(head), head);
        let more = cx.bin(BinK::Lt, Op::V(i), to);
        cx.end(Term::Br(more, batch, done), batch);
        let room = self.call(cx, if bytes { "__list_broom" } else { "__list_room" }, vec![list], true)?;
        let count = cx.copy(room);
        // Unsigned: `to - i` may be more than the largest `int`.
        let left = cx.bin(BinK::Sub, to, Op::V(i));
        let (last, sized, single, ready) = (cx.block(), cx.block(), cx.block(), cx.block());
        let fewer = cx.bin(BinK::ULt, left, room);
        cx.end(Term::Br(fewer, last, sized), last);
        cx.emit(Inst::Mov(count, left));
        cx.end(Term::Jmp(sized), sized);
        cx.end(Term::Br(own, single, ready), single);
        cx.emit(Inst::Mov(count, Op::C(1)));
        cx.end(Term::Jmp(ready), ready);
        let length = cx.load(list, 8, 8);
        let data = cx.load(list, 24, 8);
        let start = cx.bin(BinK::Shl, length, Op::C(shift));
        let start = cx.bin(BinK::Add, data, start);
        cx.scopes.push(Vec::new());
        if fill.steady {
            let v = self.expr(cx, fill.value)?;
            self.call(cx, if bytes { "__fill1" } else { "__fill8" }, vec![start, v, Op::V(count)], false)?;
            cx.emit(Inst::Bin(BinK::Add, i, Op::V(i), Op::V(count)));
        } else {
            let x = cx.reg();
            cx.declare(var, x, Ty::Int);
            let at = cx.copy(start);
            let stop = cx.bin(BinK::Add, Op::V(i), Op::V(count));
            let (each, put, full) = (cx.block(), cx.block(), cx.block());
            cx.end(Term::Jmp(each), each);
            let more = cx.bin(BinK::Lt, Op::V(i), stop);
            cx.end(Term::Br(more, put, full), put);
            cx.emit(Inst::Mov(x, Op::V(i)));
            let v = self.expr(cx, fill.value)?;
            cx.emit(Inst::Store(Op::V(at), 0, v, size as u8));
            cx.emit(Inst::Bin(BinK::Add, at, Op::V(at), Op::C(size)));
            cx.emit(Inst::Bin(BinK::Add, i, Op::V(i), Op::C(1)));
            cx.end(Term::Jmp(each), full);
        }
        cx.scopes.pop();
        let length = cx.bin(BinK::Add, length, Op::V(count));
        cx.emit(Inst::Store(list, 8, length, 8));
        cx.end(Term::Jmp(head), done);
        Ok(())
    }

    /// Copies a heap value into the arena at `depth` if it lives in a deeper one.
    fn promote(&mut self, cx: &mut Cx, v: Op, ty: &Ty, depth: Op) -> R<Op> {
        if !ty.is_heap() {
            return Ok(v);
        }
        let name = self.helper(Helper::Promote, ty)?;
        self.call(cx, &name, vec![v, depth], true)
    }

    fn helper(&mut self, kind: Helper, ty: &Ty) -> R<String> {
        match (kind, ty) {
            (Helper::Promote, Ty::Str) => return Ok("__promote_str".into()),
            (Helper::Promote, Ty::Fn(..)) => return Ok("__promote_closure".into()),
            (Helper::Promote, Ty::List(t)) if **t == Ty::Bool => return Ok("__promote_bflat".into()),
            (Helper::Promote, Ty::List(t)) if !t.is_heap() => return Ok("__promote_flat".into()),
            _ => {}
        }
        let prefix = match kind {
            Helper::Promote => "__promote_",
            Helper::Show => "__show_",
            Helper::Equal => "__equal_",
        };
        let name = format!("{prefix}{}", mangle(ty));
        if self.generated.contains_key(&name) {
            return Ok(name);
        }
        // Reserve the name first: a record may contain a list of itself.
        self.generated.insert(name.clone(), Func { name: String::new(), params: Vec::new(), ret: None, body: Vec::new(), line: 1, prelude: true, exported: false, module: String::new(), generics: Vec::new(), unread: None });
        let src = match kind {
            Helper::Promote => self.promote_source(&name, ty)?,
            Helper::Show => self.show_source(&name, ty)?,
            Helper::Equal => self.equal_source(&name, ty)?,
        };
        let mut prog = Program::default();
        crate::parse::parse(&src, &mut prog, true, &[])?;
        let f = prog.funcs.pop().expect("generated helper");
        self.generated.insert(name.clone(), f);
        Ok(name)
    }

    fn promote_source(&mut self, name: &str, ty: &Ty) -> R<String> {
        let head = format!("fn {name}(v: int, d: int) -> int {{\n if peek64(v) <= d {{ return v }}\n");
        Ok(match ty {
            Ty::List(elem) => {
                let inner = self.helper(Helper::Promote, elem)?;
                format!(
                    "{head} n := peek64(v + 8)\n out := __list_new_at(n, d)\n src := peek64(v + 24)\n dst := peek64(out + 24)\n i := 0\n while i < n {{\n poke64(dst + i * 8, {inner}(peek64(src + i * 8), d))\n i += 1\n }}\n poke64(out + 8, n)\n out\n}}"
                )
            }
            Ty::Rec(r) if !self.checked.records[*r].variants.is_empty() => {
                let variants = self.checked.records[*r].variants.clone();
                let mut src = format!("{head} tag := peek64(v + 8)\n");
                for (tag, (_, holds)) in variants.iter().enumerate() {
                    src += &format!(
                        " if tag == {tag} {{\n out := __alloc_at(d, {})\n poke64(out, d)\n poke64(out + 8, tag)\n",
                        8 * (holds.len() + 2)
                    );
                    for (i, t) in holds.iter().enumerate() {
                        let off = 8 * (i + 2);
                        if t.is_heap() {
                            let inner = self.helper(Helper::Promote, t)?;
                            src += &format!(" poke64(out + {off}, {inner}(peek64(v + {off}), d))\n");
                        } else {
                            src += &format!(" poke64(out + {off}, peek64(v + {off}))\n");
                        }
                    }
                    src += " return out\n }\n";
                }
                src + " v\n}"
            }
            Ty::Rec(r) => {
                let fields = self.checked.records[*r].fields.clone();
                let mut src = format!("{head} out := __alloc_at(d, {})\n poke64(out, d)\n", 8 * (fields.len() + 1));
                for (i, (_, t)) in fields.iter().enumerate() {
                    let off = 8 * (i + 1);
                    if t.is_heap() {
                        let inner = self.helper(Helper::Promote, t)?;
                        src += &format!(" poke64(out + {off}, {inner}(peek64(v + {off}), d))\n");
                    } else {
                        src += &format!(" poke64(out + {off}, peek64(v + {off}))\n");
                    }
                }
                src + " out\n}"
            }
            Ty::Map(key, value) => {
                // The table of slots holds places, not pointers, so it is copied as it is.
                // What a map keeps inside is lists of words, even for bool.
                let inner = |lw: &mut Self, t: &Ty| -> R<String> {
                    if t.is_heap() { lw.helper(Helper::Promote, &Ty::List(Box::new(t.clone()))) } else { Ok("__promote_flat".into()) }
                };
                let keys = inner(self, key)?;
                let values = inner(self, value)?;
                format!(
                    "{head} out := __alloc_at(d, 40)\n poke64(out, d)\n poke64(out + 8, peek64(v + 8))\n poke64(out + 16, {keys}(peek64(v + 16), d))\n poke64(out + 24, {values}(peek64(v + 24), d))\n poke64(out + 32, __promote_flat(peek64(v + 32), d))\n out\n}}"
                )
            }
            _ => return internal(1, "internal: nothing to copy".into()),
        })
    }

    /// Source for an expression that turns the value in `v` into text, as it appears inside a list.
    fn show_expr(&mut self, ty: &Ty, v: &str) -> R<String> {
        Ok(match ty {
            Ty::Int => format!("__str_int({v})"),
            Ty::Float => format!("__str_float({v})"),
            Ty::Bool => format!("__str_bool({v})"),
            Ty::Str => format!("__str_quote({v})"),
            Ty::Fn(..) => "\"fn\"".to_string(),
            _ => {
                let f = self.helper(Helper::Show, ty)?;
                format!("{f}({v})")
            }
        })
    }

    fn show_source(&mut self, name: &str, ty: &Ty) -> R<String> {
        let head = format!("fn {name}(v: int) -> int {{\n");
        Ok(match ty {
            Ty::List(elem) => {
                let item = if **elem == Ty::Bool { self.show_expr(elem, "peek8(src + i)")? } else { self.show_expr(elem, "peek64(src + i * 8)")? };
                format!(
                    "{head} n := peek64(v + 8)\n src := peek64(v + 24)\n parts := __list_new(n)\n i := 0\n while i < n {{\n __list_push(parts, {item})\n i += 1\n }}\n __str_concat(__str_concat(\"[\", __join(parts, \", \")), \"]\")\n}}"
                )
            }
            Ty::Rec(r) if self.checked.records[*r].is_optional() => {
                let inner = self.checked.records[*r].variants[1].1[0].clone();
                let item = self.show_expr(&inner, "peek64(v + 16)")?;
                format!("{head} if peek64(v + 8) == 0 {{ return __str_concat(\"none\", \"\") }}\n {item}\n}}")
            }
            Ty::Rec(r) if !self.checked.records[*r].variants.is_empty() => {
                let variants = self.checked.records[*r].variants.clone();
                let mut src = format!("{head} tag := peek64(v + 8)\n");
                for (tag, (name, holds)) in variants.iter().enumerate() {
                    if holds.is_empty() {
                        src += &format!(" if tag == {tag} {{ return __str_concat(\"{name}\", \"\") }}\n");
                        continue;
                    }
                    src += &format!(" if tag == {tag} {{\n out := __str_concat(\"{name}(\", \"\")\n");
                    for (i, t) in holds.iter().enumerate() {
                        let item = self.show_expr(t, &format!("peek64(v + {})", 8 * (i + 2)))?;
                        let comma = if i == 0 { "" } else { ", " };
                        src += &format!(" out = __str_concat(__str_concat(out, \"{comma}\"), {item})\n");
                    }
                    src += " return __str_concat(out, \")\")\n }\n";
                }
                src + " __str_concat(\"?\", \"\")\n}"
            }
            Ty::Rec(r) if self.checked.records[*r].is_tuple() => {
                let fields = self.checked.records[*r].fields.clone();
                let mut src = format!("{head} out := __str_concat(\"(\", \"\")\n");
                for (i, (_, t)) in fields.iter().enumerate() {
                    let item = self.show_expr(t, &format!("peek64(v + {})", 8 * (i + 1)))?;
                    let comma = if i == 0 { "" } else { ", " };
                    src += &format!(" out = __str_concat(__str_concat(out, \"{comma}\"), {item})\n");
                }
                src + " __str_concat(out, \")\")\n}"
            }
            Ty::Rec(r) => {
                let rec = &self.checked.records[*r];
                // Printed without the module's name, as it is written inside the module.
                let base = rec.name.split('<').next().unwrap_or_default();
                let rname = base.rsplit('.').next().unwrap_or_default().to_string();
                let fields = rec.fields.clone();
                let mut src = format!("{head} out := \"{rname} \\{{ \"\n");
                for (i, (f, t)) in fields.iter().enumerate() {
                    let item = self.show_expr(t, &format!("peek64(v + {})", 8 * (i + 1)))?;
                    let comma = if i == 0 { "" } else { ", " };
                    src += &format!(" out = __str_concat(__str_concat(out, \"{comma}{f}: \"), {item})\n");
                }
                src + " __str_concat(out, \" \\}\")\n}"
            }
            Ty::Map(key, value) => {
                let k = self.show_expr(key, "peek64(keys + i * 8)")?;
                let x = self.show_expr(value, "peek64(values + i * 8)")?;
                format!(
                    "{head} n := peek64(v + 8)\n keys := peek64(peek64(v + 16) + 24)\n values := peek64(peek64(v + 24) + 24)\n parts := __list_new(n)\n i := 0\n while i < n {{\n __list_push(parts, __str_concat(__str_concat({k}, \": \"), {x}))\n i += 1\n }}\n __str_concat(__str_concat(\"\\{{\", __join(parts, \", \")), \"\\}}\")\n}}"
                )
            }
            _ => return internal(1, "internal: nothing to show".into()),
        })
    }

    /// Source for a condition that holds when the values in `a` and `b` are equal.
    fn equal_expr(&mut self, ty: &Ty, a: &str, b: &str) -> R<String> {
        Ok(match ty {
            Ty::Int | Ty::Bool => format!("{a} == {b}"),
            // Generated code is not type-checked, so `==` here would compare the bits.
            Ty::Float => format!("__float_eq({a}, {b}) != 0"),
            Ty::Str => format!("__str_eq({a}, {b}) != 0"),
            _ => {
                let f = self.helper(Helper::Equal, ty)?;
                format!("{f}({a}, {b}) != 0")
            }
        })
    }

    /// A function giving 1 when two values of `ty` hold the same things, else 0.
    fn equal_source(&mut self, name: &str, ty: &Ty) -> R<String> {
        let head = format!("fn {name}(a: int, b: int) -> int {{\n");
        let unless = |test: String| format!(" if not ({test}) {{ return 0 }}\n");
        Ok(match ty {
            Ty::List(elem) => {
                let item = if **elem == Ty::Bool {
                    self.equal_expr(elem, "peek8(x + i)", "peek8(y + i)")?
                } else {
                    self.equal_expr(elem, "peek64(x + i * 8)", "peek64(y + i * 8)")?
                };
                format!(
                    "{head} n := peek64(a + 8)\n if n != peek64(b + 8) {{ return 0 }}\n x := peek64(a + 24)\n y := peek64(b + 24)\n i := 0\n while i < n {{\n{} i += 1\n }}\n 1\n}}",
                    unless(item)
                )
            }
            Ty::Rec(r) if !self.checked.records[*r].variants.is_empty() => {
                let variants = self.checked.records[*r].variants.clone();
                let mut src = format!("{head} tag := peek64(a + 8)\n if tag != peek64(b + 8) {{ return 0 }}\n");
                for (tag, (_, holds)) in variants.iter().enumerate() {
                    if holds.is_empty() {
                        continue;
                    }
                    src += &format!(" if tag == {tag} {{\n");
                    for (i, t) in holds.iter().enumerate() {
                        let at = 8 * (i + 2);
                        src += &unless(self.equal_expr(t, &format!("peek64(a + {at})"), &format!("peek64(b + {at})"))?);
                    }
                    src += " }\n";
                }
                src + " 1\n}"
            }
            Ty::Rec(r) => {
                let fields = self.checked.records[*r].fields.clone();
                let mut src = head;
                for (i, (_, t)) in fields.iter().enumerate() {
                    let at = 8 * (i + 1);
                    src += &unless(self.equal_expr(t, &format!("peek64(a + {at})"), &format!("peek64(b + {at})"))?);
                }
                src + " 1\n}"
            }
            // The same keys with the same values, in whatever order they arrived.
            Ty::Map(key, value) => {
                let text = usize::from(**key == Ty::Str);
                let item = self.equal_expr(value, "peek64(x + i * 8)", "peek64(y + j * 8)")?;
                format!(
                    "{head} n := peek64(a + 8)\n if n != peek64(b + 8) {{ return 0 }}\n keys := peek64(peek64(a + 16) + 24)\n x := peek64(peek64(a + 24) + 24)\n y := peek64(peek64(b + 24) + 24)\n i := 0\n while i < n {{\n j := __map_find(b, peek64(keys + i * 8), {text})\n if j < 0 {{ return 0 }}\n{} i += 1\n }}\n 1\n}}",
                    unless(item)
                )
            }
            _ => return internal(1, "internal: nothing to compare".into()),
        })
    }

    fn to_str(&mut self, cx: &mut Cx, v: Op, ty: &Ty) -> R<Op> {
        let f = match ty {
            Ty::Str => return Ok(v),
            Ty::Fn(..) => return Ok(self.data(cx, b"fn")),
            Ty::Int | Ty::Unknown => "__str_int".to_string(),
            Ty::Float => "__str_float".to_string(),
            Ty::Bool => "__str_bool".to_string(),
            // Text that is there prints as itself, not in quotes.
            Ty::Rec(r) if self.checked.records[*r].is_optional() && self.checked.records[*r].variants[1].1[0] == Ty::Str => {
                "__opt_str".to_string()
            }
            _ => self.helper(Helper::Show, ty)?,
        };
        self.call(cx, &f, vec![v], true)
    }

    fn data(&mut self, cx: &mut Cx, s: &[u8]) -> Op {
        let off = match self.strings.get(s) {
            Some(off) => *off,
            None => {
                while !self.module.data.len().is_multiple_of(8) {
                    self.module.data.push(0);
                }
                let off = self.module.data.len() as u32;
                self.module.data.extend_from_slice(&0u64.to_le_bytes());
                self.module.data.extend_from_slice(&(s.len() as u64).to_le_bytes());
                self.module.data.extend_from_slice(s);
                self.module.data.push(0);
                self.strings.insert(s.to_vec(), off);
                off
            }
        };
        let d = cx.reg();
        cx.emit(Inst::Data(d, off));
        Op::V(d)
    }

    fn place(&mut self, cx: &mut Cx, line: u32) -> Op {
        let section = self.prog.sections.iter().rev().find(|s| s.0 <= line);
        let start = section.map_or(1, |s| s.0);
        let inlined = self.prog.inlined.iter().rev().find(|i| i.0 <= line && i.0 >= start);
        let here = inlined.map_or(line - start + 1, |i| i.1);
        let text = match section {
            Some((_, spec)) => format!("{spec}.bt:{here}: "),
            None => format!("{}:{here}: ", self.file),
        };
        self.data(cx, text.as_bytes())
    }

    /// Calls `__fail(place, message)` unless `ok`.
    fn require(&mut self, cx: &mut Cx, ok: Op, line: u32, message: &str) -> R<()> {
        let (bad, good) = (cx.block(), cx.block());
        cx.end(Term::Br(ok, good, bad), bad);
        let place = self.place(cx, line);
        let msg = self.data(cx, message.as_bytes());
        self.call(cx, "__fail", vec![place, msg], false)?;
        cx.end(Term::Trap, good);
        Ok(())
    }

    /// Stops with a readable message unless `0 <= index < len`.
    fn bounds(&mut self, cx: &mut Cx, index: Op, len: Op, line: u32) -> R<()> {
        let ok = cx.bin(BinK::ULt, index, len);
        let (bad, good) = (cx.block(), cx.block());
        cx.end(Term::Br(ok, good, bad), bad);
        let place = self.place(cx, line);
        self.call(cx, "__fail_index", vec![place, index, len], false)?;
        cx.end(Term::Trap, good);
        Ok(())
    }

    fn divide(&mut self, cx: &mut Cx, rem: bool, a: Op, b: Op, line: u32) -> R<Op> {
        let k = if rem { BinK::SRem } else { BinK::SDiv };
        if let Op::C(c) = b
            && c != 0
            && c != -1
        {
            return Ok(cx.bin(k, a, b));
        }
        let ok = cx.bin(BinK::Ne, b, Op::C(0));
        self.require(cx, ok, line, "division by zero")?;
        // The smallest int divided by -1 does not fit, and traps on x86: stop like `+` does, or wrap
        // where the code wraps on purpose. Never run the divide itself with -1.
        let d = cx.reg();
        let (minus, normal, done) = (cx.block(), cx.block(), cx.block());
        let is_minus = cx.bin(BinK::Eq, b, Op::C(-1));
        cx.end(Term::Br(is_minus, minus, normal), minus);
        if !rem && !cx.wrap {
            let fits = cx.bin(BinK::Ne, a, Op::C(i64::MIN));
            self.require(cx, fits, line, "integer overflow")?;
        }
        let neg = if rem { Op::C(0) } else { cx.un(UnK::Neg, a) };
        cx.emit(Inst::Mov(d, neg));
        cx.end(Term::Jmp(done), normal);
        let q = cx.bin(k, a, b);
        cx.emit(Inst::Mov(d, q));
        cx.end(Term::Jmp(done), done);
        Ok(Op::V(d))
    }

    /// `a + b`, `a - b` or `a * b` on whole numbers. Past the largest or smallest int the program
    /// stops, unless this is code that wraps on purpose. Only existing operations are used, so every
    /// back end checks the same way.
    fn arith(&mut self, cx: &mut Cx, k: BinK, a: Op, b: Op, line: u32) -> R<Op> {
        let r = cx.bin(k, a, b);
        if cx.wrap {
            return Ok(r);
        }
        let (a, b) = match (k, a, b) {
            (BinK::Add | BinK::Mul, Op::C(_), Op::V(_)) => (b, a),
            _ => (a, b),
        };
        let ok = match (k, b) {
            // Adding a number that is not negative can only make the result smaller by wrapping.
            (BinK::Add, Op::C(c)) if c >= 0 => cx.bin(BinK::Le, a, r),
            (BinK::Add, Op::C(_)) => cx.bin(BinK::Le, r, a),
            (BinK::Sub, Op::C(c)) if c >= 0 => cx.bin(BinK::Le, r, a),
            (BinK::Sub, Op::C(_)) => cx.bin(BinK::Le, a, r),
            // The sign of the result must be right: for a sum, a sign neither input has is wrong.
            (BinK::Add, _) => {
                let (x, y) = (cx.bin(BinK::Xor, a, r), cx.bin(BinK::Xor, b, r));
                let both = cx.bin(BinK::And, x, y);
                cx.bin(BinK::Le, Op::C(0), both)
            }
            (BinK::Sub, _) => {
                let (x, y) = (cx.bin(BinK::Xor, a, b), cx.bin(BinK::Xor, a, r));
                let both = cx.bin(BinK::And, x, y);
                cx.bin(BinK::Le, Op::C(0), both)
            }
            // The top half of the full product is just the sign of the low half, or it did not fit.
            _ => {
                let high = cx.bin(BinK::MulH, a, b);
                let sign = cx.bin(BinK::Sar, r, Op::C(63));
                cx.bin(BinK::Eq, high, sign)
            }
        };
        self.require(cx, ok, line, "integer overflow")?;
        Ok(r)
    }

    fn binary(&mut self, cx: &mut Cx, op: BinOp, ty: &Ty, a: Op, b: Op, line: u32) -> R<Op> {
        use BinOp::*;
        let float = *ty == Ty::Float;
        Ok(match (op, ty) {
            (Add, Ty::Str) => self.call(cx, "__str_concat", vec![a, b], true)?,
            (Add, Ty::List(t)) if **t == Ty::Bool => self.call(cx, "__list_bconcat", vec![a, b], true)?,
            (Add, Ty::List(_)) => self.call(cx, "__list_concat", vec![a, b], true)?,
            (Eq | Ne, Ty::Str) => {
                let eq = self.call(cx, "__str_eq", vec![a, b], true)?;
                if op == Eq { eq } else { cx.bin(BinK::Xor, eq, Op::C(1)) }
            }
            (Lt | Le | Gt | Ge, Ty::Str) => {
                let c = self.call(cx, "__str_cmp", vec![a, b], true)?;
                self.binary(cx, op, &Ty::Int, c, Op::C(0), line)?
            }
            (Div, _) if float => cx.bin(BinK::FDiv, a, b),
            (Div, _) => self.divide(cx, false, a, b, line)?,
            (Rem, _) => self.divide(cx, true, a, b, line)?,
            (Add, _) if float => cx.bin(BinK::FAdd, a, b),
            (Sub, _) if float => cx.bin(BinK::FSub, a, b),
            (Mul, _) if float => cx.bin(BinK::FMul, a, b),
            (Add, _) => self.arith(cx, BinK::Add, a, b, line)?,
            (Sub, _) => self.arith(cx, BinK::Sub, a, b, line)?,
            (Mul, _) => self.arith(cx, BinK::Mul, a, b, line)?,
            (BitAnd | And, _) => cx.bin(BinK::And, a, b),
            (BitOr | Or, _) => cx.bin(BinK::Or, a, b),
            (BitXor, _) => cx.bin(BinK::Xor, a, b),
            (Pow, _) if float => self.call(cx, "__pow", vec![a, b], true)?,
            (Pow, _) => {
                let place = self.place(cx, line);
                self.call(cx, "__pow_int", vec![a, b, place, Op::C(cx.wrap as i64)], true)?
            }
            (Shl, _) => cx.bin(BinK::Shl, a, b),
            (Shr, _) => cx.bin(BinK::Sar, a, b),
            (Eq, _) => cx.bin(if float { BinK::FEq } else { BinK::Eq }, a, b),
            (Ne, _) => cx.bin(if float { BinK::FNe } else { BinK::Ne }, a, b),
            (Lt, _) => cx.bin(if float { BinK::FLt } else { BinK::Lt }, a, b),
            (Le, _) => cx.bin(if float { BinK::FLe } else { BinK::Le }, a, b),
            (Gt, _) => cx.bin(if float { BinK::FLt } else { BinK::Lt }, b, a),
            (Ge, _) => cx.bin(if float { BinK::FLe } else { BinK::Le }, b, a),
        })
    }

    /// Whether the variants' numbers settle `a == b`: one side is a variant that holds nothing,
    /// or no variant of the enum holds anything.
    fn by_tag(&self, a: &Expr, b: &Expr) -> bool {
        let Ty::Rec(r) = a.ty else { return false };
        let variants = &self.checked.records[r].variants;
        !variants.is_empty() && (matches!(&b.kind, ExprKind::Variant(_, x) if x.is_empty()) || variants.iter().all(|v| v.1.is_empty()))
    }

    fn is_enum(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Rec(r) if !self.checked.records[*r].variants.is_empty())
    }

    /// `[depth, tag, values...]`. `none`, like any first variant holding nothing, is built in.
    fn variant(&mut self, cx: &mut Cx, tag: usize, values: Vec<Op>) -> R<Op> {
        if tag == 0 && values.is_empty() {
            return Ok(self.data(cx, b""));
        }
        let rec = self.call(cx, "__record", vec![Op::C(8 * (values.len() as i64 + 2))], true)?;
        cx.emit(Inst::Store(rec, 8, Op::C(tag as i64), 8));
        for (i, v) in values.into_iter().enumerate() {
            cx.emit(Inst::Store(rec, 16 + 8 * i as i64, v, 8));
        }
        Ok(rec)
    }

    /// Runs something that can fail: gives its value, or jumps to `fail`.
    fn attempt(&mut self, cx: &mut Cx, e: &Expr, fail: usize) -> R<Op> {
        let check = |cx: &mut Cx, ok: Op| {
            let good = cx.block();
            cx.end(Term::Br(ok, good, fail), good);
        };
        let kept = |lw: &mut Self, cx: &mut Cx, x: &Expr| -> R<Op> {
            let v = lw.expr(cx, x)?;
            Ok(Op::V(cx.copy(v)))
        };
        Ok(match &e.kind {
            ExprKind::Index(base, index) if matches!(base.ty, Ty::Map(..)) => {
                let m = kept(self, cx, base)?;
                let k = kept(self, cx, index)?;
                let text = Op::C((index.ty == Ty::Str) as i64);
                let ok = self.call(cx, "__map_has", vec![m, k, text], true)?;
                check(cx, ok);
                let place = self.place(cx, e.line);
                self.call(cx, "__map_get", vec![m, k, text, place], true)?
            }
            ExprKind::Index(base, index) => {
                let b = kept(self, cx, base)?;
                let i = kept(self, cx, index)?;
                let len = cx.load(b, 8, 8);
                let ok = cx.bin(BinK::ULt, i, len);
                check(cx, ok);
                if base.ty == Ty::Str {
                    let at = cx.bin(BinK::Add, b, i);
                    cx.load(at, 16, 1)
                } else {
                    let data = cx.load(b, 24, 8);
                    let bytes = e.ty == Ty::Bool;
                    let at = self.element(cx, data, i, bytes);
                    cx.load(at, 0, if bytes { 1 } else { 8 })
                }
            }
            ExprKind::Call(name, args) => {
                let first = kept(self, cx, &args[0])?;
                match name.as_str() {
                    "int" | "float" => {
                        let (ok, parse) = if name == "int" { ("__is_int", "__parse_int") } else { ("__is_float", "__parse_float") };
                        let ok = self.call(cx, ok, vec![first], true)?;
                        check(cx, ok);
                        let place = self.place(cx, e.line);
                        self.call(cx, parse, vec![first, place], true)?
                    }
                    "pop" => {
                        let ok = cx.load(first, 8, 8);
                        check(cx, ok);
                        let place = self.place(cx, e.line);
                        let f = if args[0].ty == Ty::List(Box::new(Ty::Bool)) { "__list_bpop" } else { "__list_pop" };
                        self.call(cx, f, vec![first, place], true)?
                    }
                    "read!" if args.len() == 1 => {
                        let text = self.call(cx, "__try_read", vec![first], true)?;
                        // 0: cannot open, 1: cannot read.
                        let ok = cx.bin(BinK::ULt, Op::C(1), text);
                        check(cx, ok);
                        text
                    }
                    "read!" => {
                        let limit = self.expr(cx, &args[1])?;
                        let list = self.call(cx, "__try_read_ints", vec![first, limit], true)?;
                        check(cx, list);
                        list
                    }
                    _ => return internal(e.line, format!("internal: '{name}' cannot fail")),
                }
            }
            _ => return internal(e.line, "internal: nothing to try".into()),
        })
    }

    fn stmt(&mut self, cx: &mut Cx, s: &Stmt) -> R<()> {
        match s {
            Stmt::Unpack { targets, declare, value, line } => {
                let tuple = self.expr(cx, value)?;
                let tuple = Op::V(cx.copy(tuple));
                let Ty::Rec(r) = value.ty else { return internal(*line, "internal: nothing to unpack".into()) };
                let parts = self.checked.records[r].fields.clone();
                for (i, (target, (_, ty))) in targets.iter().zip(parts).enumerate() {
                    let item = cx.load(tuple, 8 * (i as i64 + 1), 8);
                    let item = cx.copy(item);
                    match &target.kind {
                        ExprKind::Var(name) if *declare => cx.declare(name, item, ty),
                        _ => {
                            cx.declare("__part", item, ty.clone());
                            let mut part = Expr::new(ExprKind::Var("__part".into()), target.line, target.col);
                            part.ty = ty;
                            self.assign(cx, target, None, &part, *line)?;
                        }
                    }
                }
            }
            Stmt::Let { name, ann, value, .. } => {
                let v = self.expr(cx, value)?;
                let mut ty = value.ty.clone();
                if let (Some(ann), Ty::Never) = (ann, &ty) {
                    ty = if matches!(ann, TyExpr::List(_)) { Ty::List(Box::new(Ty::Int)) } else { Ty::Int };
                }
                let r = cx.copy(v);
                cx.declare(name, r, ty);
            }
            Stmt::Assign { target, op, value, line } => self.assign(cx, target, *op, value, *line)?,
            Stmt::Expr(e) => {
                self.expr(cx, e)?;
            }
            Stmt::While { cond, body } => {
                let (head, inner, done) = (cx.block(), cx.block(), cx.block());
                cx.end(Term::Jmp(head), head);
                let c = self.expr(cx, cond)?;
                cx.end(Term::Br(c, inner, done), inner);
                cx.loops.push((head, done, cx.level));
                self.trip(cx, body)?;
                cx.loops.pop();
                cx.end(Term::Jmp(head), done);
            }
            #[cfg(feature = "hypo")]
            Stmt::For { place: None, var, iter: Iter::Range(a, b), body } if let Some(fill) = Fill::of(var, body) => {
                self.fill(cx, var, a, b, fill)?;
            }
            Stmt::For { place, var, iter, body } => {
                let x = cx.reg();
                cx.scopes.push(Vec::new());
                let (head, inner, step, done) = (cx.block(), cx.block(), cx.block(), cx.block());
                // With two names over a map: its keys, walked beside its values.
                let mut keys = None;
                // With two names over text: where the next character starts.
                let mut next = None;
                let (i, end, list, ty) = match iter {
                    Iter::Range(a, b) => {
                        let a = self.expr(cx, a)?;
                        let i = cx.copy(a);
                        let b = self.expr(cx, b)?;
                        (i, Some(Op::V(cx.copy(b))), None, Ty::Int)
                    }
                    Iter::List(l) => {
                        let ty = match &l.ty {
                            Ty::List(t) => (**t).clone(),
                            _ => Ty::Int,
                        };
                        let (l, ty) = match (&l.kind, place) {
                            (ExprKind::Call(name, args), Some(_)) if name == "__keys" && matches!(args[0].ty, Ty::Map(..)) => {
                                let Ty::Map(_, value) = &args[0].ty else { unreachable!() };
                                let map = self.expr(cx, &args[0])?;
                                let map = Op::V(cx.copy(map));
                                let k = self.call(cx, "__map_keys", vec![map], true)?;
                                keys = Some(Op::V(cx.copy(k)));
                                let f = if **value == Ty::Bool { "__map_bvalues" } else { "__map_values" };
                                (self.call(cx, f, vec![map], true)?, (**value).clone())
                            }
                            (kind, _) => {
                                if place.is_some() && matches!(kind, ExprKind::Call(name, _) if name == "__chars") {
                                    next = Some(cx.copy(Op::C(0)));
                                }
                                (self.expr(cx, l)?, ty)
                            }
                        };
                        let l = Op::V(cx.copy(l));
                        (cx.copy(Op::C(0)), None, Some(l), ty)
                    }
                };
                let bytes = ty == Ty::Bool;
                let at = cx.reg();
                if let Some(place) = place {
                    let ty = match (&keys, iter) {
                        (Some(_), Iter::List(l)) => match &l.ty {
                            Ty::List(t) => (**t).clone(),
                            _ => Ty::Int,
                        },
                        _ => Ty::Int,
                    };
                    cx.declare(place, at, ty);
                }
                cx.declare(var, x, ty);
                cx.end(Term::Jmp(head), head);
                // A list may grow while we walk it, so its length is read every time.
                let limit = match (end, list) {
                    (Some(end), _) => end,
                    (None, Some(l)) => cx.load(l, 8, 8),
                    (None, None) => unreachable!(),
                };
                let more = cx.bin(BinK::Lt, Op::V(i), limit);
                cx.end(Term::Br(more, inner, done), inner);
                match list {
                    Some(l) => {
                        let data = cx.load(l, 24, 8);
                        let at = self.element(cx, data, Op::V(i), bytes);
                        cx.emit(Inst::Load(x, at, 0, if bytes { 1 } else { 8 }));
                    }
                    None => cx.emit(Inst::Mov(x, Op::V(i))),
                }
                match (keys, next) {
                    _ if place.is_none() => {}
                    (Some(keys), _) => {
                        let data = cx.load(keys, 24, 8);
                        let from = self.element(cx, data, Op::V(i), false);
                        cx.emit(Inst::Load(at, from, 0, 8));
                    }
                    (None, Some(next)) => {
                        cx.emit(Inst::Mov(at, Op::V(next)));
                        let len = cx.load(Op::V(x), 8, 8);
                        cx.emit(Inst::Bin(BinK::Add, next, Op::V(next), len));
                    }
                    (None, None) => cx.emit(Inst::Mov(at, Op::V(i))),
                }
                cx.loops.push((step, done, cx.level));
                self.trip(cx, body)?;
                cx.loops.pop();
                cx.end(Term::Jmp(step), step);
                cx.emit(Inst::Bin(BinK::Add, i, Op::V(i), Op::C(1)));
                cx.end(Term::Jmp(head), done);
                cx.scopes.pop();
            }
            Stmt::With { var, opener, fail, body, .. } => {
                let ExprKind::Call(name, args) = &opener.kind else { return internal(opener.line, "internal: with".into()) };
                let mode = match name.as_str() {
                    "create!" => 1,
                    "append!" => 2,
                    _ => 0,
                };
                let path = self.expr(cx, &args[0])?;
                let path = Op::V(cx.copy(path));
                let h = self.call(cx, "__f_open", vec![path, Op::C(mode)], true)?;
                let h = cx.copy(h);
                let (bad, good, done) = (cx.block(), cx.block(), cx.block());
                let failed = cx.bin(BinK::Lt, Op::V(h), Op::C(0));
                cx.end(Term::Br(failed, bad, good), bad);
                match fail {
                    Some(stmts) => {
                        self.body_value(cx, stmts)?;
                    }
                    None => {
                        let place = self.place(cx, opener.line);
                        self.call(cx, "__f_cannot_open", vec![path, place], false)?;
                    }
                }
                cx.end(Term::Jmp(done), good);
                cx.scopes.push(Vec::new());
                cx.declare(var, h, Ty::File);
                cx.withs.push((h, cx.loops.len()));
                self.body_value(cx, body)?;
                cx.withs.pop();
                cx.scopes.pop();
                self.call(cx, "__f_close", vec![Op::V(h)], false)?;
                cx.end(Term::Jmp(done), done);
            }
            Stmt::Break(_) | Stmt::Continue(_) => {
                let &(next, done, level) = cx.loops.last().expect("checked: inside a loop");
                // Files opened inside this loop are closed on the way out of it.
                let inside: Vec<V> = cx.withs.iter().rev().take_while(|w| w.1 >= cx.loops.len()).map(|w| w.0).collect();
                for h in inside {
                    self.call(cx, "__f_close", vec![Op::V(h)], false)?;
                }
                for _ in level..cx.level {
                    self.call(cx, "__leave", vec![], false)?;
                }
                cx.leave_flow(Term::Jmp(if matches!(s, Stmt::Break(_)) { done } else { next }));
            }
            Stmt::Return(value, _) => {
                let v = match value {
                    Some(e) => {
                        let v = self.expr(cx, e)?;
                        let v = Op::V(cx.copy(v));
                        if cx.level > 0 && e.ty.is_heap() {
                            let d = self.depth(cx);
                            let d = cx.bin(BinK::Sub, d, Op::C(cx.level as i64));
                            self.promote(cx, v, &e.ty, d)?
                        } else {
                            v
                        }
                    }
                    None => Op::C(0),
                };
                let open: Vec<V> = cx.withs.iter().rev().map(|w| w.0).collect();
                for h in open {
                    self.call(cx, "__f_close", vec![Op::V(h)], false)?;
                }
                for _ in 0..cx.level {
                    self.call(cx, "__leave", vec![], false)?;
                }
                cx.leave_flow(Term::Ret(v));
            }
        }
        Ok(())
    }

    fn assign(&mut self, cx: &mut Cx, target: &Expr, op: Option<BinOp>, value: &Expr, line: u32) -> R<()> {
        match &target.kind {
            ExprKind::Var(name) => {
                let local = cx.find(name).cloned().ok_or_else(|| Error::new(line, 1, format!("'{name}' does not exist")))?;
                let mut v = self.expr(cx, value)?;
                if let Some(op) = op {
                    v = self.binary(cx, op, &local.ty, Op::V(local.v), v, line)?;
                }
                if local.ty.is_heap() && local.level < cx.level {
                    let d = self.depth(cx);
                    let d = cx.bin(BinK::Sub, d, Op::C((cx.level - local.level) as i64));
                    v = self.promote(cx, v, &local.ty, d)?;
                }
                cx.emit(Inst::Mov(local.v, v));
            }
            ExprKind::Index(base, index) if matches!(base.ty, Ty::Map(..)) => {
                let Ty::Map(key, _) = &base.ty else { unreachable!() };
                let map = self.expr(cx, base)?;
                let map = Op::V(cx.copy(map));
                let k = self.expr(cx, index)?;
                let k = Op::V(cx.copy(k));
                let mut v = self.expr(cx, value)?;
                let text = Op::C((**key == Ty::Str) as i64);
                if let Some(op) = op {
                    let place = self.place(cx, line);
                    let old = self.call(cx, "__map_get", vec![map, k, text, place], true)?;
                    v = self.binary(cx, op, &target.ty, old, v, line)?;
                }
                // What the map keeps must live as long as the map does. `__map_set` sees to a new key itself.
                if target.ty.is_heap() {
                    let d = cx.load(map, 0, 8);
                    v = self.promote(cx, v, &target.ty, d)?;
                }
                self.call(cx, "__map_set", vec![map, k, v, text], false)?;
            }
            ExprKind::Index(base, index) => {
                let list = self.expr(cx, base)?;
                let list = Op::V(cx.copy(list));
                let i = self.expr(cx, index)?;
                let i = Op::V(cx.copy(i));
                let len = cx.load(list, 8, 8);
                self.bounds(cx, i, len, line)?;
                let mut v = self.expr(cx, value)?;
                // The value may have grown the list and moved its data: look it up afterwards.
                let data = cx.load(list, 24, 8);
                let bytes = target.ty == Ty::Bool;
                let size = if bytes { 1 } else { 8 };
                let at = self.element(cx, data, i, bytes);
                if let Some(op) = op {
                    let old = cx.load(at, 0, size);
                    v = self.binary(cx, op, &target.ty, old, v, line)?;
                }
                if target.ty.is_heap() {
                    let d = cx.load(list, 0, 8);
                    v = self.promote(cx, v, &target.ty, d)?;
                }
                cx.emit(Inst::Store(at, 0, v, size));
            }
            ExprKind::Field(base, field) => {
                let rec = self.expr(cx, base)?;
                let rec = Op::V(cx.copy(rec));
                let off = self.field_offset(&base.ty, field);
                let mut v = self.expr(cx, value)?;
                if let Some(op) = op {
                    let old = cx.load(rec, off, 8);
                    v = self.binary(cx, op, &target.ty, old, v, line)?;
                }
                if target.ty.is_heap() {
                    let d = cx.load(rec, 0, 8);
                    v = self.promote(cx, v, &target.ty, d)?;
                }
                cx.emit(Inst::Store(rec, off, v, 8));
            }
            _ => return internal(line, "internal: bad assignment".into()),
        }
        Ok(())
    }

    fn field_offset(&self, ty: &Ty, field: &str) -> i64 {
        let Ty::Rec(r) = ty else { return 8 };
        let i = self.checked.records[*r].fields.iter().position(|f| f.0 == field).unwrap_or(0);
        8 * (i as i64 + 1)
    }

    /// Opens an arena level, runs `f`, copies its value out and closes the level.
    fn rewind(&mut self, cx: &mut Cx, ty: &Ty, f: impl FnOnce(&mut Self, &mut Cx) -> R<Option<Op>>) -> R<Op> {
        self.call(cx, "__enter", vec![], false)?;
        cx.level += 1;
        let mut v = f(self, cx)?.unwrap_or(Op::C(0));
        if ty.is_heap() {
            let d = self.depth(cx);
            let d = cx.bin(BinK::Sub, d, Op::C(1));
            v = self.promote(cx, v, ty, d)?;
        }
        let v = cx.copy(v);
        cx.level -= 1;
        self.call(cx, "__leave", vec![], false)?;
        Ok(Op::V(v))
    }

    fn expr(&mut self, cx: &mut Cx, e: &Expr) -> R<Op> {
        Ok(match &e.kind {
            ExprKind::Int(v) => Op::C(*v),
            ExprKind::Float(v) => Op::C(v.to_bits() as i64),
            ExprKind::Bool(v) => Op::C(*v as i64),
            ExprKind::Str(parts) => {
                let mut out: Option<Op> = None;
                for p in parts {
                    let piece = match p {
                        StrPart::Lit(s) => self.data(cx, s.as_bytes()),
                        StrPart::Expr(x) => {
                            let v = self.expr(cx, x)?;
                            self.to_str(cx, v, &x.ty)?
                        }
                    };
                    out = Some(match out {
                        None => piece,
                        Some(prev) => self.call(cx, "__str_concat", vec![prev, piece], true)?,
                    });
                }
                match out {
                    Some(v) => v,
                    None => self.data(cx, b""),
                }
            }
            ExprKind::Var(name) => match cx.find(name) {
                // Copy: a later part of the same expression may reassign the variable.
                Some(l) => {
                    let v = l.v;
                    Op::V(cx.copy(Op::V(v)))
                }
                None if name == "stdin" => Op::C(0),
                None if name == "stdout" => Op::C(1),
                None if name == "stderr" => Op::C(2),
                None => return internal(e.line, format!("'{name}' does not exist")),
            },
            ExprKind::Unary(op, x) => {
                let v = self.expr(cx, x)?;
                match op {
                    UnOp::Not => cx.bin(BinK::Xor, v, Op::C(1)),
                    UnOp::BitNot => cx.un(UnK::Not, v),
                    UnOp::Neg if x.ty == Ty::Float => cx.un(UnK::FNeg, v),
                    UnOp::Neg => {
                        if !cx.wrap && !matches!(v, Op::C(_)) {
                            let ok = cx.bin(BinK::Ne, v, Op::C(i64::MIN));
                            self.require(cx, ok, e.line, "integer overflow")?;
                        }
                        cx.un(UnK::Neg, v)
                    }
                }
            }
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
                let a = self.expr(cx, a)?;
                let d = cx.copy(a);
                let (more, done) = (cx.block(), cx.block());
                let term = if *op == BinOp::And {
                    Term::Br(Op::V(d), more, done)
                } else {
                    Term::Br(Op::V(d), done, more)
                };
                cx.end(term, more);
                let b = self.expr(cx, b)?;
                cx.emit(Inst::Mov(d, b));
                cx.end(Term::Jmp(done), done);
                Op::V(d)
            }
            // Lists, records, maps and enums compare by what they hold.
            ExprKind::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b) if matches!(a.ty, Ty::List(_) | Ty::Map(..) | Ty::Rec(_)) && !self.by_tag(a, b) => {
                let ty = a.ty.clone();
                let x = self.expr(cx, a)?;
                let y = self.expr(cx, b)?;
                let f = self.helper(Helper::Equal, &ty)?;
                let same = self.call(cx, &f, vec![x, y], true)?;
                if *op == BinOp::Eq { same } else { cx.bin(BinK::Xor, same, Op::C(1)) }
            }
            // `x == none`, `color == Color.Red`: only the variants' numbers are compared.
            ExprKind::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b) if self.is_enum(&a.ty) => {
                let x = self.expr(cx, a)?;
                let x = cx.load(x, 8, 8);
                let x = Op::V(cx.copy(x));
                let y = match &b.kind {
                    ExprKind::Variant(tag, values) if values.is_empty() => Op::C(*tag as i64),
                    _ => {
                        let y = self.expr(cx, b)?;
                        cx.load(y, 8, 8)
                    }
                };
                cx.bin(if *op == BinOp::Eq { BinK::Eq } else { BinK::Ne }, x, y)
            }
            ExprKind::Binary(op, a, b) => {
                let ty = if a.ty == Ty::Never { b.ty.clone() } else { a.ty.clone() };
                let x = self.expr(cx, a)?;
                let y = self.expr(cx, b)?;
                self.binary(cx, *op, &ty, x, y, e.line)?
            }
            ExprKind::Index(base, index) if matches!(base.ty, Ty::Map(..)) => {
                let b = self.expr(cx, base)?;
                let k = self.expr(cx, index)?;
                let text = Op::C((index.ty == Ty::Str) as i64);
                let place = self.place(cx, e.line);
                self.call(cx, "__map_get", vec![b, k, text, place], true)?
            }
            ExprKind::Index(base, index) => {
                let b = self.expr(cx, base)?;
                let i = self.expr(cx, index)?;
                let len = cx.load(b, 8, 8);
                self.bounds(cx, i, len, e.line)?;
                if base.ty == Ty::Str {
                    let at = cx.bin(BinK::Add, b, i);
                    cx.load(at, 16, 1)
                } else {
                    let data = cx.load(b, 24, 8);
                    let bytes = e.ty == Ty::Bool;
                    let at = self.element(cx, data, i, bytes);
                    cx.load(at, 0, if bytes { 1 } else { 8 })
                }
            }
            ExprKind::Field(base, field) => {
                let off = self.field_offset(&base.ty, field);
                let b = self.expr(cx, base)?;
                cx.load(b, off, 8)
            }
            ExprKind::List(items) => {
                let bytes = e.ty == Ty::List(Box::new(Ty::Bool));
                let (new, push) = if bytes { ("__list_bnew", "__list_bpush") } else { ("__list_new", "__list_push") };
                let list = self.call(cx, new, vec![Op::C(items.len() as i64)], true)?;
                for item in items {
                    let v = self.expr(cx, item)?;
                    self.call(cx, push, vec![list, v], false)?;
                }
                list
            }
            ExprKind::Map(entries) => {
                let Ty::Map(key, _) = &e.ty else { return internal(e.line, "internal: map without type".into()) };
                let text = Op::C((**key == Ty::Str) as i64);
                let map = self.call(cx, "__map_new", vec![Op::C(entries.len() as i64)], true)?;
                for (k, v) in entries {
                    let k = self.expr(cx, k)?;
                    let v = self.expr(cx, v)?;
                    self.call(cx, "__map_set", vec![map, k, v, text], false)?;
                }
                map
            }
            ExprKind::Record(_, fields) => {
                let Ty::Rec(r) = e.ty else { return internal(e.line, "internal: record without type".into()) };
                let n = self.checked.records[r].fields.len();
                // Evaluate before allocating, in the order written.
                let mut values = Vec::new();
                for (name, x) in fields {
                    let v = self.expr(cx, x)?;
                    values.push((self.field_offset(&e.ty, name), v));
                }
                let rec = self.call(cx, "__record", vec![Op::C(8 * (n as i64 + 1))], true)?;
                for (off, v) in values {
                    cx.emit(Inst::Store(rec, off, v, 8));
                }
                rec
            }
            ExprKind::Tuple(items) => {
                let mut values = Vec::new();
                for x in items {
                    let v = self.expr(cx, x)?;
                    values.push(Op::V(cx.copy(v)));
                }
                let rec = self.call(cx, "__record", vec![Op::C(8 * (values.len() as i64 + 1))], true)?;
                for (i, v) in values.into_iter().enumerate() {
                    cx.emit(Inst::Store(rec, 8 * (i as i64 + 1), v, 8));
                }
                rec
            }
            ExprKind::Variant(tag, args) => {
                let mut values = Vec::new();
                for x in args {
                    let v = self.expr(cx, x)?;
                    values.push(Op::V(cx.copy(v)));
                }
                self.variant(cx, *tag, values)?
            }
            ExprKind::Try(inner) => {
                let d = cx.reg();
                let (fail, done) = (cx.block(), cx.block());
                let v = self.attempt(cx, inner, fail)?;
                // What may itself be missing is already wrapped.
                let v = if inner.ty == e.ty { v } else { self.variant(cx, 1, vec![v])? };
                cx.emit(Inst::Mov(d, v));
                cx.end(Term::Jmp(done), fail);
                let none = self.variant(cx, 0, Vec::new())?;
                cx.emit(Inst::Mov(d, none));
                cx.end(Term::Jmp(done), done);
                Op::V(d)
            }
            ExprKind::Else(a, b) => {
                let d = cx.reg();
                let (miss, done) = (cx.block(), cx.block());
                match &a.kind {
                    // Nothing has to be built just to be taken apart again.
                    ExprKind::Try(inner) if e.ty != a.ty && inner.ty != a.ty => {
                        let v = self.attempt(cx, inner, miss)?;
                        cx.emit(Inst::Mov(d, v));
                    }
                    _ => {
                        let o = self.expr(cx, a)?;
                        let o = Op::V(cx.copy(o));
                        let tag = cx.load(o, 8, 8);
                        let have = cx.block();
                        cx.end(Term::Br(tag, have, miss), have);
                        let v = if e.ty == a.ty { o } else { cx.load(o, 16, 8) };
                        cx.emit(Inst::Mov(d, v));
                    }
                }
                cx.end(Term::Jmp(done), miss);
                let v = self.expr(cx, b)?;
                cx.emit(Inst::Mov(d, v));
                cx.end(Term::Jmp(done), done);
                Op::V(d)
            }
            ExprKind::Cases(value, cases, other) => {
                let Ty::Rec(r) = value.ty else { return internal(e.line, "internal: match without type".into()) };
                let variants = self.checked.records[r].variants.clone();
                let v = self.expr(cx, value)?;
                let v = Op::V(cx.copy(v));
                let tag = cx.load(v, 8, 8);
                let tag = Op::V(cx.copy(tag));
                let d = cx.reg();
                cx.emit(Inst::Mov(d, Op::C(0)));
                let start = cx.cur;
                let done = cx.block();
                let mut arms = Vec::new();
                for case in cases {
                    let b = cx.block();
                    cx.cur = b;
                    arms.push((case.tag as i64, b));
                    cx.scopes.push(Vec::new());
                    for (i, (name, ty)) in case.binds.iter().zip(&variants[case.tag].1).enumerate() {
                        let item = cx.load(v, 16 + 8 * i as i64, 8);
                        let item = cx.copy(item);
                        cx.declare(name, item, ty.clone());
                    }
                    if let Some(x) = self.body_value(cx, &case.body)? {
                        cx.emit(Inst::Mov(d, x));
                    }
                    cx.scopes.pop();
                    cx.blocks[cx.cur].term = Term::Jmp(done);
                }
                let b = cx.block();
                cx.cur = b;
                match other {
                    Some(other) => {
                        if let Some(x) = self.body_value(cx, other)? {
                            cx.emit(Inst::Mov(d, x));
                        }
                        cx.blocks[cx.cur].term = Term::Jmp(done);
                    }
                    // Every variant has an arm.
                    None => cx.blocks[b].term = Term::Trap,
                }
                arms.sort_by_key(|a| a.0);
                cx.blocks[start].term = Term::Switch(tag, arms, b);
                cx.cur = done;
                Op::V(d)
            }
            ExprKind::Rewind(body) => {
                let ty = e.ty.clone();
                self.rewind(cx, &ty, |lw, cx| lw.body_value(cx, body))?
            }
            ExprKind::If(cond, then, other) => {
                let c = self.expr(cx, cond)?;
                let d = cx.reg();
                cx.emit(Inst::Mov(d, Op::C(0)));
                let (yes, no, done) = (cx.block(), cx.block(), cx.block());
                cx.end(Term::Br(c, yes, no), yes);
                if let Some(v) = self.body_value(cx, then)? {
                    cx.emit(Inst::Mov(d, v));
                }
                cx.end(Term::Jmp(done), no);
                if let Some(other) = other
                    && let Some(v) = self.body_value(cx, other)?
                {
                    cx.emit(Inst::Mov(d, v));
                }
                cx.end(Term::Jmp(done), done);
                Op::V(d)
            }
            ExprKind::Match(value, arms, other) => {
                let v = self.expr(cx, value)?;
                let d = cx.reg();
                cx.emit(Inst::Mov(d, Op::C(0)));
                let start = cx.cur;
                let done = cx.block();
                let mut cases = Vec::new();
                for (keys, body) in arms {
                    let b = cx.block();
                    cx.cur = b;
                    cases.extend(keys.iter().map(|k| (*k, b)));
                    if let Some(x) = self.body_value(cx, body)? {
                        cx.emit(Inst::Mov(d, x));
                    }
                    cx.blocks[cx.cur].term = Term::Jmp(done);
                }
                let b = cx.block();
                cx.cur = b;
                if let Some(x) = self.body_value(cx, other)? {
                    cx.emit(Inst::Mov(d, x));
                }
                cx.blocks[cx.cur].term = Term::Jmp(done);
                // The first arm that lists a value wins.
                let mut seen = HashSet::new();
                cases.retain(|c| seen.insert(c.0));
                cases.sort_by_key(|c| c.0);
                cx.blocks[start].term = Term::Switch(v, cases, b);
                cx.cur = done;
                Op::V(d)
            }
            ExprKind::Each { var, source, filter, body, gpu } => {
                self.each(cx, e, var, source, filter.as_deref(), body, *gpu)?
            }
            ExprKind::Comptime(inner) => self.expr(cx, inner)?,
            ExprKind::Call(name, args) => self.invoke(cx, e, name, args)?,
            ExprKind::Lambda { params, body, captures, .. } => self.lambda(cx, e, params, body, captures)?,
            ExprKind::Invoke(callee, args) => {
                let closure = self.expr(cx, callee)?;
                let closure = Op::V(cx.copy(closure));
                let mut values = vec![closure];
                for a in args {
                    values.push(self.expr(cx, a)?);
                }
                let code = cx.load(closure, 8, 8);
                let d = (e.ty != Ty::Unit).then(|| cx.reg());
                cx.emit(Inst::CallPtr(d, code, values));
                d.map_or(Op::C(0), Op::V)
            }
            ExprKind::Method { .. } => return internal(e.line, "internal: unresolved method".into()),
        })
    }

    /// `[value; n]`: the value is worked out for every place, unless once is the same.
    fn filled(&mut self, cx: &mut Cx, e: &Expr, value: &Expr, n: &Expr) -> R<Op> {
        let bytes = value.ty == Ty::Bool;
        let place = self.place(cx, e.line);
        let n = self.expr(cx, n)?;
        let n = Op::V(cx.copy(n));
        self.call(cx, "__check_fill", vec![n, place], false)?;
        let once = match &value.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Var(_) => true,
            ExprKind::Str(parts) => parts.iter().all(|p| matches!(p, StrPart::Lit(_))),
            ExprKind::Unary(UnOp::Neg, x) => matches!(x.kind, ExprKind::Int(_) | ExprKind::Float(_)),
            _ => false,
        };
        if once {
            let v = self.expr(cx, value)?;
            return self.call(cx, if bytes { "__list_bfilled" } else { "__list_filled" }, vec![n, v], true);
        }
        let (new, push) = if bytes { ("__list_bnew", "__list_bpush") } else { ("__list_new", "__list_push") };
        let list = self.call(cx, new, vec![n], true)?;
        let list = Op::V(cx.copy(list));
        let i = cx.copy(Op::C(0));
        let (head, inner, done) = (cx.block(), cx.block(), cx.block());
        cx.end(Term::Jmp(head), head);
        let more = cx.bin(BinK::Lt, Op::V(i), n);
        cx.end(Term::Br(more, inner, done), inner);
        let v = self.expr(cx, value)?;
        self.call(cx, push, vec![list, v], false)?;
        cx.emit(Inst::Bin(BinK::Add, i, Op::V(i), Op::C(1)));
        cx.end(Term::Jmp(head), done);
        Ok(list)
    }

    fn invoke(&mut self, cx: &mut Cx, e: &Expr, name: &str, args: &[Expr]) -> R<Op> {
        let own = name.strip_prefix(BUILT_IN);
        let name = own.unwrap_or(name);
        if own.is_none() && self.sources.contains_key(name) && (!cx.runtime || name.starts_with("__")) {
            let mut vals = Vec::new();
            for a in args {
                vals.push(self.expr(cx, a)?);
            }
            let returns = self.checked.sigs.get(name).is_none_or(|s| s.ret != Ty::Unit);
            return self.call(cx, name, vals, returns);
        }
        if own.is_none() && let Some(i) = self.prog.externs.iter().position(|x| x.name == name) {
            // "vm" calls are the interpreter's; a native program has the runtime's own versions.
            // This is what lets a decompiled .btb run both ways.
            let own = format!("__os_{}", self.prog.externs[i].symbol);
            if self.prog.externs[i].lib == "vm" && name != own {
                let known = self.sources.contains_key(&own) || self.prog.externs.iter().any(|x| x.name == own);
                if known {
                    return self.invoke(cx, e, &own, args);
                }
            }
            let mut vals = Vec::new();
            for a in args {
                vals.push(self.expr(cx, a)?);
            }
            let d = self.prog.externs[i].returns.then(|| cx.reg());
            cx.emit(Inst::CallExt(d, i, vals));
            return Ok(d.map_or(Op::C(0), Op::V));
        }
        if self.generated.contains_key(name) || name.starts_with("__show_") || name.starts_with("__promote_") {
            let mut vals = Vec::new();
            for a in args {
                vals.push(self.expr(cx, a)?);
            }
            return self.call(cx, name, vals, true);
        }
        if matches!(name, "print!" | "show!") {
            return self.print(cx, name == "print!", args);
        }
        if name == "input!" && !args.is_empty() {
            self.print(cx, false, args)?;
            return self.call(cx, "__input", vec![], true);
        }
        if name == "__text_arm" {
            // The number of the first arm with this text, or -1.
            let text = self.expr(cx, &args[0])?;
            let text = Op::V(cx.copy(text));
            let d = cx.copy(Op::C(-1));
            let done = cx.block();
            for (i, arm) in args[1..].iter().enumerate() {
                let arm = self.expr(cx, arm)?;
                let same = self.call(cx, "__str_eq", vec![text, arm], true)?;
                let (hit, miss) = (cx.block(), cx.block());
                cx.end(Term::Br(same, hit, miss), hit);
                cx.emit(Inst::Mov(d, Op::C(i as i64)));
                cx.end(Term::Jmp(done), miss);
            }
            cx.end(Term::Jmp(done), done);
            return Ok(Op::V(d));
        }
        if name == "__filled" {
            return self.filled(cx, e, &args[0], &args[1]);
        }
        if name == "__funcptr" {
            let ExprKind::Str(parts) = &args[0].kind else { return internal(e.line, "internal: __funcptr".into()) };
            let [StrPart::Lit(f)] = &parts[..] else { return internal(e.line, "internal: __funcptr".into()) };
            let id = self.func_id(f)?;
            let d = cx.reg();
            cx.emit(Inst::FuncAddr(d, id));
            return Ok(Op::V(d));
        }
        let mut a = Vec::with_capacity(args.len());
        for x in args {
            a.push(self.expr(cx, x)?);
        }
        let ty = args.first().map_or(Ty::Int, |x| x.ty.clone());
        let elem = match &ty {
            Ty::List(t) => (**t).clone(),
            _ => Ty::Int,
        };
        let float = |t: &Ty| *t == Ty::Float;
        if let Ty::Map(key, _) = &ty {
            let text = Op::C((**key == Ty::Str) as i64);
            match name {
                "contains" => return self.call(cx, "__map_has", vec![a[0], a[1], text], true),
                "get" => return self.call(cx, "__map_get_or", vec![a[0], a[1], a[2], text], true),
                "remove" => return self.call(cx, "__map_remove", vec![a[0], a[1], text], true),
                "keys" | "__keys" => return self.call(cx, "__map_keys", vec![a[0]], true),
                "values" if matches!(&ty, Ty::Map(_, v) if **v == Ty::Bool) => return self.call(cx, "__map_bvalues", vec![a[0]], true),
                "values" => return self.call(cx, "__map_values", vec![a[0]], true),
                "copy" => return self.call(cx, "__map_copy", vec![a[0], text], true),
                _ => {}
            }
        }
        let size = |n: &str| (n[4..].parse::<u8>().unwrap_or(64) / 8).max(1);
        let simple = |f: &str| -> Option<(&'static str, bool)> {
            Some(match f {
                "input!" => ("__input", true),
                "exists!" => ("__exists", true),
                "replace" => ("__replace", true),
                "starts_with" => ("__starts", true),
                "ends_with" => ("__ends", true),
                "reverse" if ty == Ty::Str => ("__str_reverse", true),
                "reverse" if elem == Ty::Bool => ("__list_breverse", true),
                "reverse" => ("__list_reverse", true),
                "eof!" => ("__eof", true),
                "args!" => ("__args", true),
                "exit!" => ("__rt_exit", false),
                "clock!" => ("__clock", true),
                "sleep!" => ("__sleep", false),
                "random!" => ("__random", true),
                "__f_more!" => ("__f_have", true),
                "__f_line!" => ("__f_next_line", true),
                "__f_chunk!" => ("__f_next_chunk", true),
                "split" => ("__split", true),
                "lines" => ("__lines", true),
                "words" => ("__words", true),
                "join" => ("__join", true),
                "trim" => ("__trim", true),
                "upper" => ("__upper", true),
                "lower" => ("__lower", true),
                "find" => ("__find", true),
                "repeat" => ("__repeat", true),
                "chr" => ("__chr", true),
                "range" => ("__range", true),
                "filter" => ("__filter", true),
                "__chars" => ("__split_chars", true),
                _ => return None,
            })
        };
        if name == "filter" && elem == Ty::Bool {
            return self.call(cx, "__filter_b", a, true);
        }
        if name == "write!" && args[0].ty == Ty::File {
            return self.call(cx, "__f_write", a, false);
        }
        if name == "write!" || (name == "read!" && a.len() <= 2) {
            let place = self.place(cx, e.line);
            let mut a = a;
            a.push(place);
            let f = match (name, a.len()) {
                ("write!", _) => "__write_file",
                (_, 2) => "__read_file",
                _ => "__read_ints",
            };
            return self.call(cx, f, a, name == "read!");
        }
        if let Some((f, value)) = simple(name) {
            return self.call(cx, f, a, value);
        }
        Ok(match name {
            "len" => cx.load(a[0], 8, 8),
            "push" => {
                let mut v = a[1];
                if elem.is_heap() {
                    let d = cx.load(a[0], 0, 8);
                    v = self.promote(cx, v, &elem, d)?;
                }
                let f = if elem == Ty::Bool { "__list_bpush" } else { "__list_push" };
                self.call(cx, f, vec![a[0], v], false)?
            }
            "pop" => {
                let place = self.place(cx, e.line);
                let f = if elem == Ty::Bool { "__list_bpop" } else { "__list_pop" };
                self.call(cx, f, vec![a[0], place], true)?
            }
            "sum" => {
                if float(&elem) {
                    self.call(cx, "__sum_float", a, true)?
                } else {
                    let place = if cx.wrap { Op::C(0) } else { self.place(cx, e.line) };
                    self.call(cx, "__sum_int", vec![a[0], place], true)?
                }
            }
            "min" | "max" if a.len() == 1 => {
                let f = format!("__{name}_{}", if float(&elem) { "float" } else if elem == Ty::Str { "str" } else { "int" });
                let place = self.place(cx, e.line);
                self.call(cx, &f, vec![a[0], place], true)?
            }
            "min" | "max" => {
                let k = if float(&ty) { BinK::FLt } else { BinK::Lt };
                let (mut x, mut y) = if name == "min" { (a[1], a[0]) } else { (a[0], a[1]) };
                if ty == Ty::Str {
                    (x, y) = (self.call(cx, "__str_cmp", vec![x, y], true)?, Op::C(0));
                }
                // second when `x < y`
                let c = cx.bin(k, x, y);
                let d = cx.reg();
                cx.emit(Inst::Mov(d, a[0]));
                let (yes, done) = (cx.block(), cx.block());
                cx.end(Term::Br(c, yes, done), yes);
                cx.emit(Inst::Mov(d, a[1]));
                cx.end(Term::Jmp(done), done);
                Op::V(d)
            }
            "abs" if float(&ty) => cx.un(UnK::FAbs, a[0]),
            "abs" => {
                let place = if cx.wrap { Op::C(0) } else { self.place(cx, e.line) };
                self.call(cx, "__abs", vec![a[0], place], true)?
            }
            "sqrt" => cx.un(UnK::FSqrt, a[0]),
            "floor" => cx.un(UnK::FFloor, a[0]),
            "log" => self.call(cx, "__log", vec![a[0], Op::C(0)], true)?,
            "log2" => self.call(cx, "__log", vec![a[0], Op::C(1)], true)?,
            "log10" => self.call(cx, "__log", vec![a[0], Op::C(2)], true)?,
            "pow" if float(&ty) => self.call(cx, "__pow", a, true)?,
            "pow" => {
                let place = self.place(cx, e.line);
                self.call(cx, "__pow_int", vec![a[0], a[1], place, Op::C(cx.wrap as i64)], true)?
            }
            "ceil" | "round" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2" | "exp" => {
                self.call(cx, &format!("__{name}"), a, true)?
            }
            "str" => self.to_str(cx, a[0], &ty)?,
            "int" => match ty {
                Ty::Float => cx.un(UnK::FToI, a[0]),
                Ty::Str => {
                    let place = self.place(cx, e.line);
                    self.call(cx, "__parse_int", vec![a[0], place], true)?
                }
                _ => a[0],
            },
            "float" => match ty {
                Ty::Int => cx.un(UnK::IToF, a[0]),
                Ty::Str => {
                    let place = self.place(cx, e.line);
                    self.call(cx, "__parse_float", vec![a[0], place], true)?
                }
                _ => a[0],
            },
            "__fixed" => {
                let f = if float(&ty) { "__fixed_float" } else { "__fixed_int" };
                self.call(cx, f, a, true)?
            }
            "__hex" => self.call(cx, "__hex_int", a, true)?,
            "__pad" => {
                let s = self.to_str(cx, a[0], &ty)?;
                let fill = if matches!(ty, Ty::Int | Ty::Float) && a[2] == Op::C(0) { Op::C(1) } else { a[2] };
                self.call(cx, "__pad_str", vec![s, a[1], fill], true)?
            }
            "sort" if a.len() == 2 => self.call(cx, "__sort_by", a, false)?,
            "sort" => {
                let f = match elem {
                    Ty::Float => "__sort_float",
                    Ty::Str => "__sort_str",
                    _ => "__sort_int",
                };
                self.call(cx, f, a, false)?
            }
            "contains" => {
                let f = match (&ty, &elem) {
                    (Ty::Str, _) => "__str_contains",
                    (_, Ty::Str) => "__list_contains_str",
                    (_, Ty::Float) => "__list_contains_float",
                    (_, Ty::Bool) => "__list_bcontains",
                    _ => "__list_contains",
                };
                self.call(cx, f, a, true)?
            }
            "slice" | "__slice" => {
                if a.len() == 2 {
                    a.push(cx.load(a[0], 8, 8));
                }
                let f = if ty == Ty::Str {
                    "__str_slice"
                } else if elem == Ty::Bool {
                    "__list_bslice"
                } else {
                    "__list_slice"
                };
                let place = self.place(cx, e.line);
                a.push(place);
                self.call(cx, f, a, true)?
            }
            "ord" => {
                let place = self.place(cx, e.line);
                let len = cx.load(a[0], 8, 8);
                let ok = cx.bin(BinK::Ne, len, Op::C(0));
                self.require(cx, ok, e.line, "ord() of empty text")?;
                let _ = place;
                cx.load(a[0], 16, 1)
            }
            // Like a copy of a list, one level deep: a list in a field is the same list in both.
            "copy" if matches!(ty, Ty::Rec(_)) => {
                let Ty::Rec(r) = ty else { return internal(e.line, "internal: copy of a record".into()) };
                let n = self.checked.records[r].fields.len() as i64;
                let rec = self.call(cx, "__record", vec![Op::C(8 * (n + 1))], true)?;
                for off in (1..=n).map(|i| 8 * i) {
                    let v = cx.load(a[0], off, 8);
                    cx.emit(Inst::Store(rec, off, v, 8));
                }
                rec
            }
            "copy" if elem == Ty::Bool => self.call(cx, "__list_bcopy", a, true)?,
            "copy" => self.call(cx, "__list_copy", a, true)?,
            "assert" => {
                let place = self.place(cx, e.line);
                let msg = match a.get(1) {
                    Some(m) => *m,
                    None => self.data(cx, b"assertion failed"),
                };
                let (bad, good) = (cx.block(), cx.block());
                cx.end(Term::Br(a[0], good, bad), bad);
                self.call(cx, "__fail", vec![place, msg], false)?;
                cx.end(Term::Trap, good);
                Op::C(0)
            }
            "syscall!" => {
                let d = cx.reg();
                cx.emit(Inst::Syscall(d, a));
                Op::V(d)
            }
            "peek8" | "peek16" | "peek32" | "peek64" => cx.load(a[0], 0, size(name)),
            "poke8" | "poke16" | "poke32" | "poke64" => {
                cx.emit(Inst::Store(a[0], 0, a[1], size(name)));
                Op::C(0)
            }
            "__static" => {
                let ExprKind::Int(size) = args[0].kind else { unreachable!("a `$` size") };
                let at = self.module.bss.next_multiple_of(16);
                self.module.bss = at + (size as u32).next_multiple_of(16);
                let d = cx.reg();
                cx.emit(Inst::Bss(d, at));
                Op::V(d)
            }
            "bytes" if self.library => {
                return Err(Error::new(e.line, e.col, "an exported function cannot use bytes(): nothing would free it".into()));
            }
            "bytes" => self.call(cx, "__bytes", a, true)?,
            "addr" | "bits" | "frombits" | "__cast_str" | "__cast_ints" | "__cast_floats" | "__cast_bools"
            | "__cast_strs" | "__cast_int_rows" | "__cast_float_rows" => a[0],
            "__top_level" => {
                let d = cx.reg();
                cx.emit(Inst::Call(Some(d), self.module.main, vec![]));
                Op::V(d)
            }
            "ushr" => cx.bin(BinK::Shr, a[0], a[1]),
            "udiv" => cx.bin(BinK::UDiv, a[0], a[1]),
            "urem" => cx.bin(BinK::URem, a[0], a[1]),
            "umulh" => cx.bin(BinK::UMulH, a[0], a[1]),
            "mulh" => cx.bin(BinK::MulH, a[0], a[1]),
            "wadd" => cx.bin(BinK::Add, a[0], a[1]),
            "wsub" => cx.bin(BinK::Sub, a[0], a[1]),
            "wmul" => cx.bin(BinK::Mul, a[0], a[1]),
            "ult" => cx.bin(BinK::ULt, a[0], a[1]),
            "ule" => cx.bin(BinK::ULe, a[0], a[1]),
            "__global" => {
                let d = cx.reg();
                if let Op::C(slot) = a[0] {
                    cx.emit(Inst::Bss(d, slot as u32 * 8));
                    Op::V(d)
                } else {
                    cx.emit(Inst::Bss(d, 0));
                    let offset = cx.bin(BinK::Shl, a[0], Op::C(3));
                    cx.bin(BinK::Add, Op::V(d), offset)
                }
            }
            "__alloc_raw" => return internal(e.line, "internal: __alloc_raw".into()),
            "__argc" | "__argv" => {
                let d = cx.reg();
                cx.emit(Inst::Bss(d, if name == "__argc" { 8 } else { 16 }));
                cx.load(Op::V(d), 0, 8)
            }
            "__callptr3" => {
                let d = cx.reg();
                cx.emit(Inst::CallPtr(Some(d), a[0], a[1..].to_vec()));
                Op::V(d)
            }
            "__protect" => {
                let d = cx.reg();
                cx.emit(Inst::Protect(d, a[0], a[1], a[2], a[3]));
                Op::V(d)
            }
            "__escape" => {
                cx.emit(Inst::Escape(a[0]));
                Op::C(0)
            }
            "__clone" => {
                let d = cx.reg();
                cx.emit(Inst::Clone(d, a[0], a[1], a[2], a[3]));
                Op::V(d)
            }
            _ => return internal(e.line, format!("internal: unknown builtin '{name}'")),
        })
    }

    /// A closure is `[depth, code, copier, captured values...]`. Its body becomes a function whose
    /// first value is the closure itself.
    fn lambda(&mut self, cx: &mut Cx, e: &Expr, params: &[(String, Option<TyExpr>)], body: &[Stmt], captures: &[(String, Ty)]) -> R<Op> {
        let Ty::Fn(types, ret) = &e.ty else { return internal(e.line, "internal: closure without type".into()) };
        let name = format!("lambda${}", self.module.funcs.len());
        let id = self.add_func(&name);
        let mut w = Cx::new(1 + params.len() as u32);
        w.wrap = cx.wrap;
        w.owner = cx.owner.clone();
        w.ret = (**ret).clone();
        for (i, (captured, ty)) in captures.iter().enumerate() {
            let v = w.load(Op::V(0), 24 + 8 * i as i64, 8);
            let v = w.copy(v);
            w.declare(captured, v, ty.clone());
        }
        w.scopes.push(Vec::new());
        for (i, ((param, _), ty)) in params.iter().zip(types).enumerate() {
            w.declare(param, i as V + 1, ty.clone());
        }
        let value = self.body_value(&mut w, body)?;
        let value = if **ret == Ty::Unit { Op::C(0) } else { value.unwrap_or(Op::C(0)) };
        w.leave_flow(Term::Ret(value));
        self.module.funcs[id] = ir::Func { name, params: 1 + params.len() as u32, nvregs: w.nv, blocks: w.blocks };

        // Only here is it known what was captured, so the routine that copies it out is made here.
        let size = 8 * (3 + captures.len());
        let copier = format!("__promote_C{id}");
        let mut source = format!("fn {copier}(v: int, d: int) -> int {{\n out := __alloc_at(d, {size})\n poke64(out, d)\n poke64(out + 8, peek64(v + 8))\n poke64(out + 16, peek64(v + 16))\n");
        for (i, (_, ty)) in captures.iter().enumerate() {
            let off = 24 + 8 * i;
            if ty.is_heap() {
                let inner = self.helper(Helper::Promote, ty)?;
                source += &format!(" poke64(out + {off}, {inner}(peek64(v + {off}), d))\n");
            } else {
                source += &format!(" poke64(out + {off}, peek64(v + {off}))\n");
            }
        }
        source += " out\n}";
        let mut helper = Program::default();
        crate::parse::parse(&source, &mut helper, true, &[])?;
        self.generated.insert(copier.clone(), helper.funcs.pop().expect("generated helper"));
        let copier = self.func_id(&copier)?;

        let values: Vec<V> = captures
            .iter()
            .map(|c| cx.find(&c.0).map(|l| l.v).ok_or_else(|| Error::new(e.line, e.col, format!("internal: nothing to capture for '{}'", c.0))))
            .collect::<R<_>>()?;
        let closure = self.call(cx, "__record", vec![Op::C(size as i64)], true)?;
        for (offset, f) in [(8, id), (16, copier)] {
            let d = cx.reg();
            cx.emit(Inst::FuncAddr(d, f));
            cx.emit(Inst::Store(closure, offset, Op::V(d), 8));
        }
        for (i, v) in values.into_iter().enumerate() {
            cx.emit(Inst::Store(closure, 24 + 8 * i as i64, Op::V(v), 8));
        }
        Ok(closure)
    }

    fn print(&mut self, cx: &mut Cx, newline: bool, args: &[Expr]) -> R<Op> {
        let allocates = print_frees(args, &self.users, self.checked);
        let emit = |lw: &mut Self, cx: &mut Cx| -> R<Option<Op>> {
            for (i, x) in args.iter().enumerate() {
                if i > 0 {
                    lw.call(cx, "__out_space", vec![], false)?;
                }
                let v = lw.expr(cx, x)?;
                match x.ty {
                    Ty::Int => lw.call(cx, "__out_int", vec![v], false)?,
                    Ty::Str => lw.call(cx, "__out_str", vec![v], false)?,
                    _ => {
                        let s = lw.to_str(cx, v, &x.ty)?;
                        lw.call(cx, "__out_str", vec![s], false)?
                    }
                };
            }
            Ok(None)
        };
        // Text built only for printing is dropped straight away, so printing in a loop never piles up.
        if allocates {
            self.rewind(cx, &Ty::Unit, emit)?;
        } else {
            emit(self, cx)?;
        }
        if newline {
            self.call(cx, "__out_newline", vec![], false)?;
        }
        Ok(Op::C(0))
    }

    fn each(
        &mut self,
        cx: &mut Cx,
        e: &Expr,
        var: &str,
        source: &Iter,
        filter: Option<&Expr>,
        body: &Expr,
        gpu: bool,
    ) -> R<Op> {
        let out_elem = match &e.ty {
            Ty::List(t) => (**t).clone(),
            _ => Ty::Int,
        };
        let elem = match source {
            Iter::List(l) => match &l.ty {
                Ty::List(t) => (**t).clone(),
                _ => Ty::Int,
            },
            Iter::Range(..) => Ty::Int,
        };
        // `base` is the first number of a range; `list` is the source list.
        let (base, list, count) = match source {
            Iter::Range(a, b) => {
                let a = self.expr(cx, a)?;
                let a = Op::V(cx.copy(a));
                let b = self.expr(cx, b)?;
                let n = cx.bin(BinK::Sub, b, a);
                let n = Op::V(cx.copy(n));
                // An empty or backwards range gives an empty list.
                let neg = cx.bin(BinK::Lt, n, Op::C(0));
                let (fix, done) = (cx.block(), cx.block());
                cx.end(Term::Br(neg, fix, done), fix);
                let Op::V(nv) = n else { unreachable!() };
                cx.emit(Inst::Mov(nv, Op::C(0)));
                cx.end(Term::Jmp(done), done);
                (a, None, n)
            }
            Iter::List(l) => {
                let l = self.expr(cx, l)?;
                let l = Op::V(cx.copy(l));
                let n = cx.load(l, 8, 8);
                (Op::C(0), Some(l), n)
            }
        };
        // A C library starts no threads of its own.
        let parallel = !self.clib
            && filter.is_none()
            && !out_elem.is_heap()
            && !expr_unshareable(body, &self.users, &self.checked.unshareable);
        if parallel {
            return self.each_parallel(cx, var, &elem, base, list, count, body, gpu);
        }

        let cap = if filter.is_none() { count } else { Op::C(8) };
        let (out_bytes, bytes) = (out_elem == Ty::Bool, elem == Ty::Bool);
        let out = self.call(cx, if out_bytes { "__list_bnew" } else { "__list_new" }, vec![cap], true)?;
        let i = cx.copy(Op::C(0));
        let x = cx.reg();
        let (head, inner, step, done) = (cx.block(), cx.block(), cx.block(), cx.block());
        cx.end(Term::Jmp(head), head);
        let more = cx.bin(BinK::Lt, Op::V(i), count);
        cx.end(Term::Br(more, inner, done), inner);
        self.fetch(cx, x, i, base, list, bytes);
        cx.scopes.push(Vec::new());
        cx.declare(var, x, elem);
        if let Some(f) = filter {
            let c = self.expr(cx, f)?;
            let keep = cx.block();
            cx.end(Term::Br(c, keep, step), keep);
        }
        let mut v = self.expr(cx, body)?;
        if out_elem.is_heap() {
            let d = cx.load(out, 0, 8);
            v = self.promote(cx, v, &out_elem, d)?;
        }
        self.call(cx, if out_bytes { "__list_bpush" } else { "__list_push" }, vec![out, v], false)?;
        cx.scopes.pop();
        cx.end(Term::Jmp(step), step);
        cx.emit(Inst::Bin(BinK::Add, i, Op::V(i), Op::C(1)));
        cx.end(Term::Jmp(head), done);
        Ok(out)
    }

    /// Loads item `i` of the source into `x`.
    fn fetch(&mut self, cx: &mut Cx, x: V, i: V, base: Op, list: Option<Op>, bytes: bool) {
        match list {
            Some(l) => {
                let data = cx.load(l, 24, 8);
                let at = self.element(cx, data, Op::V(i), bytes);
                cx.emit(Inst::Load(x, at, 0, if bytes { 1 } else { 8 }));
            }
            None => cx.emit(Inst::Bin(BinK::Add, x, base, Op::V(i))),
        }
    }

    /// The body becomes a function over a slice of the work, which the runtime may spread over threads.
    #[allow(clippy::too_many_arguments)]
    fn each_parallel(
        &mut self,
        cx: &mut Cx,
        var: &str,
        elem: &Ty,
        base: Op,
        list: Option<Op>,
        count: Op,
        body: &Expr,
        gpu: bool,
    ) -> R<Op> {
        // Outer variables the body reads travel in the context block.
        let mut captured: Vec<Local> = Vec::new();
        let mut heavy = false;
        let mut recursive = false;
        walk_expr(
            body,
            &mut |x| match &x.kind {
                ExprKind::Var(n) if n != var => {
                    if let Some(l) = cx.find(n)
                        && !captured.iter().any(|c| c.name == *n)
                    {
                        captured.push(l.clone());
                    }
                }
                ExprKind::Call(n, _) if self.users.contains(n) => {
                    heavy = true;
                    recursive |= self.serial.contains(n);
                }
                _ => {}
            },
            &mut |_| {},
        );

        let out_bytes = matches!(&body.ty, Ty::Bool);
        let out = self.call(cx, if out_bytes { "__list_bsized" } else { "__list_sized" }, vec![count], true)?;
        let ctx = self.call(cx, "__record", vec![Op::C(8 * (captured.len() as i64 + 2))], true)?;
        cx.emit(Inst::Store(ctx, 0, list.unwrap_or(base), 8));
        cx.emit(Inst::Store(ctx, 8, out, 8));
        for (i, c) in captured.iter().enumerate() {
            cx.emit(Inst::Store(ctx, 16 + 8 * i as i64, Op::V(c.v), 8));
        }

        // A loop that goes to the GPU wraps around on overflow, here too: a shader cannot stop.
        let captured_types: Vec<(String, Ty)> = captured.iter().map(|c| (c.name.clone(), c.ty.clone())).collect();
        let shader = if gpu { crate::msl::kernel(body, var, elem, list.is_some(), &captured_types).ok() } else { None };
        let kernel = if shader.is_some() { crate::msl::kernel_ops(body, var, Some(elem), list.is_some(), &captured_types).ok() } else { None };
        let name = format!("each${}", self.module.funcs.len());
        let id = self.add_func(&name);
        let mut w = Cx::new(3);
        w.wrap = cx.wrap || shader.is_some();
        w.owner = cx.owner.clone();
        let (ctxv, lo, hi) = (Op::V(0), 1, Op::V(2));
        for (i, c) in captured.iter().enumerate() {
            let r = w.reg();
            w.emit(Inst::Load(r, ctxv, 16 + 8 * i as i64, 8));
            w.declare(&c.name, r, c.ty.clone());
        }
        let src = w.load(ctxv, 0, 8);
        let dst = w.load(ctxv, 8, 8);
        let dst = w.load(dst, 24, 8);
        let x = w.reg();
        w.declare(var, x, elem.clone());
        let (head, inner, done) = (w.block(), w.block(), w.block());
        w.end(Term::Jmp(head), head);
        let more = w.bin(BinK::Lt, Op::V(lo), hi);
        w.end(Term::Br(more, inner, done), inner);
        self.fetch(&mut w, x, lo, src, list.map(|_| src), *elem == Ty::Bool);
        let v = self.expr(&mut w, body)?;
        let at = self.element(&mut w, dst, Op::V(lo), out_bytes);
        w.emit(Inst::Store(at, 0, v, if out_bytes { 1 } else { 8 }));
        w.emit(Inst::Bin(BinK::Add, lo, Op::V(lo), Op::C(1)));
        w.end(Term::Jmp(head), done);
        w.leave_flow(Term::Ret(Op::C(0)));
        self.module.funcs[id] = ir::Func { name, params: 3, nvregs: w.nv, blocks: w.blocks };

        let worker = cx.reg();
        cx.emit(Inst::FuncAddr(worker, id));
        let min = Op::C(if recursive { i64::MAX } else if heavy { 2 } else { PARALLEL_MIN });
        let done = cx.block();
        if let Some(shader) = shader {
            let shader = self.data(cx, shader.as_bytes());
            let ncap = Op::C(captured.len() as i64);
            // For the Vulkan helper: where it is kept under `.bt`, a zero byte, and the kernel (none: no GPU).
            let mut extra = format!("features/{}/vulkan/bt-feature-vulkan\0", env!("CARGO_PKG_VERSION")).into_bytes();
            extra.extend(kernel.map(|k| k.encode()).unwrap_or_default());
            let extra = self.data(cx, &extra);
            let ok = self.call(cx, "__gpu_each", vec![shader, ctx, count, ncap, Op::C(list.is_some() as i64), extra], true)?;
            let cpu = cx.block();
            cx.end(Term::Br(ok, done, cpu), cpu);
        }
        self.call(cx, "__parallel", vec![Op::V(worker), ctx, count, min], false)?;
        cx.end(Term::Jmp(done), done);
        Ok(out)
    }
}

/// The functions that can reach a call cycle: those on one, and those that call something that is.
fn recursive(prog: &Program) -> HashSet<String> {
    let calls: HashMap<&str, HashSet<String>> = prog
        .funcs
        .iter()
        .map(|f| {
            let mut out = HashSet::new();
            let wrapper = Expr::new(ExprKind::Rewind(f.body.clone()), 1, 1);
            walk_expr(
                &wrapper,
                &mut |e| {
                    if let ExprKind::Call(n, _) = &e.kind {
                        out.insert(n.clone());
                    }
                },
                &mut |_| {},
            );
            (f.name.as_str(), out)
        })
        .collect();
    // Which functions each one can reach, by repeating until nothing grows.
    let mut reach: HashMap<&str, HashSet<String>> = calls.clone();
    loop {
        let mut changed = false;
        for (f, direct) in &calls {
            let mut more: HashSet<String> = HashSet::new();
            for g in direct {
                if let Some(r) = reach.get(g.as_str()) {
                    more.extend(r.iter().cloned());
                }
            }
            let mine = reach.get_mut(f).unwrap();
            let before = mine.len();
            mine.extend(more);
            changed |= mine.len() != before;
        }
        if !changed {
            break;
        }
    }
    // On a cycle, or able to call something on one.
    let cyclic: HashSet<&str> = reach.iter().filter(|(f, r)| r.contains(**f)).map(|(f, _)| *f).collect();
    reach
        .iter()
        .filter(|(f, r)| cyclic.contains(**f) || r.iter().any(|g| cyclic.contains(g.as_str())))
        .map(|(f, _)| f.to_string())
        .collect()
}

fn used_names(body: &[Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    let wrapper = Expr::new(ExprKind::Rewind(body.to_vec()), 1, 1);
    walk_expr(
        &wrapper,
        &mut |e| {
            if let ExprKind::Var(n) = &e.kind {
                out.insert(n.clone());
            }
        },
        &mut |_| {},
    );
    out
}
