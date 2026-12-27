//! Files, `with`, and standard error: the checker's rules and what programs do at run time.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-io-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `program` by the real `bt`, in a folder of its own, with `flags` before the file name.
fn go(name: &str, program: &str, flags: &[&str], stdin: &str) -> Output {
    let dir = scratch(name);
    std::fs::write(dir.join("p.bt"), program).unwrap();
    let mut child = Command::new(BT)
        .arg("run")
        .args(flags)
        .arg("p.bt")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The program is refused by `bt check` with a message containing `why`.
fn refused(name: &str, program: &str, why: &str) {
    let dir = scratch(name);
    std::fs::write(dir.join("p.bt"), program).unwrap();
    let o = Command::new(BT).args(["check", "p.bt"]).current_dir(&dir).output().unwrap();
    assert!(!o.status.success(), "{name}: should have been refused");
    assert!(err(&o).contains(why), "{name}: {}", err(&o));
}

#[test]
fn file_cannot_outlive_with() {
    refused("outlive", "fn main!() {\n    with f := open! \"x\" {\n        print!(\"hi\")\n    }\n    write!(f, \"late\")\n}\nmain!()\n", "'f' is a file and only lives inside its 'with' block");
}

#[test]
fn file_cannot_be_assigned() {
    refused("assign", "fn main!() {\n    with f := open! \"x\" {\n        g := f\n    }\n}\nmain!()\n", "a file cannot be stored");
}

#[test]
fn file_cannot_be_returned() {
    refused("return", "fn pick!(f: File) -> File {\n    return f\n}\n", "cannot give back a file");
}

#[test]
fn file_cannot_go_in_a_list() {
    refused("list", "fn main!() {\n    with f := open! \"x\" {\n        xs := [f]\n    }\n}\nmain!()\n", "a file cannot be stored");
}

#[test]
fn file_cannot_be_captured() {
    refused("capture", "fn main!() {\n    with f := open! \"x\" {\n        g := fn() { f }\n    }\n}\nmain!()\n", "a closure cannot use a file");
}

#[test]
fn open_only_in_with() {
    refused("opener", "fn main!() {\n    f := open! \"x\"\n}\nmain!()\n", "a file has to be opened by 'with'");
}

#[test]
fn lines_only_in_for() {
    refused("lines", "fn main!() {\n    with f := open! \"x\" {\n        n := lines!(f)\n    }\n}\nmain!()\n", "'lines!' only works in a for loop");
}

#[test]
fn with_needs_a_bang_name() {
    refused("bang", "fn main() {\n    with f := open! \"x\" {\n        print!(\"hi\")\n    }\n}\n", "needs '!' in its name");
}

#[test]
fn writes_then_reads_lines() {
    let program = r#"fn main!() {
    with f := create! "t.txt" {
        write!(f, "one\ntwo\r\nthree")
    }
    with f := append! "t.txt" {
        write!(f, "\nfour\n")
    }
    n := 0
    with f := open! "t.txt" {
        for line in lines!(f) {
            n += 1
            print!("{n}:{line}|")
        }
    }
    with f := open! "t.txt" {
        for c in chunks!(f, 7) { print!("<{len(c)}>") }
    }
}
main!()
"#;
    for flags in [&[][..], &["--interpret"]] {
        let o = go("lines", program, flags, "");
        assert_eq!(out(&o), "1:one|\n2:two|\n3:three|\n4:four|\n<7>\n<7>\n<6>\n", "{}", err(&o));
    }
}

#[test]
fn lines_edge_cases() {
    let program = r#"fn count!(path: str) -> int {
    n := 0
    with f := open! path {
        for line in lines!(f) { n += 1 }
    }
    n
}
fn longest!(path: str) -> int {
    best := 0
    with f := open! path {
        for line in lines!(f) { if len(line) > best { best = len(line) } }
    }
    best
}
fn main!() {
    with f := create! "empty.txt" { }
    with f := create! "nonl.txt" { write!(f, "a\nb") }
    with f := create! "blank.txt" { write!(f, "\n\n") }
    with f := create! "long.txt" { write!(f, repeat("x", 200000) + "\nend\n") }
    print!("{count!("empty.txt")} {count!("nonl.txt")} {count!("blank.txt")} {count!("long.txt")} {longest!("long.txt")}")
}
main!()
"#;
    let o = go("edge", program, &[], "");
    assert_eq!(out(&o), "0 2 2 2 200000\n", "{}", err(&o));
}

