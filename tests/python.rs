//! Builds Python modules with `bt` and imports them.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

/// A Python new enough to load an `abi3` module, or nothing. CI insists on one.
fn python() -> Option<String> {
    let default = if cfg!(windows) { "python" } else { "python3" };
    let name = std::env::var("BT_PYTHON").unwrap_or_else(|_| default.into());
    let new_enough = ["-c", "import sys; sys.exit(sys.version_info < (3, 11))"];
    if Command::new(&name).args(new_enough).status().is_ok_and(|s| s.success()) {
        return Some(name);
    }
    assert!(std::env::var_os("BT_REQUIRE_PYTHON").is_none(), "no Python 3.11 or newer called {name}");
    eprintln!("skipped: no Python 3.11 or newer");
    None
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/python")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-py-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("{program}: {e}"))
}

fn ok(output: Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{} {err}", output.status);
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn modules_work() {
    let Some(python) = python() else { return };
    let dir = scratch("modules");
    for file in ["fast.bt", "boom.bt", "check.py"] {
        std::fs::copy(fixtures().join(file), dir.join(file)).unwrap();
    }
    ok(run(&dir, BT, &["build", "fast.bt", "--python"]));
    ok(run(&dir, BT, &["build", "boom.bt", "--python"]));
    ok(run(&dir, &python, &["check.py", "basics", "errors", "top_level_crash", "data"]));

    let module = if cfg!(windows) { "fast.pyd" } else { "fast.abi3.so" };
    let source = std::fs::read_to_string(dir.join("fast.bt")).unwrap();
    assert_eq!(ok(run(&dir, BT, &["decompile", module])), source);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn module_mistakes_are_explained() {
    let dir = scratch("mistakes");
    let one = "export fn one() -> int { 1 }\n";
    let cases = [
        ("none.bt", "fn one() -> int { 1 }\n", "no 'export fn'"),
        ("math.bt", one, "built into Python"),
        ("two-words.bt", one, "cannot be a Python module name"),
        ("twice.bt", "export fn save() { }\nexport fn save!() { }\n", "would both be 'save'"),
        ("word.bt", "export fn lambda() -> int { 1 }\n", "Python keyword"),
        ("kind.bt", "type P { x: int }\nexport fn get(p: P) -> int { p.x }\n", "cannot take"),
        ("nested.bt", "export fn n(xs: [[int]]) -> int { len(xs) }\n", "cannot take"),
        ("gives.bt", "export fn s() -> [[int]] { [[1]] }\n", "cannot give"),
        ("bytes.bt", "export fn reserve(n: int) -> int { bytes(n) }\n", "cannot use bytes()"),
    ];
    for (file, text, message) in cases {
        std::fs::write(dir.join(file), text).unwrap();
        let out = run(&dir, BT, &["build", file, "--python"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(message), "{file}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
