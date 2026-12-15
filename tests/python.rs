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

/// Builds the fixtures for `target` (this computer's when `None`) and runs every check group with
/// `launcher` in front of the Python command.
fn check_modules(name: &str, python: &str, target: Option<&str>, launcher: &[&str]) {
    let dir = scratch(name);
    for file in ["fast.bt", "boom.bt", "other.bt", "extra.bt", "check.py"] {
        std::fs::copy(fixtures().join(file), dir.join(file)).unwrap();
    }
    let mut build = vec!["build", "", "--python"];
    if let Some(target) = target {
        build.extend(["--target", target]);
    }
    for file in ["fast.bt", "boom.bt", "other.bt"] {
        build[1] = file;
        ok(run(&dir, BT, &build));
    }
    let mut command: Vec<&str> = launcher.to_vec();
    command.extend([python, "check.py", "basics", "errors", "top_level_crash", "data", "two_modules"]);
    ok(run(&dir, command[0], &command[1..]));

    let module = if target == Some("windows-x64") || cfg!(windows) && target.is_none() { "fast.pyd" } else { "fast.abi3.so" };
    let source = std::fs::read_to_string(dir.join("fast.bt")).unwrap();
    assert_eq!(ok(run(&dir, BT, &["decompile", module])), source);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn modules_work() {
    let Some(python) = python() else { return };
    check_modules("modules", &python, None, &[]);
}

/// On a Mac, the Intel build runs under Rosetta when this Python has an Intel half.
#[test]
fn modules_work_on_intel_macs() {
    let Some(python) = python() else { return };
    if !cfg!(target_os = "macos") {
        return;
    }
    let probe = ["-x86_64", python.as_str(), "-c", "import platform, sys; sys.exit(platform.machine() != 'x86_64')"];
    // Not every Python has an Intel half (the one CI installs on Apple silicon does not); the Intel
    // runner builds and runs the same checks natively.
    if !Command::new("arch").args(probe).status().is_ok_and(|s| s.success()) {
        eprintln!("skipped: this Python cannot run as x86_64");
        return;
    }
    check_modules("intel", &python, Some("macos-x64"), &["arch", "-x86_64"]);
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
        ("nested.bt", "export fn n(xs: [[str]]) -> int { len(xs) }\n", "cannot take"),
        ("gives.bt", "export fn s() -> [[int]] { [[1]] }\n", "cannot give"),
        ("missing.bt", "export fn f(x: int?) -> int { x ?? 0 }\n", "cannot take int?"),
        ("maybe.bt", "export fn f() -> [[int]]? { none }\n", "cannot give"),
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

/// `help()` shows the signature and the comment above each function; `T?` comes back as the
/// value or None; lists of bool and lists of mixed numbers cross over.
#[test]
fn modules_describe_themselves_and_give_optionals() {
    let Some(python) = python() else { return };
    let dir = scratch("docs");
    std::fs::copy(fixtures().join("docs.bt"), dir.join("docs.bt")).unwrap();
    ok(run(&dir, BT, &["build", "docs.bt", "--python"]));
    let script = r#"
import docs, inspect
assert docs.__doc__.startswith("Small tools for lists of numbers."), docs.__doc__
assert "Mind the order" in docs.add.__doc__ and "add(a: int, b: int) -> int" in docs.add.__doc__
assert str(inspect.signature(docs.add)) == "(a, b, /)"
assert docs.first_over([1, 5, 9], 4) == 5 and docs.first_over([1], 4) is None
assert docs.word(1) == "one" and docs.word(2) is None
assert docs.flags(1) == [True, False] and docs.flags(0) is None
assert docs.half(3.0) == 1.5 and docs.half(-1.0) is None
assert docs.total([1.5, 2, 3]) == 6.5 and docs.total([]) == 0.0
assert docs.evens(5) == [True, False, True, False, True]
assert docs.count([True, False, True, True] * 100) == 300
for bad, kind in ((lambda: docs.total([1.0, "x"]), TypeError), (lambda: docs.count([True, 1]), TypeError), (lambda: docs.first_over([1, "x"], 2), TypeError)):
    try:
        bad()
    except kind:
        pass
    else:
        raise AssertionError("no error")
"#;
    ok(run(&dir, &python, &["-c", script]));
    std::fs::remove_dir_all(&dir).unwrap();
}