#[test]
fn leaving_with_closes_the_file() {
    let program = r#"fn first!(path: str) -> int {
    with f := open! path {
        for line in lines!(f) { return len(line) }
    }
    0
}
fn main!() {
    with f := create! "t.txt" { write!(f, "abc\ndef\n") }
    total := 0
    i := 0
    while i < 100 {
        with f := open! "t.txt" {
            if i % 3 == 0 { i += 1; continue }
            if i % 3 == 1 { i += 1; break }
        }
        total += first!("t.txt")
        i += 1
    }
    print!("{total}")
}
main!()
"#;
    let o = go("close", program, &[], "");
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).trim().parse::<i64>().is_ok(), "{}", out(&o));
}

#[test]
fn many_files_in_a_loop_do_not_run_out() {
    let program = r#"fn main!() {
    with f := create! "t.txt" { write!(f, "x\n") }
    i := 0
    while i < 100 {
        for j in 0..3 {
            with f := open! "t.txt" {
                if j == 1 { break }
                if j == 2 { continue }
            }
        }
        i += 1
    }
    print!("ok")
}
main!()
"#;
    let o = go("many", program, &[], "");
    assert_eq!(out(&o), "ok\n", "{}", err(&o));
}

#[test]
fn a_stop_inside_with_still_flushes() {
    let program = r#"fn main!() {
    with f := create! "t.txt" {
        write!(f, "kept")
        x := 0
        y := 5 / x
    }
}
main!()
"#;
    let o = go("crash", program, &[], "");
    assert!(!o.status.success());
    let dir = std::env::temp_dir().join(format!("bt-io-{}-crash", std::process::id()));
    assert_eq!(std::fs::read_to_string(dir.join("t.txt")).unwrap(), "kept");
}

#[test]
fn open_failure_ends_with_a_message() {
    let program = "fn main!() {\n    with f := open! \"nope.txt\" {\n        print!(\"unreachable\")\n    }\n}\nmain!()\n";
    let o = go("missing", program, &[], "");
    assert!(!o.status.success());
    assert!(err(&o).contains("cannot open 'nope.txt'"), "{}", err(&o));
    assert_eq!(out(&o), "");
}

#[test]
fn open_failure_else_continues() {
    let program = "fn main!() {\n    with f := open! \"nope.txt\" else {\n        print!(\"handled\")\n    } {\n        print!(\"unreachable\")\n    }\n    print!(\"after\")\n}\nmain!()\n";
    let o = go("else", program, &[], "");
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), "handled\nafter\n");
}

#[test]
fn stderr_is_separate() {
    let program = "fn main!() {\n    print!(\"out\")\n    write!(stderr, \"err\\n\")\n    write!(stdout, \"more\\n\")\n}\nmain!()\n";
    for flags in [&[][..], &["--interpret"]] {
        let o = go("stderr", program, flags, "");
        assert_eq!(out(&o), "out\nmore\n");
        assert_eq!(err(&o), "err\n");
    }
}

#[test]
fn stdin_lines() {
    let program = "fn main!() {\n    for line in lines!(stdin) {\n        print!(\"[{line}]\")\n    }\n}\nmain!()\n";
    let o = go("stdin", program, &[], "a\r\nb\n\nlast");
    assert_eq!(out(&o), "[a]\n[b]\n[]\n[last]\n", "{}", err(&o));
}

