//! The pipeline from source text to an optimized IR module.

use crate::ast::*;
use crate::check::{Checked, check, const_reads};
use crate::ir::Module;
use crate::lower::Lowerer;
use crate::parse::{library, parse};
use crate::vm::{Stop, Vm};
use crate::{Error, opt};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const PRELUDE: &str = include_str!("prelude.bt");
const PYGLUE: &str = include_str!("pyglue.bt");
const CGLUE: &str = include_str!("clib.bt");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// The interpreter and `.btb` files.
    Vm,
    MacArm,
    MacX64,
    LinuxX64,
    LinuxArm,
    WindowsX64,
    WindowsArm,
    Wasm,
}

pub const NATIVE: [Target; 6] =
    [Target::MacArm, Target::MacX64, Target::LinuxX64, Target::LinuxArm, Target::WindowsX64, Target::WindowsArm];

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Target::Vm => "btb",
            Target::MacArm => "macos-arm64",
            Target::MacX64 => "macos-x64",
            Target::LinuxX64 => "linux-x64",
            Target::LinuxArm => "linux-arm64",
            Target::WindowsX64 => "windows-x64",
            Target::WindowsArm => "windows-arm64",
            Target::Wasm => "wasm",
        }
    }

    pub fn parse(s: &str) -> Option<Target> {
        NATIVE.iter().copied().chain([Target::Wasm]).find(|t| t.name() == s)
    }

    pub fn host() -> Option<Target> {
        let arm = cfg!(target_arch = "aarch64");
        // 32-bit ARM, RISC-V and the like have no code generator here: they interpret.
        if !arm && !cfg!(target_arch = "x86_64") {
            return None;
        }
        Some(if cfg!(target_os = "macos") {
            if arm { Target::MacArm } else { Target::MacX64 }
        } else if cfg!(target_os = "linux") {
            if arm { Target::LinuxArm } else { Target::LinuxX64 }
        } else if cfg!(target_os = "windows") {
            if arm { Target::WindowsArm } else { Target::WindowsX64 }
        } else {
            return None;
        })
    }

    pub fn windows(self) -> bool {
        matches!(self, Target::WindowsX64 | Target::WindowsArm)
    }

    pub fn arm(self) -> bool {
        matches!(self, Target::MacArm | Target::LinuxArm | Target::WindowsArm)
    }

    /// Which `os "..."` blocks of the prelude apply.
    fn tags(self) -> Vec<&'static str> {
        #[cfg(feature = "hypo")]
        let shared = !matches!(self, Target::Vm | Target::Wasm) && crate::opt::hypo().0 & crate::hypo::Parts::THREADS != 0;
        #[cfg(not(feature = "hypo"))]
        let shared = false;
        let mut tags = self.system_tags().to_vec();
        // Whether plain loops may run on all cores (Hyper-O, part 3).
        tags.push(if shared { "loops-on-cores" } else { "loops-on-one-core" });
        tags
    }

    fn system_tags(self) -> &'static [&'static str] {
        match self {
            Target::Vm => &["vm", "exe"],
            Target::MacArm => &["macos", "macos-arm64", "exe"],
            Target::MacX64 => &["macos", "macos-x64", "exe"],
            Target::LinuxX64 => &["linux-x64", "linux-exe", "exe"],
            Target::LinuxArm => &["linux-arm64", "linux-exe", "exe"],
            Target::WindowsX64 | Target::WindowsArm => &["windows", "windows-exe", "exe"],
            Target::Wasm => &["wasm", "exe"],
        }
    }

    /// The same for a Python module: no executable runtime, and no Metal.
    fn module_tags(self) -> Vec<&'static str> {
        let mut tags: Vec<&str> =
            self.system_tags().iter().copied().filter(|t| !matches!(*t, "exe" | "linux-exe" | "windows-exe" | "macos-arm64")).collect();
        tags.extend(["python", "loops-on-one-core"]);
        if matches!(self, Target::LinuxX64 | Target::LinuxArm) {
            tags.push("linux-python");
        }
        if self.windows() {
            tags.push("windows-python");
        }
        tags
    }
}

