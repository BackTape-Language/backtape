//! Builds C libraries with `bt` and calls them from Python's ctypes and from C.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-lib-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["demo.bt", "call.py", "call.c"] {
        std::fs::copy(fixtures().join(file), dir.join(file)).unwrap();
    }
    dir
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("{program}: {e}"))
}

fn ok(output: Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr);
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{} {out}{err}", output.status);
    out
}

fn works(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).output().is_ok_and(|o| o.status.success())
}

fn python() -> Option<String> {
    let default = if cfg!(windows) { "python" } else { "python3" };
    let name = std::env::var("BT_PYTHON").unwrap_or_else(|_| default.into());
    if works(&name, &["--version"]) {
        return Some(name);
    }
    assert!(std::env::var_os("BT_REQUIRE_PYTHON").is_none(), "no Python called {name}");
    None
}

/// How many promises not to write the header beside `dir`'s library makes.
fn consts(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("demo.h")).unwrap().matches("const ").count()
}

const LIBRARY: &str = if cfg!(windows) {
    "demo.dll"
} else if cfg!(target_os = "macos") {
    "libdemo.dylib"
} else {
    "libdemo.so"
};

/// Calls the library in `dir` from Python and, where there is a C compiler, from C.
fn call(dir: &Path) {
    let library = dir.join(LIBRARY).display().to_string();
    if let Some(python) = python() {
        let out = ok(run(dir, &python, &["call.py", &library, "demo"]));
        assert_eq!(out.trim(), "hello from BackTape");
    }
    // Windows on arm64 machines come with an x86-64 MinGW `gcc`, which cannot read an arm64 DLL.
    let arm_windows = cfg!(all(windows, target_arch = "aarch64"));
    let compilers: &[&str] = if arm_windows { &["clang"] } else { &["cc", "gcc", "clang"] };
    let cc = compilers.iter().copied().find(|c| works(c, &["--version"]));
    let Some(cc) = cc else {
        assert!(std::env::var_os("BT_REQUIRE_CC").is_none(), "no C compiler");
        return;
    };
    let mut args = vec!["call.c", "-o", if cfg!(windows) { "call.exe" } else { "call" }];
    if arm_windows {
        // Clang links through an import library, made from the `.def` written beside the DLL.
        ok(run(dir, "llvm-dlltool", &["-m", "arm64", "-d", "demo.def", "-l", "demo.lib"]));
        args.extend(["--target=aarch64-pc-windows-msvc", "demo.lib"]);
    } else if cfg!(windows) {
        // A DLL is linked against directly.
        args.push(LIBRARY);
    } else {
        args.extend(["-L.", "-ldemo"]);
        args.push("-Wl,-rpath,.");
    }
    ok(run(dir, cc, &args));
    let program = if cfg!(windows) { "call.exe" } else { "call" };
    assert_eq!(ok(run(dir, &dir.join(program).display().to_string(), &[])).trim(), "ok");
}

