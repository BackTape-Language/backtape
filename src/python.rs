//! What `export fn` becomes: names, the Python-facing wrappers, and the file to write.

use crate::Error;
use crate::ast::*;
use crate::check::{Checked, walk_expr};
use crate::compile::Target;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;

pub struct Export {
    /// What `help()` shows: the signature, then the comment lines above `export fn`.
    pub doc: String,
    /// `T` when the result is `T?`: it comes back as the value, or None.
    pub some: Option<Ty>,
    pub name: String,
    pub py_name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
    /// The list parameters that are written to (see `written_params`).
    pub writes: HashSet<usize>,
}

/// Modules Python carries inside itself: `import` finds these first, whatever we build.
const BUILT_IN: &[&str] = &["array", "builtins", "errno", "gc", "itertools", "marshal", "math", "sys", "time"];

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
    "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// The module is named after the file.
pub fn module_name(input: &Path) -> Result<String, String> {
    let name = input.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let word = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !word {
        return Err(format!("'{name}' cannot be a Python module name: use letters, digits and '_'"));
    }
    if BUILT_IN.contains(&name.as_str()) || KEYWORDS.contains(&name.as_str()) {
        return Err(format!("'{name}' is built into Python, so 'import {name}' would never find this file; rename it"));
    }
    Ok(name)
}

pub fn file_name(name: &str, target: Target) -> String {
    if target.windows() { format!("{name}.pyd") } else { format!("{name}.abi3.so") }
}

/// Types that cross into Python: text, numbers, flags, and flat lists of those.
fn supported(t: &Ty) -> bool {
    match t {
        Ty::Int | Ty::Float | Ty::Bool | Ty::Str => true,
        Ty::List(item) => matches!(**item, Ty::Int | Ty::Float | Ty::Bool | Ty::Str),
        _ => false,
    }
}

/// A parameter may also be rows of numbers, which a 2-D array becomes without copying.
fn takes(t: &Ty) -> bool {
    supported(t) || nested(t)
}

fn nested(t: &Ty) -> bool {
    matches!(t, Ty::List(row) if matches!(&**row, Ty::List(item) if matches!(**item, Ty::Int | Ty::Float)))
}

/// The type inside an optional one, `T` of `T?`, if it is one.
pub fn inner<'a>(t: &Ty, checked: &'a Checked) -> Option<&'a Ty> {
    match t {
        Ty::Rec(i) if checked.records[*i].is_optional() => checked.records[*i].variants.get(1).and_then(|v| v.1.first()),
        _ => None,
    }
}

/// The `//` lines directly above line `line` (1-based), without the slashes.
fn comment_above(source: &str, line: u32) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let mut at = (line as usize).saturating_sub(1);
    let mut text = Vec::new();
    while at > 0 {
        let Some(c) = lines[at - 1].trim().strip_prefix("//") else { break };
        text.push(c.strip_prefix(' ').unwrap_or(c).trim_end());
        at -= 1;
    }
    text.reverse();
    text.join("\n")
}

/// The comment at the very top of the file, which describes the module.
pub fn module_doc(source: &str) -> String {
    let lines: Vec<&str> = source.lines().skip_while(|l| l.starts_with("#!")).collect();
    let text: Vec<&str> =
        lines.iter().map_while(|l| l.trim().strip_prefix("//")).map(|c| c.strip_prefix(' ').unwrap_or(c).trim_end()).collect();
    // A translation's header is about how it was made, not about the module.
    if text.first().is_some_and(|l| l.starts_with("Translated from") || l.starts_with("Decompiled from")) {
        return String::new();
    }
    text.join("\n")
}