#[test]
fn what_a_line_loop_keeps_outlives_the_trip() {
    // Each trip is a rewind block: text and lists stored outside it are copied out, and break,
    // continue and return still work from inside.
    let program = "fn first_long!(path: str) -> str {
    with f := open! path {
        for line in lines!(f) {
            if len(line) > 6 { return line }
        }
    }
    \"none\"
}
fn main!() {
    with f := create! \"keep.txt\" {
        for i in 0..2000 { write!(f, \"row {i}\\n\") }
    }
    last := \"\"
    all: [str] := []
    skipped := 0
    with f := open! \"keep.txt\" {
        for line in lines!(f) {
            if len(line) == 5 { skipped += 1
                continue }
            last = line
            if len(all) < 3 { all.push(line + \"!\") }
            if line == \"row 1500\" { break }
        }
    }
    print!(\"{last} {all} {skipped} {first_long!(\"keep.txt\")}\")
}
main!()
";
    let o = go("keep", program, &[], "");
    assert_eq!(out(&o), "row 1500 [\"row 10!\", \"row 11!\", \"row 12!\"] 10 row 100\n", "{}", err(&o));
    for level in ["--interpret", "-O0", "-O3"] {
        assert_eq!(out(&go("keep2", program, &[level], "")), out(&o), "{level}");
    }
}

/// Builds for Intel macOS and runs it under Rosetta, where that works; `None` elsewhere.
fn go_x64(name: &str, program: &str, stdin: &str) -> Option<Output> {
    if !cfg!(target_os = "macos") || !Command::new("arch").args(["-x86_64", "/usr/bin/true"]).status().is_ok_and(|s| s.success()) {
        return None;
    }
    let dir = scratch(name);
    std::fs::write(dir.join("p.bt"), program).unwrap();
    let built = Command::new(BT).args(["build", "-O3", "--target", "macos-x64", "p.bt", "-o", "p"]).current_dir(&dir).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let mut child = Command::new("arch").args(["-x86_64", "./p"]).current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    Some(child.wait_with_output().unwrap())
}

#[test]
fn overflow_checks_stop_in_every_shape_at_every_level() {
    // Each way the compiler checks an addition, subtraction or multiplication, once where it must
    // stop and once where it must not. The back ends test these with the machine's overflow flag.
    const MAX: i64 = i64::MAX;
    const MIN1: i64 = i64::MIN + 1;
    let cases: [(&str, i64, i64, Option<i64>); 16] = [
        ("x + 1", MAX, 0, None),
        ("x + 1", 5, 0, Some(6)),
        ("x + -2", MIN1, 0, None),
        ("x + -2", 5, 0, Some(3)),
        ("x - 2", MIN1, 0, None),
        ("x - 2", 5, 0, Some(3)),
        ("x - -1", MAX, 0, None),
        ("x - -1", 5, 0, Some(6)),
        ("x + y", MAX, 1, None),
        ("x + y", MAX, -1, Some(MAX - 1)),
        ("x - y", MIN1, 2, None),
        ("x - y", MIN1, -1, Some(MIN1 + 1)),
        ("x * y", MAX, 2, None),
        ("x * y", MAX, 1, Some(MAX)),
        ("x * 3", MAX / 3 + 1, 0, None),
        ("x * 3", MAX / 3, 0, Some(MAX / 3 * 3)),
    ];
    for (expr, x, y, want) in cases {
        let program = format!("x := int(input!())\ny := int(input!())\nprint!(\"{{{expr}}}\")\n");
        for level in ["-O0", "-O2", "-O3", "x86-64"] {
            let stdin = format!("{x}\n{y}\n");
            let o = if level == "x86-64" {
                match go_x64("shapes-x64", &program, &stdin) {
                    Some(o) => o,
                    None => continue,
                }
            } else {
                go("shapes", &program, &[level], &stdin)
            };
            match want {
                Some(v) => assert_eq!(out(&o).trim(), v.to_string(), "{expr} with {x} {y} at {level}: {}", err(&o)),
                None => assert!(out(&o).is_empty() && err(&o).contains("integer overflow"), "{expr} with {x} {y} at {level}: {} {}", out(&o), err(&o)),
            }
        }
    }
}

#[test]
#[cfg(unix)]
fn a_read_that_fails_is_not_the_end_of_the_file() {
    // Unix opens a directory and then refuses to read it; Windows refuses to open it.
    let program = "with f := open! \".\" {\n    for l in lines!(f) { print! l }\n}\nprint! \"done\"\n";
    for flags in [&[][..], &["--interpret"]] {
        let o = go("read-dir", program, flags, "");
        assert!(!o.status.success() && err(&o).contains("cannot read '.'") && out(&o).is_empty(), "{flags:?}: {} {}", out(&o), err(&o));
    }
}

#[test]
#[cfg(unix)]
fn a_write_that_fails_stops_the_program() {
    // A file size limit stands in for a full disk: with the signal ignored, `write` returns an error.
    let dir = scratch("write-fails");
    for (name, size) in [("kept-in-the-buffer", 2_000), ("past-the-buffer", 100_000)] {
        let program = format!("with o := create! \"big.txt\" {{ write!(o, repeat(\"x\", {size})) }}\nprint! \"done\"\n");
        std::fs::write(dir.join("p.bt"), program).unwrap();
        // Built before the limit, which is smaller than a program.
        let built = Command::new(BT).args(["build", "p.bt", "-o", "p"]).current_dir(&dir).status().unwrap();
        assert!(built.success());
        for (flags, command) in [("compiled", "./p".to_string()), ("interpreted", format!("'{BT}' run --interpret p.bt"))] {
            let line = format!("trap '' XFSZ; ulimit -f 1; exec {command}");
            let o = Command::new("sh").args(["-c", &line]).current_dir(&dir).output().unwrap();
            assert!(!o.status.success() && err(&o).contains("cannot write 'big.txt'") && out(&o).is_empty(), "{name} {flags}: {} {}", out(&o), err(&o));
        }
    }
}

#[test]
#[cfg(unix)]
fn a_failed_write_is_reported_however_the_file_is_closed() {
    let dir = scratch("write-fails-late");
    for (name, ending, want) in [("exit", "exit!(0)", "cannot write 'big.txt'"), ("fault", "xs := [1]\n    print! xs[3]", "out of bounds")] {
        let program = format!("with o := create! \"big.txt\" {{\n    write!(o, repeat(\"x\", 2000))\n    {ending}\n}}\n");
        std::fs::write(dir.join("p.bt"), program).unwrap();
        let line = format!("trap '' XFSZ; ulimit -f 1; exec '{BT}' run --interpret p.bt");
        let o = Command::new("sh").args(["-c", &line]).current_dir(&dir).output().unwrap();
        assert!(!o.status.success() && err(&o).contains(want), "{name}: {}", err(&o));
    }
}

#[test]
fn a_word_that_is_not_a_number_is_reported_at_the_line_that_read_it() {
    let dir = scratch("badnum");
    std::fs::write(dir.join("nums.txt"), "1 2 abc\n").unwrap();
    std::fs::write(dir.join("p.bt"), "xs := read! \"nums.txt\", 3\nprint! xs\n").unwrap();
    let o = Command::new(BT).args(["run", "p.bt"]).current_dir(&dir).output().unwrap();
    assert_eq!(err(&o).trim(), "p.bt:1: not a number: 'abc'");
}

#[test]
fn input_can_ask_and_exists_can_look() {
    let ask = "name := input!(\"Name? \")\nage := input! \"Age? \"\nprint! \"{name} {age}\"\nprint! input!(\"More? \") + \".\"\n";
    for flags in [&[][..], &["--interpret"][..]] {
        assert_eq!(out(&go("ask", ask, flags, "Mo\n7\n")), "Name? Age? Mo 7\nMore? .\n");
        // A file nobody may read is still there.
        let look = "write!(\"a.txt\", \"x\")\nprint! exists!(\"a.txt\"), exists!(\"./a.txt\"), exists!(\".\"), exists!(\"b.txt\"), exists!(\"a.txt/b\")\n";
        assert_eq!(out(&go("look", look, flags, "")), "true true true false false\n");
    }
    refused("look_pure", "fn there() -> bool { exists!(\"a\") }\nprint! there()\n", "touches the outside world");
}