#[test]
fn a_library_can_be_called() {
    let dir = scratch("call");
    ok(run(&dir, BT, &["build", "demo.bt", "--lib"]));
    let bytes = std::fs::read(dir.join(LIBRARY)).unwrap();
    assert!(!bytes.windows(14).any(|w| w == b"SECRET-COMMENT"), "the source is not inside");
    let header = std::fs::read_to_string(dir.join("demo.h")).unwrap();
    for line in ["int64_t add(int64_t a, int64_t b);", "double half(double x);", "int64_t total(const int64_t *xs, int64_t xs_len);", "void double_all(int64_t *xs, int64_t xs_len);", "int64_t *squares(int64_t n, int64_t *out_len);", "bool place(const int64_t *xs, int64_t xs_len, int64_t x, int64_t *out);", "bool root(double x, double *out);", "bool positive(int64_t x, bool *out);", "char *nick(const char *s);", "double *steps(int64_t n, int64_t *out_len);"] {
        assert!(header.contains(line), "{line} in\n{header}");
    }
    call(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_mirrored_library_gives_back_its_source() {
    let dir = scratch("mirror");
    ok(run(&dir, BT, &["build", "demo.bt", "--lib", "--mirror"]));
    let source = std::fs::read_to_string(dir.join("demo.bt")).unwrap();
    assert_eq!(ok(run(&dir, BT, &["decompile", LIBRARY])), source);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_target_builds_a_library() {
    let dir = scratch("targets");
    for (target, file) in [("macos-arm64", "libdemo.dylib"), ("macos-x64", "libdemo.dylib"), ("linux-x64", "libdemo.so"), ("linux-arm64", "libdemo.so"), ("windows-x64", "demo.dll"), ("windows-arm64", "demo.dll")].into_iter().filter(|t| t.0 != "windows-arm64" || cfg!(any(feature = "windows-arm64", all(windows, target_arch = "aarch64")))) {
        ok(run(&dir, BT, &["build", "demo.bt", "--lib", "--target", target]));
        assert!(std::fs::metadata(dir.join(file)).unwrap().len() > 1000, "{target}");
        // And translates, every instruction of it, into something that builds again.
        let translated = run(&dir, BT, &["decompile", file]);
        assert_eq!(String::from_utf8_lossy(&translated.stderr), "", "{target}");
        std::fs::write(dir.join("back.bt"), ok(translated)).unwrap();
        // Leaving the source out is what keeps a library small. A Mac's pages hide the difference.
        let plain = std::fs::metadata(dir.join(file)).unwrap().len();
        ok(run(&dir, BT, &["build", "demo.bt", "--lib", "--mirror", "--target", target]));
        let mirrored = std::fs::metadata(dir.join(file)).unwrap().len();
        assert!(plain < mirrored || target.starts_with("macos") && plain == mirrored, "{target}: {plain} {mirrored}");
        assert!(plain < 64 << 10, "{target}: {plain}");
        ok(run(&dir, BT, &["build", "back.bt", "--lib", "--target", target, "-o", file]));
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn library_mistakes_are_explained() {
    let dir = scratch("mistakes");
    for (source, message) in [
        ("fn f() -> int { 1 }\n", "no 'export fn'"),
        ("export fn f(xs: [str]) { }\n", "cannot take [str]"),
        ("export fn f() -> {str: int} { m: {str: int} := {}\nm }\n", "cannot give"),
        ("export fn f(x: int?) { }\n", "cannot take int? from C"),
        ("export fn f() -> [str]? { none }\n", "cannot give [str]? to C"),
        ("export fn f() -> int { 1 }\nprint! 2\n", "a library only defines things"),
        ("export fn demo_error() -> int { 1 }\n", "'demo_error' is taken"),
        ("export fn int() -> int { 1 }\n", "int"),
        ("export fn double() -> int { 1 }\n", "is a word in C"),
        // On Linux these names are shared by the whole process.
        ("export fn free(p: int) { }\n", "the C library already"),
        ("export fn write!(p: int) { }\n", "the C library already"),
    ] {
        std::fs::write(dir.join("demo.bt"), source).unwrap();
        let out = run(&dir, BT, &["build", "demo.bt", "--lib"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(message), "{source}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_library_without_its_source_translates_into_one_that_answers_the_same() {
    let dir = scratch("translate");
    ok(run(&dir, BT, &["build", "demo.bt", "--lib"]));
    let promised = consts(&dir);
    let text = ok(run(&dir, BT, &["decompile", LIBRARY]));
    assert!(!text.contains("SECRET-COMMENT"));
    std::fs::write(dir.join("back.bt"), text).unwrap();
    std::fs::remove_file(dir.join(LIBRARY)).unwrap();
    std::fs::remove_file(dir.join("demo.h")).unwrap();
    ok(run(&dir, BT, &["build", "back.bt", "--lib", "-o", LIBRARY]));
    assert_eq!(consts(&dir), promised);
    call(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_library_named_with_its_prefix_does_not_get_it_twice() {
    let dir = std::env::temp_dir().join(format!("bt-test-{}-prefix", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.bt"), "export fn one() -> int { 1 }\n").unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_bt"))
        .args(["build", "m.bt", "--lib", "--target", "linux-x64", "-o", "libdemo"])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(status.success() && dir.join("libdemo.so").exists() && dir.join("demo.h").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// C has no second parameter of the same name, so the ones the header adds step aside.
#[test]
fn a_header_gives_every_value_its_own_name() {
    let dir = scratch("names");
    std::fs::write(dir.join("demo.bt"), "export fn f(out: int, out_len: int) -> [int] { [out, out_len] }\nexport fn g(out: int) -> int? { out }\nexport fn h(xs: [int], xs_len: int) -> int { xs_len + len(xs) }\nexport fn k(p1: int, double: int) -> int { p1 + double }\nexport fn m(int64_t: int) -> int? { int64_t }\n").unwrap();
    ok(run(&dir, BT, &["build", "demo.bt", "--lib"]));
    let header = std::fs::read_to_string(dir.join("demo.h")).unwrap();
    for line in ["int64_t *f(int64_t out, int64_t out_len, int64_t *out_len_);", "bool g(int64_t out, int64_t *out_);", "int64_t h(const int64_t *xs, int64_t xs_len_, int64_t xs_len);", "int64_t k(int64_t p1, int64_t p1_);", "bool m(int64_t p0, int64_t *out);"] {
        assert!(header.contains(line), "{line} in\n{header}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_word_of_c_or_cpp_is_no_name_in_the_header() {
    let dir = scratch("words");
    std::fs::write(dir.join("int64_t.bt"), "export fn f(_Bool: int, typename: int) -> int? { _Bool + typename }\nexport fn xor(a: int, b: int) -> int { a ^ b }\n").unwrap();
    ok(run(&dir, BT, &["build", "int64_t.bt", "--lib"]));
    let header = std::fs::read_to_string(dir.join("int64_t.h")).unwrap();
    for line in ["bool f(int64_t p0, int64_t p1, int64_t *out);", "const char *int64_t_error(void);", "int64_t xor(int64_t a, int64_t b);"] {
        assert!(header.contains(line), "{line} in\n{header}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Parameters 1 and 33 of a function are told apart when looking for what it writes.
#[test]
fn only_the_array_that_is_written_loses_its_const() {
    let dir = scratch("many");
    let params: String = (1..32).map(|i| format!("p{i}: int, ")).collect();
    let zeros = "0, ".repeat(31);
    std::fs::write(dir.join("many.bt"), format!("fn inner(a: [int], {params}b: [int]) {{ a[0] = b[0] }}\nexport fn outer(a: [int], b: [int]) {{ inner(a, {zeros}b) }}\n")).unwrap();
    ok(run(&dir, BT, &["build", "many.bt", "--lib"]));
    let header = std::fs::read_to_string(dir.join("many.h")).unwrap();
    let line = "void outer(int64_t *a, int64_t a_len, const int64_t *b, int64_t b_len);";
    assert!(header.contains(line), "{line} in\n{header}");
    std::fs::remove_dir_all(&dir).unwrap();
}