pub fn exports(prog: &Program, checked: &Checked, source: &str) -> Result<Vec<Export>, Error> {
    let mut out: Vec<Export> = Vec::new();
    for f in prog.funcs.iter().filter(|f| f.exported && !f.prelude) {
        let py_name = f.name.trim_end_matches('!').to_string();
        let fail = |msg: String| Err(Error::new(f.line, 1, msg));
        if KEYWORDS.contains(&py_name.as_str()) {
            return fail(format!("'{py_name}' is a Python keyword, so Python cannot call it"));
        }
        if let Some(other) = out.iter().find(|e| e.py_name == py_name) {
            return fail(format!("'{}' and '{}' would both be '{py_name}' in Python", other.name, f.name));
        }
        let sig = &checked.sigs[&f.name];
        let shown = |t: &Ty| crate::check::type_name(t, &checked.records);
        if let Some(t) = sig.params.iter().find(|t| !takes(t)) {
            return fail(format!("'{}' cannot take {} from Python yet", f.name, shown(t)));
        }
        // `T?` becomes the value, or None.
        let ret_ok = supported(&sig.ret) || inner(&sig.ret, checked).is_some_and(supported);
        if sig.ret != Ty::Unit && !ret_ok {
            return fail(format!("'{}' cannot give {} to Python yet", f.name, shown(&sig.ret)));
        }
        let names: Vec<&str> = f.params.iter().map(|p| p.0.as_str()).collect();
        let typed: Vec<String> = f.params.iter().zip(&sig.params).map(|((n, _), t)| format!("{n}: {}", shown(t))).collect();
        let gives = if sig.ret == Ty::Unit { String::new() } else { format!(" -> {}", shown(&sig.ret)) };
        let mut doc = format!("{py_name}($module{}{}, /)\n--\n\n{py_name}({}){gives}", if names.is_empty() { "" } else { ", " }, names.join(", "), typed.join(", "));
        let comment = comment_above(source, f.line);
        if !comment.is_empty() {
            doc.push_str("\n\n");
            doc.push_str(&comment);
        }
        out.push(Export {
            doc,
            some: inner(&sig.ret, checked).cloned(),
            name: f.name.clone(),
            py_name,
            params: sig.params.clone(),
            ret: sig.ret.clone(),
            writes: written_params(prog, &f.name),
        });
    }
    if out.is_empty() {
        return Err(Error::new(1, 1, "no 'export fn' to give Python".into()));
    }
    Ok(out)
}

/// The places of the list parameters of `func` that it may write. One is left out if every use only reads it: an index read, the
/// source of `for` or `each`, `len sum min max contains join copy filter`, or an argument to a function
/// that does not write that place. A row of a 2-D array shares its memory, so rows are
/// followed the same way, and anything that keeps one counts as a write. Python then lends read-only arrays without a writable
/// request. Recursion starts with none and the whole thing repeats until nothing changes.
pub fn written_params(prog: &Program, func: &str) -> HashSet<usize> {
    let funcs: Vec<&Func> = prog.funcs.iter().filter(|f| !f.prelude).collect();
    let mut written: HashMap<&str, HashSet<usize>> = funcs.iter().map(|f| (f.name.as_str(), HashSet::new())).collect();
    loop {
        let mut changed = false;
        for f in &funcs {
            let found = writes(f, &written);
            let known = written.get_mut(f.name.as_str()).expect("every function has a set");
            let before = known.len();
            known.extend(found);
            changed |= known.len() > before;
        }
        if !changed {
            return written.remove(func).unwrap_or_default();
        }
    }
}

fn writes(f: &Func, written: &HashMap<&str, HashSet<usize>>) -> HashSet<usize> {
    let lists: Vec<(usize, &str)> = f
        .params
        .iter()
        .enumerate()
        // A type parameter may stand for a list, so only plain values are left out.
        .filter(|(_, (_, t))| !matches!(t, TyExpr::Name(n, _) if matches!(n.as_str(), "int" | "float" | "bool" | "str")))
        .map(|(i, (n, _))| (i, n.as_str()))
        .collect();
    if lists.is_empty() {
        return HashSet::new();
    }
    // Nodes are told apart by address, so look at one copy of the body throughout.
    let body = Expr::new(ExprKind::Rewind(f.body.clone()), 1, 1);
    let safe: RefCell<HashSet<*const Expr>> = RefCell::default();
    let targets: RefCell<HashSet<*const Expr>> = RefCell::default();
    let bad: RefCell<HashSet<usize>> = RefCell::default();
    let mark = |e: &Expr| {
        safe.borrow_mut().insert(e as *const Expr);
    };
    walk_expr(
        &body,
        &mut |e| match &e.kind {
            // A row taken out of a list of lists is that list's memory too.
            ExprKind::Index(base, _) if matches!(e.ty, Ty::List(_)) && !safe.borrow().contains(&(e as *const Expr)) => {
                if let ExprKind::Var(n) = &base.kind
                    && let Some((i, _)) = lists.iter().find(|(_, p)| p == n)
                {
                    bad.borrow_mut().insert(*i);
                }
                mark(base);
            }
            ExprKind::Var(n) => {
                if let Some((i, _)) = lists.iter().find(|(_, p)| p == n)
                    && !safe.borrow().contains(&(e as *const Expr))
                {
                    bad.borrow_mut().insert(*i);
                }
            }
            ExprKind::Index(base, _) if !targets.borrow().contains(&(e as *const Expr)) => mark(base),
            ExprKind::Each { source: Iter::List(source), .. } if !nested(&source.ty) => mark(source),
            ExprKind::Call(name, args) => {
                // A copy of a list of lists still holds the same rows, and one of a record the same lists.
                let shallow = matches!(name.as_str(), "copy" | "filter") && args.first().is_some_and(|a| nested(&a.ty) || matches!(a.ty, Ty::Rec(_)));
                if matches!(name.as_str(), "len" | "sum" | "min" | "max" | "contains" | "join" | "copy" | "filter") && !shallow {
                    args.first().map(mark);
                } else if let Some(callee) = written.get(name.as_str()) {
                    for (i, a) in args.iter().enumerate() {
                        if !callee.contains(&i) {
                            mark(a);
                        }
                    }
                }
            }
            _ => {}
        },
        &mut |s| match s {
            Stmt::Assign { target, .. } => {
                targets.borrow_mut().insert(target as *const Expr);
            }
            Stmt::Unpack { targets: many, .. } => {
                targets.borrow_mut().extend(many.iter().map(|t| t as *const Expr));
            }
            Stmt::For { iter: Iter::List(source), .. } if !nested(&source.ty) => mark(source),
            _ => {}
        },
    );
    bad.into_inner()
}