/// Every operating-system function the runtime can call: symbol to (parameters, gives a value).
pub fn runtime_externs() -> HashMap<String, (usize, bool)> {
    let mut out = HashMap::new();
    for target in NATIVE {
        let mut prog = Program::default();
        let parsed = |prog: &mut Program, source, tags: &[&str]| parse(source, prog, true, tags).is_ok();
        if parsed(&mut prog, PRELUDE, &target.tags()) {
            let mut hosted = Program::default();
            let tags = target.module_tags();
            // A C library also uses what hosted code and its own glue declare.
            if parsed(&mut hosted, PRELUDE, &tags) && parsed(&mut hosted, CGLUE, &tags) {
                prog.externs.append(&mut hosted.externs);
            }
            out.extend(prog.externs.into_iter().map(|x| (x.symbol, (x.params, x.returns))));
        }
    }
    out
}

/// Parses and checks the runtime plus `source`.
pub fn front(source: &str, target: Target) -> Result<(Program, Checked), Error> {
    let mut prog = Program::default();
    library(PRELUDE, &mut prog, &target.tags()).map_err(|e| e.within("prelude"))?;
    parse(source, &mut prog, false, &target.tags())?;
    let checked = check(&mut prog)?;
    Ok((prog, checked))
}

/// A Python module: the runtime, the glue, then the program. `name` is the module's name.
pub fn compile_module(source: &str, file: &Path, target: Target, name: &str) -> Result<Module, Error> {
    // The first pass only finds what the program exports and what types those have.
    let (first, checked) = front(source, target)?;
    let exports = crate::python::exports(&first, &checked, source)?;
    let glue = crate::python::glue(name, &exports, crate::native::stack_budget(target), &crate::python::module_doc(source));
    let (prog, checked) = hosted(source, target, PYGLUE, &glue, "Python glue")?;
    let exports = [(format!("PyInit_{name}"), "__py_init".to_string())];
    finish(source, file, prog, checked, Some(&exports))
}

/// The runtime, a host's glue, then the program.
fn hosted(source: &str, target: Target, fixed: &str, glue: &str, what: &str) -> Result<(Program, Checked), Error> {
    let mut prog = Program::default();
    let tags = target.module_tags();
    parse(PRELUDE, &mut prog, true, &tags).map_err(|e| e.within("prelude"))?;
    parse(fixed, &mut prog, true, &tags).map_err(|e| e.within(what))?;
    parse(glue, &mut prog, true, &tags).map_err(|e| e.within(what))?;
    parse(source, &mut prog, false, &tags)?;
    let checked = check(&mut prog)?;
    Ok((prog, checked))
}

