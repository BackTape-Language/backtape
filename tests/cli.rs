//! Runs the real `bt` on the programs in tests/programs, by every route that has to agree.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn programs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs")
}

/// An empty folder of this test's own.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("{program}: {e}"))
}

fn ok(output: Output) -> String {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn source(name: &str) -> String {
    programs().join(name).display().to_string()
}

#[test]
fn every_route_prints_the_same() {
    for name in ["hello", "tour", "features", "stress"] {
        let dir = scratch(name);
        let file = source(&format!("{name}.bt"));
        let expected = std::fs::read_to_string(programs().join(format!("{name}.out"))).unwrap();
        let exe = dir.join(if cfg!(windows) { "p.exe" } else { "p" });
        let exe = exe.display().to_string();

        assert_eq!(ok(run(&dir, BT, &["run", "--interpret", &file])), expected, "{name}: interpreted");
        assert_eq!(ok(run(&dir, BT, &["run", &file])), expected, "{name}: run");

        // With the source inside, decompiling gives it back exactly.
        ok(run(&dir, BT, &["build", &file, "-o", &exe]));
        assert_eq!(ok(run(&dir, &exe, &[])), expected, "{name}: compiled");
        assert_eq!(ok(run(&dir, BT, &["decompile", &exe])), std::fs::read_to_string(&file).unwrap(), "{name}");

        // Without it, the translation must behave the same.
        ok(run(&dir, BT, &["build", &file, "--strip", "-o", &exe]));
        ok(run(&dir, BT, &["decompile", &exe, "-o", "back.bt"]));
        assert_eq!(ok(run(&dir, BT, &["run", "back.bt"])), expected, "{name}: translated back");

        ok(run(&dir, BT, &["build", &file, "--strip", "-o", "p.btb"]));
        assert_eq!(ok(run(&dir, BT, &["p.btb"])), expected, "{name}: btb");
        ok(run(&dir, BT, &["decompile", "p.btb", "-o", "btb.bt"]));
        assert_eq!(ok(run(&dir, BT, &["run", "btb.bt"])), expected, "{name}: btb translated back");
        assert_eq!(ok(run(&dir, BT, &["run", "--interpret", "btb.bt"])), expected, "{name}: btb back, interpreted");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn every_target_builds_and_translates() {
    let dir = scratch("targets");
    let file = source("stress.bt");
    for target in ["macos-arm64", "macos-x64", "linux-x64", "linux-arm64", "windows-x64"] {
        ok(run(&dir, BT, &["build", &file, "--target", target, "--strip", "-o", target]));
        ok(run(&dir, BT, &["decompile", target, "-o", "back.bt"]));
        ok(run(&dir, BT, &["build", "back.bt", "--target", target, "-o", "again"]));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn crashes_say_what_and_where() {
    let dir = scratch("crashes");
    let cases = [
        ("crash.bt", std::fs::read_to_string(programs().join("crash.bt")).unwrap(), "crash.bt:4: index 3 is out of bounds (length 3)"),
        ("zero.bt", "x := 0\nprint! 1 / x\n".into(), "zero.bt:2: division by zero"),
        ("deep.bt", "fn f(n: int) -> int { 1 + f(n) }\nprint! f(1)\n".into(), "recursion is too deep"),
    ];
    for (name, text, message) in cases {
        std::fs::write(dir.join(name), text).unwrap();
        for args in [&["run", name][..], &["run", "--interpret", name]] {
            let out = run(&dir, BT, args);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{name}: {err}");
            assert!(err.contains(message), "{name}: {err}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn mistakes_point_at_the_line() {
    let dir = scratch("mistakes");
    std::fs::write(dir.join("bad.bt"), "x := 1\nx = \"one\"\n").unwrap();
    let out = run(&dir, BT, &["check", "bad.bt"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("bad.bt:2:") && err.contains('^'), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn one_script_runs_here() {
    let dir = scratch("script");
    ok(run(&dir, BT, &["build", &source("hello.bt"), "--polyglot", "-o", "hello.cmd"]));
    let out = Command::new("sh").arg("hello.cmd").current_dir(&dir).env("XDG_CACHE_HOME", &dir).output().unwrap();
    assert_eq!(ok(out), "hello from one file\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A C program is either translated faithfully or turned down; never translated wrong.
#[cfg(target_os = "macos")]
#[test]
fn foreign_programs_are_exact_or_refused() {
    let dir = scratch("foreign");
    let c = r#"
#include <unistd.h>
static void put(long v) { char b[32]; int i = 31; unsigned long u = v < 0 ? -(unsigned long)v : v;
    b[i--] = '\n'; do { b[i--] = '0' + u % 10; u /= 10; } while (u); if (v < 0) b[i--] = '-'; write(1, b + i + 1, 31 - i); }
__attribute__((noinline)) int add32(int a, int b) { return a + b; }
__attribute__((noinline)) long steps(long a, long b) { long n = 0; while ((a -= b) >= 0) n++; return n; }
__attribute__((noinline)) int sign(int a) { return a == 0 ? 0 : a < 0 ? -1 : 1; }
int main(void) {
    volatile int big = 2000000000; volatile long m = 100, d = 7;
    put((unsigned)add32(big, big)); put(add32(big, big)); put(steps(m, d)); put(sign(add32(big, big))); put(sign(add32(-big, -big)));
    for (volatile int i = 0; i < 5; i++) put(i * i - 7);
    return 7;
}
"#;
    let hello = "#include <unistd.h>\nint main(void) { write(1, \"from C\\n\", 7); return 3; }\n";
    let mut translated = 0;
    for (code, required) in [(hello, true), (c, false)] {
        std::fs::write(dir.join("f.c"), code).unwrap();
        for (arch, level) in [("arm64", "-O0"), ("arm64", "-O2"), ("x86_64", "-O0"), ("x86_64", "-O2")] {
            ok(run(&dir, "cc", &["-arch", arch, level, "-fwrapv", "-fno-stack-protector", "f.c", "-o", "f"]));
            let out = run(&dir, BT, &["decompile", "f", "-o", "f.bt"]);
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(!required, "{arch} {level}: {err}");
                assert!(err.contains("cannot translate") || err.contains("no BackTape translation"), "{err}");
                eprintln!("{arch} {level}: {err}");
                continue;
            }
            let target = if arch == "arm64" { "macos-arm64" } else { "macos-x64" };
            ok(run(&dir, BT, &["build", "f.bt", "--target", target, "-o", "again"]));
            // Rosetta runs the x86-64 ones; skip them where it is missing.
            let Ok(original) = Command::new(dir.join("f")).output() else { continue };
            let again = run(&dir, &dir.join("again").display().to_string(), &[]);
            assert_eq!(String::from_utf8_lossy(&again.stdout), String::from_utf8_lossy(&original.stdout), "{arch} {level}");
            assert_eq!(again.status.code(), original.status.code(), "{arch} {level}");
            translated += 1;
        }
    }
    assert!(translated > 0);
    std::fs::remove_dir_all(&dir).unwrap();
}
