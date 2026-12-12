//! What `export fn` becomes: names, the Python-facing wrappers, and the file to write.

use crate::Error;
use crate::ast::*;
use crate::check::Checked;
use crate::compile::Target;
use std::fmt::Write;
use std::path::Path;

pub struct Export {
    pub name: String,
    pub py_name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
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
    if target == Target::WindowsX64 { format!("{name}.pyd") } else { format!("{name}.abi3.so") }
}

/// Types that cross into Python.
fn supported(t: &Ty) -> bool {
    matches!(t, Ty::Int | Ty::Float | Ty::Bool)
}

pub fn exports(prog: &Program, checked: &Checked) -> Result<Vec<Export>, Error> {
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
        if let Some(t) = sig.params.iter().find(|t| !supported(t)) {
            return fail(format!("'{}' cannot take {} from Python yet", f.name, shown(t)));
        }
        if sig.ret != Ty::Unit && !supported(&sig.ret) {
            return fail(format!("'{}' cannot give {} to Python yet", f.name, shown(&sig.ret)));
        }
        out.push(Export { name: f.name.clone(), py_name, params: sig.params.clone(), ret: sig.ret.clone() });
    }
    if out.is_empty() {
        return Err(Error::new(1, 1, "no 'export fn' to give Python".into()));
    }
    Ok(out)
}

/// BackTape source for the method table and one wrapper per export. The wrappers are runtime code,
/// so they may call anything, and are compiled like the rest of the runtime.
pub fn glue(name: &str, exports: &[Export]) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "fn __py_module_name() -> int {{ addr(\"{name}\") + 16 }}");
    let _ = writeln!(s, "fn __py_methods() -> int {{\n    table := __os_alloc({})", 32 * (exports.len() + 1));
    for (i, e) in exports.iter().enumerate() {
        let _ = writeln!(s, "    __py_method(table, {i}, addr(\"{}\") + 16, __funcptr(\"__py_w{i}\"))", e.py_name);
    }
    s.push_str("    table\n}\n");
    for (i, e) in exports.iter().enumerate() {
        let n = e.params.len();
        let _ = writeln!(s, "fn __py_w{i}(self: int, argv: int, nargs: int) -> int {{");
        let _ = writeln!(s, "    if nargs != {n} {{ return __py_count(\"{}\", {n}, nargs) }}", e.py_name);
        s.push_str("    __enter()\n");
        for (k, t) in e.params.iter().enumerate() {
            let convert = match t {
                Ty::Float => "__py_float",
                Ty::Bool => "__py_bool",
                _ => "__py_int",
            };
            let _ = writeln!(s, "    a{k} := {convert}(peek64(argv + {}))", 8 * k);
            s.push_str("    if __Py_occurred() != 0 {\n        __leave()\n        return 0\n    }\n");
        }
        let args: Vec<String> = (0..n).map(|k| format!("a{k}")).collect();
        let call = format!("{}({})", e.name, args.join(", "));
        let result = match &e.ret {
            Ty::Unit => {
                let _ = writeln!(s, "    {call}");
                "__py_none()".to_string()
            }
            Ty::Float => {
                let _ = writeln!(s, "    r := {call}");
                "__Py_from_float(r)".into()
            }
            Ty::Bool => {
                let _ = writeln!(s, "    r := {call}");
                "__py_from_bool(r)".into()
            }
            _ => {
                let _ = writeln!(s, "    r := {call}");
                "__Py_from_int(r)".into()
            }
        };
        let _ = writeln!(s, "    __flush()\n    out := {result}\n    __leave()\n    out\n}}");
    }
    s
}