/// A C library: the module and its header.
pub fn compile_clib(source: &str, file: &Path, target: Target, name: &str) -> Result<(Module, String, Vec<String>), Error> {
    let (first, checked) = front(source, target)?;
    let wasm = target == Target::Wasm;
    let exports = crate::clib::exports(name, &first, &checked, wasm)?;
    // Nothing would run top-level code at a moment the caller could rely on.
    let constant = |s: &&Stmt| matches!(s, Stmt::Let { name, .. } if checked.consts.iter().any(|c| c.0 == *name));
    if let Some(s) = first.main.iter().find(|s| !constant(s)) {
        let line = match s {
            Stmt::Let { line, .. } | Stmt::Assign { line, .. } | Stmt::Unpack { line, .. } => *line,
            Stmt::Break(line) | Stmt::Continue(line) | Stmt::Return(_, line) => *line,
            Stmt::Expr(e) | Stmt::While { cond: e, .. } => e.line,
            Stmt::For { body, .. } => body.first().map_or(1, |s| if let Stmt::Expr(e) = s { e.line } else { 1 }),
            Stmt::With { line, .. } => *line,
        };
        return Err(Error::new(line, 1, "a library only defines things: move this into a function".into()));
    }
    // WebAssembly's stack is the engine's own, not memory the library can provide.
    let stack = if wasm { 0 } else { crate::native::stack_budget(target) + (2 << 20) };
    let glue = crate::clib::glue(&exports, stack);
    let (prog, checked) = hosted(source, target, CGLUE, &glue, "library glue")?;
    let mut offered: Vec<(String, String)> =
        exports.iter().enumerate().map(|(i, e)| (e.symbol.clone(), format!("__lib_w{i}"))).collect();
    if wasm {
        offered.push((format!("{name}_alloc"), "__lib_malloc".into()));
    }
    offered.push((format!("{name}_error"), format!("__lib_w{}", exports.len())));
    offered.push((format!("{name}_free"), format!("__lib_w{}", exports.len() + 1)));
    let mut module = finish(source, file, prog, checked, Some(&offered))?;
    module.floats = exports.iter().map(|e| e.floats()).collect();
    Ok((module, crate::clib::header(name, &exports, wasm), crate::clib::signatures(&exports, wasm)))
}

pub fn compile(source: &str, file: &Path, target: Target) -> Result<Module, Error> {
    let (prog, checked) = front(source, target)?;
    // A file without statements does nothing when it runs, which surprises who comes from C, Rust or Go.
    // The constants of imported modules are put in `main` too, named `module.name`.
    let empty = prog.main.iter().all(|s| matches!(s, Stmt::Let { name, .. } if name.contains('.')));
    if empty && let Some(f) = prog.funcs.iter().find(|f| matches!(f.name.as_str(), "main!" | "main") && f.params.is_empty()) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            use std::io::Write;
            // A note that cannot be written must not stop the build, as `eprintln!` would.
            let _ = writeln!(std::io::stderr(), "bt: note: nothing calls '{0}'; a program starts at its first line, so end the file with '{0}()'", f.name);
        });
    }
    finish(source, file, prog, checked, None)
}

fn finish(
    source: &str,
    file: &Path,
    mut prog: Program,
    checked: Checked,
    library: Option<&[(String, String)]>,
) -> Result<Module, Error> {
    let name = file.file_name().map_or_else(|| "main.bt".into(), |n| n.to_string_lossy().into_owned());
    let dir = file.parent().unwrap_or_else(|| Path::new(""));
    let values = evaluate_comptime(source, &name, dir)?;
    if !values.is_empty() {
        for_each_expr(&mut prog, &mut |e| {
            if matches!(e.kind, ExprKind::Comptime(_))
                && let Some(v) = values.get(&(e.line, e.col))
            {
                *e = v.clone();
            }
            Ok(())
        })?;
    }
    let mut module = match library {
        Some(exports) => Lowerer::library(&prog, &checked, &prog.main, &name, exports)?,
        None => Lowerer::run(&prog, &checked, &prog.main, &name, false)?,
    };
    opt::optimize(&mut module);
    Ok(module)
}