/// Which of these types travel as a pointer to something BackTape allocates.
fn pointer(t: &Ty) -> bool {
    matches!(t, Ty::Str | Ty::List(_))
}

/// How many arrays one call may borrow at once, which is the most any export asks for.
fn most_views(exports: &[Export]) -> usize {
    exports.iter().map(|e| e.params.iter().filter(|t| buffer_kind(t).is_some()).count()).max().unwrap_or(0)
}

/// Lists of ints and floats, and lists of those, can come from an array: 0 for ints, 1 for floats.
fn buffer_kind(t: &Ty) -> Option<u8> {
    match t {
        Ty::List(item) if **item == Ty::Int => Some(0),
        Ty::List(item) if **item == Ty::Float => Some(1),
        Ty::List(row) if nested(t) => buffer_kind(row),
        _ => None,
    }
}

/// Text as a BackTape string literal.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' | '"' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list_kind(item: &Ty) -> u8 {
    match item {
        Ty::Float => 1,
        Ty::Bool => 2,
        Ty::Str => 3,
        _ => 0,
    }
}

/// BackTape source for the method table and, per export, three functions: the one Python calls
/// (takes the lock), one that turns arguments into BackTape values and the result into a Python
/// object, and one that runs the program's function on the module's own stack. They are runtime
/// code, so they may call anything.
pub fn glue(name: &str, exports: &[Export], stack: i64, module_doc: &str) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "fn __py_module_doc() -> int {{ {} }}", if module_doc.is_empty() { "0".to_string() } else { format!("addr({}) + 16", quoted(module_doc)) });
    let _ = writeln!(s, "fn __py_module_name() -> int {{ addr(\"{name}\") + 16 }}");
    let _ = writeln!(s, "fn __py_stack_size() -> int {{ {} }}", stack + (2 << 20));
    let _ = writeln!(s, "fn __py_views() -> int {{ {} }}", most_views(exports));
    let _ = writeln!(s, "fn __py_methods() -> int {{\n    table := __os_alloc({})", 32 * (exports.len() + 1));
    for (i, e) in exports.iter().enumerate() {
        let _ = writeln!(s, "    __py_method(table, {i}, addr(\"{}\") + 16, __funcptr(\"__py_w{i}\"), addr({}) + 16)", e.py_name, quoted(&e.doc));
    }
    s.push_str("    table\n}\n");
    for (i, e) in exports.iter().enumerate() {
        let n = e.params.len();
        let _ = writeln!(s, "fn __py_w{i}(self: int, argv: int, nargs: int) -> int {{");
        let _ = writeln!(s, "    if nargs != {n} {{ return __py_count(\"{}\", {n}, nargs) }}", e.py_name);
        s.push_str("    if not __py_lock() { return 0 }\n");
        let _ = writeln!(s, "    r := __py_outer(__funcptr(\"__py_c{i}\"), argv, 3)");
        s.push_str("    __py_unlock()\n    r\n}\n");

        // Arguments in, with the GIL held.
        let _ = writeln!(s, "fn __py_c{i}(argv: int) -> int {{\n    __enter()");
        let mut view = 0;
        for (k, t) in e.params.iter().enumerate() {
            let o = format!("peek64(argv + {})", 8 * k);
            let write = u32::from(e.writes.contains(&k));
            let convert = match t {
                Ty::Float => format!("__py_float({o})"),
                Ty::Bool => format!("__py_bool({o})"),
                Ty::Str => format!("__py_str({o})"),
                Ty::List(item) => match buffer_kind(t) {
                    Some(kind) => {
                        let f = match (kind, nested(t)) {
                            (0, false) => "__py_ints",
                            (_, false) => "__py_floats",
                            (0, true) => "__py_int_rows",
                            (_, true) => "__py_float_rows",
                        };
                        view += 1;
                        format!("{f}({o}, __py_view({}), {write})", view - 1)
                    }
                    None => format!("__py_{}({o})", if **item == Ty::Bool { "bools" } else { "strs" }),
                },
                _ => format!("__py_int({o})"),
            };
            let _ = writeln!(s, "    a{k} := {convert}");
            let failed = if pointer(t) { format!("a{k} == 0") } else { "__Py_occurred() != 0".into() };
            let _ = writeln!(s, "    if {failed} {{\n        __leave()\n        return 0\n    }}");
        }
        let _ = writeln!(s, "    block := __alloc({})", 8 * (n + 1));
        for (k, t) in e.params.iter().enumerate() {
            let word = match t {
                Ty::Float => format!("bits(a{k})"),
                Ty::Bool => format!("if a{k} {{ 1 }} else {{ 0 }}"),
                _ => format!("a{k}"),
            };
            let _ = writeln!(s, "    poke64(block + {}, {word})", 8 * k);
        }
        let _ = writeln!(s, "    failed := __py_body(__funcptr(\"__py_b{i}\"), block)");
        // Arrays that were copied in get what was written to them, however the call ended.
        if view > 0 {
            s.push_str("    __py_write_back()\n");
        }
        s.push_str("    if failed { return 0 }\n");
        let back = format!("peek64(block + {})", 8 * n);
        let convert = |t: &Ty, word: &str| match t {
            Ty::Unit => "__py_none()".to_string(),
            Ty::Float => format!("__Py_from_float(frombits({word}))"),
            Ty::Bool => format!("__py_from_bool({word} != 0)"),
            Ty::Str => format!("__py_from_str({word})"),
            Ty::List(item) => format!("__py_list({word}, {})", list_kind(item)),
            _ => format!("__Py_from_int({word})"),
        };
        let result = match &e.some {
            // An optional is a record: its tag, then the value if there is one.
            Some(t) => {
                let some = convert(t, "peek64(opt + 16)");
                let _ = writeln!(s, "    opt := {back}");
                format!("if peek64(opt + 8) == 0 {{ __py_none() }} else {{ {some} }}")
            }
            None => convert(&e.ret, &back),
        };
        let _ = writeln!(s, "    __py_set(7, {result})\n    __leave()\n    0\n}}");

        // The program's function, with the GIL released.
        let _ = writeln!(s, "fn __py_b{i}(block: int) -> int {{");
        for (k, t) in e.params.iter().enumerate() {
            let word = format!("peek64(block + {})", 8 * k);
            let value = match t {
                Ty::Float => format!("frombits({word})"),
                Ty::Bool => format!("{word} != 0"),
                Ty::Str => format!("__cast_str({word})"),
                Ty::List(_) if nested(t) => {
                    let kind = if buffer_kind(t) == Some(0) { "int" } else { "float" };
                    format!("__cast_{kind}_rows({word})")
                }
                Ty::List(item) => format!(
                    "__cast_{}({word})",
                    match **item {
                        Ty::Float => "floats",
                        Ty::Bool => "bools",
                        Ty::Str => "strs",
                        _ => "ints",
                    }
                ),
                _ => word,
            };
            let _ = writeln!(s, "    a{k} := {value}");
        }
        let args: Vec<String> = (0..n).map(|k| format!("a{k}")).collect();
        let call = format!("{}({})", e.name, args.join(", "));
        let at = 8 * n;
        match &e.ret {
            Ty::Unit => {
                let _ = writeln!(s, "    {call}");
            }
            Ty::Float => {
                let _ = writeln!(s, "    poke64(block + {at}, bits({call}))");
            }
            Ty::Bool => {
                let _ = writeln!(s, "    r := {call}\n    poke64(block + {at}, if r {{ 1 }} else {{ 0 }})");
            }
            Ty::Str | Ty::List(_) | Ty::Rec(_) => {
                let _ = writeln!(s, "    r := {call}\n    poke64(block + {at}, addr(r))");
            }
            _ => {
                let _ = writeln!(s, "    poke64(block + {at}, {call})");
            }
        }
        s.push_str("    0\n}\n");
    }
    s
}
