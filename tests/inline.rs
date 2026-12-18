//! `rust!`, `c!` and `cpp!` blocks, and `bt translate --exe`. The C and C++ parts are skipped
//! without `clang`, unless `BT_REQUIRE_CLANG` is set.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn clang() -> bool {
    let there = Command::new("clang").arg("--version").output().is_ok();
    assert!(there || std::env::var_os("BT_REQUIRE_CLANG").is_none(), "clang is required and missing");
    if !there {
        eprintln!("skipped: no clang");
    }
    there
}

/// A folder to work in, and a bt home with the features this build made.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-inline-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (feature, built) in [("rust", env!("CARGO_BIN_EXE_bt-feature-rust")), ("cpp", env!("CARGO_BIN_EXE_bt-feature-cpp"))] {
        let to = dir.join("home/features").join(env!("CARGO_PKG_VERSION")).join(feature);
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(built, to.join(format!("bt-feature-{feature}{}", std::env::consts::EXE_SUFFIX))).unwrap();
    }
    dir
}

fn bt(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bt")).args(args).current_dir(dir).env("BT_HOME", dir.join("home")).output().unwrap()
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
    std::fs::write(dir.join(name), text).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const RUST: &str = "rust! {\n    // No `pub` needed inside a block.\n    fn double(x: i64) -> i64 { x * 2 }\n}\n";

#[test]
fn rust_blocks_run_build_and_rebuild_without_the_feature() {
    let dir = scratch("rust");
    write(&dir, "a.bt", &format!("print! double(21)\n{RUST}"));
    let o = bt(&dir, &["run", "a.bt"]);
    assert_eq!(text(&o.stdout), "42\n", "{}", text(&o.stderr));
    let o = bt(&dir, &["build", "a.bt", "-o", "a.exe"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let o = bt(&dir, &["decompile", "a.exe", "-o", "back.bt"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    std::fs::remove_dir_all(dir.join("home")).unwrap();
    let o = bt(&dir, &["run", "back.bt"]);
    assert_eq!(text(&o.stdout), "42\n", "{}", text(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn c_and_cpp_blocks_run_beside_rust_and_in_imported_files() {
    if !clang() {
        return;
    }
    let dir = scratch("all");
    write(&dir, "lib/util.bt", "c! {\n    int square(int a) { return a * a; }\n}\n");
    write(
        &dir,
        "a.bt",
        &format!("import \"lib/util\"\nprint! double(util.square(3))\nprint! shout(\"hi\")\n{RUST}cpp! {{\n    #include <string>\n    std::string shout(std::string s) {{ return s + \"!\"; }}\n}}\n"),
    );
    let o = bt(&dir, &["run", "a.bt"]);
    assert_eq!(text(&o.stdout), "18\nhi!\n", "{}", text(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Each program, and what bt must say, with the line in the `.bt` file.
const WRONG: [(&str, &str, bool); 6] = [
    ("x := 1\n\nrust! {\n    fn f(x: Box<dyn Fn()>) {}\n}\n", "a.bt:4: error: in inline Rust: dyn Trait is not supported", false),
    ("x := 1\nc! {\n    int f(int a) {\n        return a +;\n    }\n}\n", "a.bt:4: error: in inline C: expected expression", true),
    ("c! {\n    int f(int a) { return 1 / a; }\n}\nprint! f(0)\n", "a.bt:2: division by zero", true),
    ("c! {\n    int main(void) { return 0; }\n}\n", "a.bt:1: error: an inline block cannot have a main", true),
    ("x := 1\nrust! {\n", "a.bt:2: error: this Rust block never closes", false),
    ("rust! {\n} print! 1\n", "a.bt:1: error: nothing can follow the closing brace of an inline block", false),
];

#[test]
fn faults_in_a_block_name_the_line_in_the_file() {
    let c = clang();
    let dir = scratch("wrong");
    for (source, want, needs_clang) in WRONG {
        if needs_clang && !c {
            continue;
        }
        write(&dir, "a.bt", source);
        let o = bt(&dir, &["run", "a.bt"]);
        assert!(!o.status.success() && text(&o.stderr).contains(want), "{source}wanted {want}\ngot {}", text(&o.stderr));
    }
    std::fs::remove_dir_all(dir.join("home")).unwrap();
    write(&dir, "a.bt", RUST);
    let o = bt(&dir, &["run", "a.bt"]);
    assert!(text(&o.stderr).contains("a.bt:1: error: inline Rust needs the rust feature: run bt feature add rust"), "{}", text(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn translate_exe_compiles_then_decompiles() {
    if !clang() {
        return;
    }
    let dir = scratch("exe");
    write(&dir, "s.c", "#include <stdio.h>\nint main(void) { long s = 0; for (int i = 0; i < 1000; i++) s += i; printf(\"%ld\\n\", s); return 0; }\n");
    let o = bt(&dir, &["translate", "--exe", "s.c", "-o", "out"]);
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(!o.status.success() && text(&o.stderr).contains("--exe works only on macOS on arm64"), "{}", text(&o.stderr));
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    }
    assert!(o.status.success(), "{}", text(&o.stderr));
    let o = bt(&dir, &["build", "out/s.bt", "-o", "s.exe"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let o = Command::new(dir.join("s.exe")).output().unwrap();
    assert_eq!(text(&o.stdout), "499500\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_block_includes_headers_beside_the_program_and_notices_when_they_change() {
    if !clang() {
        return;
    }
    let dir = scratch("headers");
    // Run from the parent folder, so the header must be found next to the file, not where bt runs.
    write(&dir, "prog/mine.h", "#define FACTOR 3\nint scale(int a);\n");
    write(&dir, "prog/sub/other.h", "#define ADD 100\n");
    write(&dir, "prog/a.bt", "print! scale(5)\nc! {\n    #include \"mine.h\"\n    #include \"sub/other.h\"\n    int scale(int a) { return a * FACTOR + ADD; }\n}\n");
    let run = || bt(&dir, &["run", "prog/a.bt"]);
    let o = run();
    assert_eq!(text(&o.stdout), "115\n", "{}", text(&o.stderr));
    // Nothing changed, so the second run is a cache hit: a mark left in the kept text survives it.
    let kept = || -> Vec<PathBuf> { std::fs::read_dir(dir.join("home/cache/inline")).unwrap().map(|e| e.unwrap().path()).collect() };
    let entry = kept().pop().expect("the first run kept its translation");
    assert_eq!(kept().len(), 1);
    let mut marked = std::fs::read_to_string(&entry).unwrap();
    marked.push_str("// from the cache\n");
    std::fs::write(&entry, &marked).unwrap();
    assert_eq!(text(&run().stdout), "115\n");
    assert_eq!(std::fs::read_to_string(&entry).unwrap(), marked, "an unchanged header was translated again");
    assert_eq!(kept().len(), 1);
    // A header edited in place must not be served from the cache.
    write(&dir, "prog/mine.h", "#define FACTOR 4\nint scale(int a);\n");
    assert_eq!(text(&run().stdout), "120\n");
    write(&dir, "prog/sub/other.h", "#define ADD 7\n");
    assert_eq!(text(&run().stdout), "27\n");
    // And one that is missing is named.
    std::fs::remove_file(dir.join("prog/mine.h")).unwrap();
    let o = run();
    assert!(!o.status.success() && text(&o.stderr).contains("mine.h"), "{}", text(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}