/// Runs every `$` expression in the interpreter and returns its value by source position.
fn evaluate_comptime(source: &str, name: &str, dir: &Path) -> Result<HashMap<(u32, u32), Expr>, Error> {
    let mut values = HashMap::new();
    if !source.contains('$') {
        return Ok(values);
    }
    let (mut prog, checked) = front(source, Target::Vm)?;
    // Top-level constants in order, so that later `$` expressions can use earlier ones.
    let mut consts: Vec<Stmt> = Vec::new();
    let mut main = std::mem::take(&mut prog.main);
    let base = prog.clone();
    let mut eval = |e: &mut Expr, consts: &[Stmt]| -> Result<(), Error> {
        let ExprKind::Comptime(inner) = &e.kind else { return Ok(()) };
        let key = (e.line, e.col);
        let fail = |why: String| Error::new(key.0, key.1, format!("'$' failed while compiling: {why}"));
        let name_of = |s: &Stmt| if let Stmt::Let { name, .. } = s { name.clone() } else { String::new() };
        let ready: Vec<String> = consts.iter().map(name_of).collect();
        let all: HashSet<&str> = checked.consts.iter().map(|c| c.0.as_str()).collect();
        if let Some(late) = const_reads(inner, "", &base.funcs, &all).into_iter().find(|c| !ready.contains(c)) {
            return Err(fail(format!("'{late}' has no value yet here")));
        }
        // `$ read!` paths start beside the file they are written in.
        let section = base.sections.iter().rev().find(|s| s.0 <= key.0);
        // Someone else's code must not put this machine's files into the program.
        let fetched = section.is_some_and(|s| s.1.starts_with(crate::git::HOST));
        if fetched {
            for_each_in_expr(&mut (**inner).clone(), &mut |x| match &x.kind {
                ExprKind::Call(name, _) if name == "read!" => Err(fail("a fetched module cannot use '$ read!'".into())),
                _ => Ok(()),
            })?;
        }
        // `$ bytes(n)` is memory the program keeps, not a number: only `n` is worked out now.
        let (inner, block) = match &inner.kind {
            ExprKind::Call(name, size) if name == "bytes" && size.len() == 1 => (&size[0], true),
            _ => (&**inner, false),
        };
        let mut run = consts.to_vec();
        run.push(Stmt::Return(Some(inner.clone()), e.line));
        let mut module = Lowerer::run(&base, &checked, &run, name, true)?;
        opt::optimize(&mut module);
        let mut vm = Vm::new(&module, &[]);
        let folder = section.and_then(|s| s.1.rsplit_once('/')).map_or("", |s| s.0);
        vm.dir = dir.join(folder);
        // The check above explains; this one holds whatever the reading is called.
        vm.no_files = fetched;
        let value = match vm.run() {
            Ok(v) => v,
            Err(Stop::Exit(code)) => return Err(fail(format!("stopped with code {code}"))),
            Err(Stop::Fault(why)) => return Err(fail(why)),
        };
        let mut literal = literal(&vm, &checked, &inner.ty, value, key, 0).map_err(fail)?;
        if block {
            if !(0..=1 << 30).contains(&value) {
                return Err(fail(format!("cannot keep {value} bytes")));
            }
            let size = literal.clone();
            literal.kind = ExprKind::Call("__static".into(), vec![size]);
        }
        values.insert(key, literal.clone());
        *e = literal;
        Ok(())
    };
    for s in &mut main {
        for_each_in_stmt(s, &mut |e| eval(e, &consts))?;
        if let Stmt::Let { name, .. } = s
            && checked.consts.iter().any(|c| c.0 == *name)
        {
            consts.push(s.clone());
        }
    }
    for f in &mut prog.funcs {
        for s in &mut f.body {
            for_each_in_stmt(s, &mut |e| eval(e, &consts))?;
        }
    }
    Ok(values)
}

fn literal(vm: &Vm, checked: &Checked, ty: &Ty, v: i64, at: (u32, u32), depth: u32) -> Result<Expr, String> {
    let stop = |_| "bad value".to_string();
    let kind = match ty {
        Ty::Int => ExprKind::Int(v),
        Ty::Bool => ExprKind::Bool(v != 0),
        Ty::Float => ExprKind::Float(f64::from_bits(v as u64)),
        Ty::Str => {
            let len = vm.load(v + 8, 8).map_err(stop)?;
            let bytes = vm.bytes(v + 16, len).map_err(stop)?;
            let text = std::str::from_utf8(bytes).map_err(|_| "the text is not valid UTF-8".to_string())?;
            ExprKind::Str(vec![StrPart::Lit(text.to_string())])
        }
        Ty::List(elem) => {
            let len = vm.load(v + 8, 8).map_err(stop)?;
            if len > 100_000 {
                return Err(format!("a list of {len} items is too big to build into the program"));
            }
            let data = vm.load(v + 24, 8).map_err(stop)?;
            let mut items = Vec::new();
            for i in 0..len {
                let item = vm.load(data + i * 8, 8).map_err(stop)?;
                items.push(literal(vm, checked, elem, item, at, depth + 1)?);
            }
            ExprKind::List(items)
        }
        Ty::Map(key, value) => {
            let len = vm.load(v + 8, 8).map_err(stop)?;
            if len > 100_000 {
                return Err(format!("a map of {len} items is too big to build into the program"));
            }
            let data = |list: i64| vm.load(list + 24, 8);
            let keys = data(vm.load(v + 16, 8).map_err(stop)?).map_err(stop)?;
            let values = data(vm.load(v + 24, 8).map_err(stop)?).map_err(stop)?;
            let mut entries = Vec::new();
            for i in 0..len {
                let k = vm.load(keys + i * 8, 8).map_err(stop)?;
                let x = vm.load(values + i * 8, 8).map_err(stop)?;
                entries.push((
                    literal(vm, checked, key, k, at, depth + 1)?,
                    literal(vm, checked, value, x, at, depth + 1)?,
                ));
            }
            ExprKind::Map(entries)
        }
        Ty::Rec(r) => {
            if depth > 100 {
                return Err("the value is nested too deeply".into());
            }
            let rec = &checked.records[*r];
            let part = |i: i64, t: &Ty| {
                let item = vm.load(v + 8 * i, 8).map_err(stop)?;
                literal(vm, checked, t, item, at, depth + 1)
            };
            if !rec.variants.is_empty() {
                let tag = vm.load(v + 8, 8).map_err(stop)? as usize;
                let holds = &rec.variants.get(tag).ok_or("bad value")?.1;
                let items = holds.iter().enumerate().map(|(i, t)| part(i as i64 + 2, t)).collect::<Result<Vec<_>, _>>()?;
                let mut e = Expr::new(ExprKind::Variant(tag, items), at.0, at.1);
                e.ty = ty.clone();
                return Ok(e);
            }
            if rec.is_tuple() {
                let items = rec.fields.iter().enumerate().map(|(i, f)| part(i as i64 + 1, &f.1)).collect::<Result<Vec<_>, _>>()?;
                let mut e = Expr::new(ExprKind::Tuple(items), at.0, at.1);
                e.ty = ty.clone();
                return Ok(e);
            }
            let mut fields = Vec::new();
            for (i, (name, t)) in rec.fields.iter().enumerate() {
                let item = vm.load(v + 8 * (i as i64 + 1), 8).map_err(stop)?;
                fields.push((name.clone(), literal(vm, checked, t, item, at, depth + 1)?));
            }
            ExprKind::Record(rec.name.clone(), fields)
        }
        Ty::Fn(..) => return Err("a function cannot be built while compiling".into()),
        _ => return Err("it gives no value".into()),
    };
    let mut e = Expr::new(kind, at.0, at.1);
    e.ty = ty.clone();
    Ok(e)
}

type Visit<'a> = dyn FnMut(&mut Expr) -> Result<(), Error> + 'a;

fn for_each_expr(prog: &mut Program, f: &mut Visit) -> Result<(), Error> {
    for s in &mut prog.main {
        for_each_in_stmt(s, f)?;
    }
    for func in &mut prog.funcs {
        for s in &mut func.body {
            for_each_in_stmt(s, f)?;
        }
    }
    Ok(())
}

fn for_each_in_stmt(s: &mut Stmt, f: &mut Visit) -> Result<(), Error> {
    match s {
        Stmt::Let { value, .. } => for_each_in_expr(value, f),
        Stmt::Assign { target, value, .. } => {
            for_each_in_expr(target, f)?;
            for_each_in_expr(value, f)
        }
        Stmt::Expr(e) | Stmt::Return(Some(e), _) => for_each_in_expr(e, f),
        Stmt::While { cond, body } => {
            for_each_in_expr(cond, f)?;
            body.iter_mut().try_for_each(|s| for_each_in_stmt(s, f))
        }
        Stmt::For { iter, body, .. } => {
            for_each_in_iter(iter, f)?;
            body.iter_mut().try_for_each(|s| for_each_in_stmt(s, f))
        }
        Stmt::With { opener, fail, body, .. } => {
            for_each_in_expr(opener, f)?;
            if let Some(fail) = fail {
                fail.iter_mut().try_for_each(|s| for_each_in_stmt(s, f))?;
            }
            body.iter_mut().try_for_each(|s| for_each_in_stmt(s, f))
        }
        Stmt::Unpack { targets, value, .. } => {
            targets.iter_mut().try_for_each(|t| for_each_in_expr(t, f))?;
            for_each_in_expr(value, f)
        }
        Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => Ok(()),
    }
}

fn for_each_in_iter(i: &mut Iter, f: &mut Visit) -> Result<(), Error> {
    match i {
        Iter::Range(a, b) => {
            for_each_in_expr(a, f)?;
            for_each_in_expr(b, f)
        }
        Iter::List(a) => for_each_in_expr(a, f),
    }
}

/// Visits `e` first, then what is inside it.
fn for_each_in_expr(e: &mut Expr, f: &mut Visit) -> Result<(), Error> {
    f(e)?;
    let block = |b: &mut Vec<Stmt>, f: &mut Visit| b.iter_mut().try_for_each(|s| for_each_in_stmt(s, f));
    match &mut e.kind {
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Expr(x) = p {
                    for_each_in_expr(x, f)?;
                }
            }
        }
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::Comptime(a) => for_each_in_expr(a, f)?,
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            for_each_in_expr(a, f)?;
            for_each_in_expr(b, f)?;
        }
        ExprKind::Call(_, args) | ExprKind::List(args) | ExprKind::Tuple(args) | ExprKind::Variant(_, args) => {
            for a in args {
                for_each_in_expr(a, f)?;
            }
        }
        ExprKind::Try(a) => for_each_in_expr(a, f)?,
        ExprKind::Else(a, b) => {
            for_each_in_expr(a, f)?;
            for_each_in_expr(b, f)?;
        }
        ExprKind::Cases(v, cases, other) => {
            for_each_in_expr(v, f)?;
            for c in cases {
                block(&mut c.body, f)?;
            }
            if let Some(b) = other {
                block(b, f)?;
            }
        }
        ExprKind::Record(_, fields) => {
            for (_, a) in fields {
                for_each_in_expr(a, f)?;
            }
        }
        ExprKind::Map(entries) => {
            for (k, v) in entries {
                for_each_in_expr(k, f)?;
                for_each_in_expr(v, f)?;
            }
        }
        ExprKind::Invoke(callee, args) => {
            for_each_in_expr(callee, f)?;
            for a in args {
                for_each_in_expr(a, f)?;
            }
        }
        ExprKind::Method { args, .. } => {
            for a in args {
                for_each_in_expr(a, f)?;
            }
        }
        ExprKind::Rewind(b) | ExprKind::Lambda { body: b, .. } => block(b, f)?,
        ExprKind::If(c, a, b) => {
            for_each_in_expr(c, f)?;
            block(a, f)?;
            if let Some(b) = b {
                block(b, f)?;
            }
        }
        ExprKind::Match(v, arms, other) => {
            for_each_in_expr(v, f)?;
            for (_, b) in arms {
                block(b, f)?;
            }
            block(other, f)?;
        }
        ExprKind::Each { source, filter, body, .. } => {
            for_each_in_iter(source, f)?;
            if let Some(x) = filter {
                for_each_in_expr(x, f)?;
            }
            for_each_in_expr(body, f)?;
        }
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Var(_) => {}
    }
    Ok(())
}

/// What `shaders` writes for each loop.
#[derive(Clone, Copy, PartialEq)]
pub enum ShaderKind {
    Wgsl,
    /// A listing of the SPIR-V a Vulkan helper would run.
    Spirv,
}

/// WGSL (or a SPIR-V listing) for every `gpu each` in the program: line number and shader, or why it is CPU only.
pub fn shaders(source: &str, kind: ShaderKind) -> Result<Vec<(u32, Result<String, String>)>, Error> {
    let (mut prog, _) = front(source, Target::Vm)?;
    prog.funcs.retain(|f| !f.prelude);
    let mut out = Vec::new();
    for_each_expr(&mut prog, &mut |e| {
        let line = e.line;
        if let ExprKind::Each { var, source, body, filter, gpu: true } = &mut e.kind {
            let mut captured: Vec<(String, Ty)> = Vec::new();
            let name = var.clone();
            for_each_in_expr(body, &mut |x| {
                if let ExprKind::Var(v) = &x.kind
                    && *v != name
                    && !captured.iter().any(|c| c.0 == *v)
                {
                    captured.push((v.clone(), x.ty.clone()));
                }
                Ok(())
            })?;
            let elem = match source {
                Iter::List(l) => match &l.ty {
                    Ty::List(t) => Some((**t).clone()),
                    _ => None,
                },
                Iter::Range(..) => Some(Ty::Int),
            };
            let from_list = matches!(source, Iter::List(_));
            let code = if filter.is_some() {
                Err("it has a 'where' filter, and filters are not done on the GPU".to_string())
            } else if kind == ShaderKind::Spirv {
                crate::msl::kernel_ops(body, &name, elem.as_ref(), from_list, &captured).and_then(|k| crate::spirv::shader(&k)).map(|s| s.listing)
            } else {
                crate::msl::wgsl(body, &name, elem.as_ref(), &captured)
            };
            out.push((line, code));
        }
        Ok(())
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Reader;

    /// A mistake in a runtime function that no test program uses would otherwise stay unseen.
    #[test]
    fn the_prelude_read_piece_by_piece_is_the_prelude() {
        for target in NATIVE.into_iter().chain([Target::Vm, Target::Wasm]) {
            for loops in ["loops-on-one-core", "loops-on-cores"] {
                let mut tags = target.system_tags().to_vec();
                tags.push(loops);
                let (mut whole, mut pieces) = (Program::default(), Program::default());
                parse(PRELUDE, &mut whole, true, &tags).unwrap();
                library(PRELUDE, &mut pieces, &tags).unwrap();
                assert!(whole.funcs.len() > 200 && whole.records.is_empty() && whole.main.is_empty() && whole.module_consts.is_empty());
                assert_eq!(format!("{:?}", whole.externs), format!("{:?}", pieces.externs));
                assert_eq!(whole.funcs.len(), pieces.funcs.len());

                let checked = check(&mut pieces).unwrap();
                let mut reader = Reader::new(&pieces.externs, &checked);
                let all = check(&mut whole).unwrap();
                for (f, unread) in whole.funcs.iter().zip(&pieces.funcs) {
                    let read = reader.read(unread, unread.unread.unwrap()).unwrap();
                    assert!(f.generics.is_empty() && (f.line, &f.name) == (read.line, &read.name));
                    assert_eq!(format!("{:?}", all.sigs[&f.name].params), format!("{:?}", checked.sigs[&f.name].params));
                    assert_eq!(places(format!("{f:?}")), places(format!("{read:?}")), "{} for {}", f.name, target.name());
                }
            }
        }
    }

    /// Without the columns, which are others for a function inside an `os` block.
    fn places(tree: String) -> String {
        tree.split("col: ").map(|s| s.trim_start_matches(|c: char| c.is_ascii_digit())).collect()
    }
}
