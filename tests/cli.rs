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
    for name in ["hello", "tour", "features", "stress", "maps", "generics", "escape", "consts", "types", "closures", "options", "enums", "tuples", "more", "missing", "overflow", "wrapping", "math", "bools", "streams"] {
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
    for target in ["macos-arm64", "macos-x64", "linux-x64", "linux-arm64", "windows-x64", "windows-arm64"].into_iter().filter(|t| *t != "windows-arm64" || cfg!(any(feature = "windows-arm64", all(windows, target_arch = "aarch64")))) {
        ok(run(&dir, BT, &["build", &file, "--target", target, "--strip", "-o", target]));
        ok(run(&dir, BT, &["decompile", target, "-o", "back.bt"]));
        ok(run(&dir, BT, &["build", "back.bt", "--target", target, "-o", "again"]));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Imported files travel with the program: what decompiles is one file that does the same.
#[test]
fn modules_work_by_every_route() {
    let dir = scratch("modules");
    let file = source("modules/main.bt");
    let expected = std::fs::read_to_string(programs().join("modules/main.out")).unwrap();
    let exe = dir.join(if cfg!(windows) { "p.exe" } else { "p" }).display().to_string();

    assert_eq!(ok(run(&dir, BT, &["run", "--interpret", &file])), expected, "interpreted");
    assert_eq!(ok(run(&dir, BT, &["run", &file])), expected, "run");

    ok(run(&dir, BT, &["build", &file, "-o", &exe]));
    assert_eq!(ok(run(&dir, &exe, &[])), expected, "compiled");
    let whole = ok(run(&dir, BT, &["decompile", &exe]));
    assert!(whole.starts_with(&std::fs::read_to_string(&file).unwrap()), "{whole}");
    std::fs::write(dir.join("whole.bt"), &whole).unwrap();
    assert_eq!(ok(run(&dir, BT, &["run", "whole.bt"])), expected, "decompiled, with no module files");

    ok(run(&dir, BT, &["build", &file, "--strip", "-o", &exe]));
    ok(run(&dir, BT, &["decompile", &exe, "-o", "back.bt"]));
    assert_eq!(ok(run(&dir, BT, &["run", "back.bt"])), expected, "translated back");
    ok(run(&dir, BT, &["build", &file, "-o", "p.btb"]));
    assert_eq!(ok(run(&dir, BT, &["p.btb"])), expected, "btb");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn modules_say_what_is_wrong_and_where() {
    let dir = scratch("module-mistakes");
    std::fs::create_dir(dir.join("lib")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    let stops = |main: &str, message: &str| {
        write("main.bt", main);
        let out = run(&dir, BT, &["run", "--interpret", "main.bt"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(message), "{main}: {err}");
    };

    write("m.bt", "fn at(i: int) -> int {\n    [1][i]\n}\n");
    stops("import \"m\"\nprint! m.at(5)\n", "m.bt:2: index 5 is out of bounds");
    write("m.bt", "// one\nfn f() -> int { \"two\" }\n");
    stops("import \"m\"\n", "m.bt:2:");
    write("m.bt", "print! 1\n");
    stops("import \"m\"\n", "a module only defines things");
    write("m.bt", "fn f() -> int { helper() }\n");
    stops("import \"m\"\nfn helper() -> int { 1 }\nprint! m.f()\n", "unknown function 'helper'");
    write("m.bt", "fn f() -> int { limit }\n");
    stops("import \"m\"\nlimit := $ 3\nprint! m.f()\n", "'limit' does not exist");
    write("m.bt", "fn f(p: Point) -> int { p.x }\n");
    stops("import \"m\"\ntype Point { x: int }\n", "unknown type 'Point'");
    write("m.bt", "fn f() -> int { 1 }\n");
    stops("import \"m\"\nm := 3\n", "'m' is a module");
    stops("import \"m\"\nprint! m.g()\n", "unknown function 'm.g'");
    stops("import \"nothing\"\n", "cannot find the module 'nothing'");
    write("lib/m.bt", "fn g() -> int { 2 }\n");
    stops("import \"m\"\nimport \"lib/m\"\n", "two different modules are called 'm'");
    write("m.bt", "x := 1\n");
    stops("import \"m\"\n", "a module only defines things");
    write("m.bt", "x := $ [1]\n");
    stops("import \"m\"\nm.x[0] = 2\n", "'m.x' is a $ constant");
    // `$ read!` in a module starts beside the module.
    write("lib/data.bt", "words := $ read! \"w.txt\"\n");
    write("lib/w.txt", "beside me");
    write("main.bt", "import \"lib/data\"\nprint! data.words\n");
    assert_eq!(ok(run(&dir, BT, &["run", "--interpret", "main.bt"])), "beside me\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn match_needs_no_brackets_after_print() {
    let dir = scratch("print-match");
    std::fs::write(dir.join("m.bt"), "x := 2\nprint! match x {\n    1 => \"a\"\n    else => \"b\"\n}\nprint! match x { 2 => 5  else => 7 }, 3\n").unwrap();
    for way in [&["run", "m.bt"][..], &["run", "--interpret", "m.bt"]] {
        assert_eq!(ok(run(&dir, env!("CARGO_BIN_EXE_bt"), way)), "b\n5 3\n");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_main_that_nothing_calls_is_noted() {
    let dir = scratch("uncalled-main");
    std::fs::write(dir.join("k.bt"), "size := $ 4\n").unwrap();
    let note = "nothing calls 'main!'; a program starts at its first line, so end the file with 'main!()'";
    for (text, printed, noted) in [
        ("fn main!() { print! 1 }\n", "", true),
        ("fn main!() { print! 1 }\nmain!()\n", "1\n", false),
        ("fn main!() { print! 1 }\nprint! 2\n", "2\n", false),
        ("fn other!() { print! 1 }\n", "", false),
        // The constant of the module is not a statement of this file.
        ("import \"k.bt\"\nfn main!() { print! k.size }\n", "", true),
        ("import \"k.bt\"\nx := $ 2\nfn main!() { print! k.size }\n", "", false),
    ] {
        std::fs::write(dir.join("m.bt"), text).unwrap();
        let o = run(&dir, env!("CARGO_BIN_EXE_bt"), &["run", "m.bt"]);
        assert_eq!(String::from_utf8_lossy(&o.stderr).contains(note), noted, "{text}");
        assert_eq!(ok(o), printed, "{text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_mistakes_are_explained() {
    let dir = scratch("new-mistakes");
    let cases = [
        ("x := none\n", "cannot tell what type this 'none' is"),
        ("x: int := int(\"1\") ?? \"a\"\n", "expected int, found str"),
        ("x := 1\nprint! x ?? 2\n", "'??' needs a value that may be missing on its left"),
        ("x: int? := 1\nprint! x + 1\n", "use '??' or 'match'"),
        ("x: int? := 1\nprint! x == 1\n", "use '??' or 'match'"),
        ("x: int? := 1\ny: int := x\n", "'y' is int, found int?"),
        ("enum E { A, B(int), C }\nfn f(e: E) {\n match e {\n A => return\n }\n}\n", "'match' does not cover B, C"),
        ("enum E { A, B }\nmatch E.A {\n A => print! 1\n A => print! 2\n else => print! 3\n}\n", "'A' is matched twice"),
        ("enum E { A, B }\nmatch E.A {\n Z => print! 1\n else => print! 3\n}\n", "'E' has no variant 'Z'"),
        ("enum E { A, B(int) }\nmatch E.A {\n B(x, y) => print! 1\n else => print! 3\n}\n", "'B' holds 1 value"),
        ("enum E { A, B(int) }\nx := E.B\n", "'B' holds 1 value"),
        ("enum E { A, B(int) }\nx := E.C\n", "'E' has no variant 'C'"),
        ("enum E { A, A }\n", "variant 'A' appears twice"),
        ("enum e { A }\n", "type names start with a capital letter"),
        ("enum E {}\n", "an enum needs at least one variant"),
        ("enum T<A> { Leaf }\n", "cannot tell what 'A' is"),
        ("enum T<A> { Leaf, Full(A) }\nx := T.Leaf\n", "cannot tell what 'A' is here"),
        ("match 1 {\n A => print! 1\n}\n", "cannot match names against int"),
        ("enum E { A }\nmatch E.A {\n 1 => print! 1\n}\n", "match arms for 'E' are its variants"),
        ("a, b := 1\n", "cannot unpack int"),
        ("a, b, c := (1, 2)\n", "this has 2 values, not 3"),
        ("a := 1\na, b = 1, 2\n", "'b' does not exist"),
        ("a, a := (1, 2)\n", "'a' already exists"),
        ("a, b := $ (1, 2)\nc := $ a + 1\n", "'a' does not exist"),
        ("x := [fn() -> int { 1 }] == []\n", "this operator does not work on [fn() -> int]"),
        ("print! \"{1.5:.}\"\n", "this is not a way to show a value"),
        ("print! \"{\"a\":.2}\"\n", "only numbers have decimals"),
        ("for c in 5 { }\n", "can only loop over"),
        ("xs := [1]\nsort(xs, fn(a: int) -> bool { true })\n", "does not work with"),
        ("xs := $ [2, 1]\nsort(xs, fn(a: int, b: int) -> bool { a < b })\n", "'xs' is a $ constant"),
        ("m := {\"a\": 1}\nprint! m[\"b\"]\n", "x.bt:2: key \"b\" is not in the map"),
        ("m := {1: 1}\nm[2] += 1\n", "x.bt:2: key 2 is not in the map"),
        ("m := {}\n", "what goes in this empty map"),
        ("m := {1.5: 1}\n", "a map key is int or str"),
        ("m := {\"a\": 1}\nprint! m[0]\n", "expected str, found int"),
        ("fn f<T>(x: int) -> int { x }\n", "cannot tell what 'T' is"),
        ("fn f<T>(a: T, b: T) -> T { a }\nprint! f(1, \"a\")\n", "expected int, found str"),
        (
            "type P { x: int }\nfn f<T>(a: T) -> bool { a > a }\nprint! f(P { x: 1 })\n",
            "(in 'f' with T = P)",
        ),
        ("fn f<T>(x: T) -> int { f([x]) }\nprint! f(1)\n", "keeps making new types"),
        ("m := {1: 1}\nprint! each i in 0..3 -> remove(m, i)\n", "cannot change"),
        ("xs := $ [1]\nxs[0] = 2\n", "'xs' is a $ constant"),
        ("xs := $ [1]\nfn f() { push(xs, 2) }\n", "'xs' is a $ constant"),
        ("fn f() -> int { k }\na := $ f()\nk := $ 1\n", "'k' has no value yet"),
        ("type P<T> { x: T }\na: P := P { x: 1 }\n", "'P' needs its types"),
        ("type P<T> { x: T }\na: P<int, int> := P { x: 1 }\n", "'P' takes 1 type, given 2"),
        ("type P<T> { x: [T] }\na := P { x: [] }\n", "cannot tell what 'T' is"),
        ("type P<A> { x: A, y: A }\na := P { x: 1, y: \"s\" }\n", "expected int, found str"),
        ("type P<T> { x: int }\n", "cannot tell what 'T' is: no field uses it"),
        ("type B<T> { next: [B<[T]>] }\nx: B<int> := B { next: [] }\n", "keeps making new types"),
        ("a: int<str> := 1\n", "'int' takes no types"),
        ("n := 1\nf := fn() { n = 2 }\n", "a closure has its own copy of 'n'"),
        ("f := fn() { print! 1 }\n", "a closure cannot touch the outside world"),
        ("fn d(x: int) -> int { x }\nf := d\n", "'d' is a function; to pass it as a value"),
        ("x := 1\nx(2)\n", "'x' is a variable, not a function"),
        ("x := [1]\nx[0](2)\n", "cannot call int"),
        ("f := fn(x: int) -> int { x }\nf(1, 2)\n", "takes 1 value, given 2"),
        ("f := fn(x: int) -> int { x }\nf(\"a\")\n", "expected int, found str"),
        ("f := fn() -> int { \"a\" }\n", "this closure should give int"),
        ("f := $ fn() -> int { 1 }\n", "a function cannot be built while compiling"),
        ("f := fn() -> int { 1 }\nprint! f == f\n", "this operator does not work on fn() -> int"),
    ];
    for (text, message) in cases {
        std::fs::write(dir.join("x.bt"), text).unwrap();
        let out = run(&dir, BT, &["run", "--interpret", "x.bt"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(message), "{text}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Checking a file with a huge top level takes time in proportion to its length, not its square: four times the
/// lines may cost about four times as much (sixteen would be a square). Generated programs are that long.
#[test]
fn a_very_long_top_level_checks_in_linear_time() {
    let dir = scratch("long");
    let time = |lines: usize| {
        let text: String = (0..lines).map(|i| format!("v{i} := {i}\n")).collect::<String>() + &format!("print! v{}\n", lines - 1);
        std::fs::write(dir.join("long.bt"), text).unwrap();
        let start = std::time::Instant::now();
        let out = run(&dir, BT, &["check", "long.bt"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        start.elapsed().as_secs_f64()
    };
    // A busy machine can slow any run, and for a while all of them, so the fastest of up to 20 rounds counts.
    let (mut small, mut large) = (f64::MAX, f64::MAX);
    for _ in 0..20 {
        (small, large) = (small.min(time(40_000)), large.min(time(160_000)));
        if large < small * 9.0 {
            break;
        }
    }
    assert!(large < small * 9.0, "40000 lines took {small:.2}s but 160000 took {large:.2}s");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The smallest int divided by -1 stops the program, except in a file that wraps on purpose.
#[test]
fn dividing_the_smallest_int_by_minus_one_wraps_only_when_asked() {
    let dir = scratch("mindiv");
    std::fs::write(dir.join("w.bt"), "// bt: wrapping\nx := -9223372036854775807 - 1\ny := -1\nprint! x / y\nprint! x % y\n").unwrap();
    for args in [&["run", "w.bt"][..], &["run", "--interpret", "w.bt"]] {
        let out = run(&dir, BT, args);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "-9223372036854775808\n0\n", "{args:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn crashes_say_what_and_where() {
    let dir = scratch("crashes");
    let cases = [
        ("crash.bt", std::fs::read_to_string(programs().join("crash.bt")).unwrap(), "crash.bt:4: index 3 is out of bounds (length 3)"),
        ("zero.bt", "x := 0\nprint! 1 / x\n".into(), "zero.bt:2: division by zero"),
        ("add.bt", "x := 9223372036854775807\nprint! x + 1\n".into(), "add.bt:2: integer overflow"),
        ("sub.bt", "x := -9223372036854775807 - 1\nprint! x - 1\n".into(), "sub.bt:2: integer overflow"),
        ("mul.bt", "x := 4611686018427387904\nprint! x * 2\n".into(), "mul.bt:2: integer overflow"),
        ("neg.bt", "x := -9223372036854775807 - 1\nprint! -x\n".into(), "neg.bt:2: integer overflow"),
        ("abs.bt", "x := -9223372036854775807 - 1\nprint! abs(x)\n".into(), "abs.bt:2: integer overflow"),
        ("sum.bt", "print! sum([9223372036854775807, 1])\n".into(), "sum.bt:1: integer overflow"),
        ("div.bt", "x := -9223372036854775807 - 1\ny := -1\nprint! x / y\n".into(), "div.bt:3: integer overflow"),
        ("divc.bt", "x := -9223372036854775807 - 1\nprint! x / -1\n".into(), "divc.bt:2: integer overflow"),
        ("divass.bt", "x := -9223372036854775807 - 1\nx /= -1\nprint! x\n".into(), "divass.bt:2: integer overflow"),
        ("big.bt", "print! 9223372036854775808\n".into(), "number too large"),
        ("plus.bt", "x := 9223372036854775807\nx += 1\nprint! x\n".into(), "plus.bt:2: integer overflow"),
        ("both.bt", "fn f(a: int, b: int) -> int { a * b + 1 }\nprint! f(3037000500, 3037000500)\n".into(), "both.bt:1: integer overflow"),
        ("open.bt", "x := 1\nwith f := open! \"no_such_file.txt\" {\n    print! 1\n}\n".into(), "open.bt:2: cannot open 'no_such_file.txt'"),
        ("readall.bt", "x := 1\ntext := read! \"no_such_file.txt\"\n".into(), "readall.bt:2: cannot open 'no_such_file.txt'"),
        ("readnums.bt", "x := 1\nns := read! \"no_such_file.txt\", 3\n".into(), "readnums.bt:2: cannot open 'no_such_file.txt'"),
        ("writeall.bt", "x := 1\nwrite! \"no_such_folder/out.txt\", \"a\"\n".into(), "writeall.bt:2: cannot write 'no_such_folder/out.txt'"),
        ("deep.bt", "fn f(n: int) -> int { 1 + f(n) }\nprint! f(1)\n".into(), "recursion is too deep"),
        // Each thread has a stack of its own. With two items the main thread does the first, another one the second.
        ("threads.bt", "fn f(n: int) -> int { f(n + 1) + 1 }\nprint! each i in 0..2000 -> f(i)\n".into(), "recursion is too deep"),
        ("one.bt", "fn f(n: int) -> int { if n < 0 { 0 } else { f(n + 1) + 1 } }\nprint! each i in 0..2 -> f(if i == 1 { 1 } else { -1 })\n".into(), "recursion is too deep"),
        (
            "loop.bt",
            "type R { f: fn(R) -> int }\nr := R { f: fn(r: R) -> int { 1 + r.f(r) } }\nprint! r.f(r)\n".into(),
            "recursion is too deep",
        ),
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
fn shaders_say_why_a_loop_stays_on_the_cpu() {
    let dir = scratch("shader");
    let text = "xs := [1, 2, 3]\nfs := [1.5, 2.5]\nk := 4\na := gpu each x in xs -> x * k\nb := gpu each f in fs -> f * 2.0\nc := gpu each x in xs -> x / k\nd := gpu each x in xs where x > 1 -> x\ne := gpu each x in xs -> x ** 2\n";
    std::fs::write(dir.join("g.bt"), text).unwrap();
    let out = ok(run(&dir, BT, &["shader", "g.bt"]));
    for want in [
        "// g.bt:4\n@group",
        "g.bt:5: this loop runs on the CPU, because it reads float values",
        "g.bt:6: this loop runs on the CPU, because a division by anything but a constant",
        "g.bt:7: this loop runs on the CPU, because it has a 'where' filter",
        "g.bt:8: this loop runs on the CPU, because it uses ** or pow",
    ] {
        assert!(out.contains(want), "{want}\n{out}");
    }
    // What goes to the GPU wraps on overflow on the CPU as well, so both give the same numbers.
    std::fs::write(dir.join("w.bt"), "xs := [1, 2, 3]\nys := gpu each x in xs -> x * 4611686018427387904\nprint! ys\n").unwrap();
    assert_eq!(ok(run(&dir, BT, &["run", "w.bt"])), "[4611686018427387904, -9223372036854775808, -4611686018427387904]\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file with several mistakes reports each of them once, and the lines that use a name whose
/// declaration was wrong are not blamed too.
#[test]
fn every_mistake_is_reported() {
    let dir = scratch("many");
    let text = "fn area(w: int, h: int) -> int {\n    w * hh\n}\nx := 1\nx = \"one\"\ny := missing(3)\nprint! y + 1\nfor i in 0..3 {\n    print! i + \"a\"\n}\nprint! \"done\"\n";
    std::fs::write(dir.join("many.bt"), text).unwrap();
    let out = run(&dir, BT, &["check", "many.bt"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert_eq!(err.matches("error:").count(), 4, "{err}");
    for want in ["many.bt:2:9: error: 'hh' does not exist", "many.bt:5:5: error: expected int, found str", "many.bt:6:6: error: unknown function 'missing'", "many.bt:9:", "4 mistakes"] {
        assert!(err.contains(want), "{want}\n{err}");
    }
    // Reading the file goes on after a mistake in the way it is written, too.
    let text = "x := (1 +\nprint! \"a\"\nfn broken(a int) -> int {\n    a\n}\nif x == 1 {\n    print! \"x\" +\n}\nprint! \"ok\"\n";
    std::fs::write(dir.join("syntax.bt"), text).unwrap();
    let out = run(&dir, BT, &["check", "syntax.bt"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(err.matches("error:").count(), 3, "{err}");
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

// Also what proves the PowerShell line: nothing else runs the script through cmd.
#[cfg(windows)]
#[test]
fn one_script_unpacks_whole_on_windows() {
    let dir = scratch("script-windows");
    ok(run(&dir, BT, &["build", &source("hello.bt"), "--polyglot", "-o", "hello.cmd"]));
    let out = Command::new("cmd").args(["/c", "hello.cmd"]).current_dir(&dir).env("LOCALAPPDATA", &dir).output().unwrap();
    assert_eq!(ok(out).replace("\r\n", "\n"), "hello from one file\n");
    let made = std::fs::read_dir(dir.join("backtape")).unwrap().next().unwrap().unwrap().path();
    let names: Vec<_> = std::fs::read_dir(made).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(names.len() == 1 && names[0].ends_with(".exe"), "{names:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Ctrl+C stops `bt` before it can remove its folder, so a later run does.
#[test]
fn run_clears_away_old_folders_and_nothing_else() {
    let dir = scratch("leftover");
    let tmp = dir.join("tmp");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (old, fresh, other) = (tmp.join("bt-1-1000"), tmp.join(format!("bt-1-{now}")), tmp.join("bt-add-1-1000"));
    for folder in [&old, &fresh, &other] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("p"), "x").unwrap();
    }
    let mut command = Command::new(BT);
    command.args(["run", &source("hello.bt")]).current_dir(&dir).env("TMPDIR", &tmp).env("TMP", &tmp).env("TEMP", &tmp);
    assert_eq!(ok(command.output().unwrap()), "hello from one file\n");
    assert!(!old.exists() && fresh.exists() && other.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What other compilers build runs as it did, or stops and says why; it never differs.
#[cfg(target_os = "macos")]
#[test]
fn foreign_programs_run_the_same_or_stop() {
    use std::os::unix::{ffi::OsStrExt, process::CommandExt};
    let dir = scratch("foreign");
    // The things ordinary C programs lean on: stdio, variables of the library, 32-bit arithmetic,
    // jump tables, tables of pointers and the arguments they were given.
    let c = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
static int twice(int x) { return x * 2; }
static int square(int x) { return x * x; }
static int (*volatile ops[])(int) = { twice, square };
static const char *names[] = { "ant", "bee", "cat", "dog", "eel", "fox", "gnu", "hen" };
__attribute__((noinline)) static int pick(int k) {
    switch (k) { case 0: return 11; case 1: return -7; case 2: return 400; case 3: return 9;
                 case 4: return 81; case 5: return 3; case 6: return 1000; default: return 0; }
}
int main(int argc, char **argv) {
    volatile int big = 2000000000;
    unsigned h = 2166136261u;
    for (int i = 0; i < 8; i++) {
        char *copy = strdup(names[i]);
        printf("%s %d %d %5.2s|\n", copy, pick(i), ops[i & 1](i), names[(i + 3) % 8]);
        h = (h ^ (unsigned char)copy[0]) * 16777619u;
        free(copy);
    }
    printf("%u %d %lld %s %s %d\n", h, big + big, (long long)big * big, argv[0], argc > 1 ? argv[1] : "-", argc);
    { volatile char room[8192]; room[argc] = 1; room[8000] = 2; printf("%d\n", room[argc] + room[8000]); }
    fputs("to stderr\n", stderr);
    fprintf(stdout, "%c%c\n", 'o', 'k');
    return (int)(h % 11);
}
"#;
    let build = |code: &str, arch: &str, level: &str| {
        std::fs::write(dir.join("f.c"), code).unwrap();
        ok(run(&dir, "cc", &["-arch", arch, level, "-fwrapv", "f.c", "-o", "f"]));
        ok(run(&dir, BT, &["decompile", "f", "-o", "f.bt"]));
        let target = if arch == "arm64" { "macos-arm64" } else { "macos-x64" };
        ok(run(&dir, BT, &["build", "f.bt", "--target", target, "-o", "again"]));
    };
    let again = dir.join("again").display().to_string();
    for (arch, level) in [("arm64", "-O0"), ("arm64", "-O2"), ("arm64", "-Os"), ("x86_64", "-O0"), ("x86_64", "-O2")] {
        build(c, arch, level);
        // Rosetta runs the x86-64 ones; skip them where it is missing.
        // Both are told the same name, and one argument is not valid text.
        let odd = std::ffi::OsStr::from_bytes(b"caf\xff");
        let call = |program: &Path| Command::new(program).arg0("tool").arg(odd).current_dir(&dir).output();
        let Ok(original) = call(&dir.join("f")) else { continue };
        let new = call(&dir.join("again")).unwrap();
        let err = String::from_utf8_lossy(&new.stderr);
        if arch == "x86_64" && err.contains("translated program stopped") {
            assert_eq!(new.status.code(), Some(70), "{arch} {level}: {err}");
            continue;
        }
        assert_eq!(String::from_utf8_lossy(&new.stdout), String::from_utf8_lossy(&original.stdout), "{arch} {level}");
        assert_eq!(err, String::from_utf8_lossy(&original.stderr), "{arch} {level}");
        assert_eq!(new.status.code(), original.status.code(), "{arch} {level}");
    }

    // A function that calls back cannot be translated. What came before it still happens.
    let sorting = r#"
#include <stdio.h>
#include <stdlib.h>
static int order(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }
int main(void) { int v[] = {3, 1, 2}; puts("before"); qsort(v, 3, sizeof *v, order); puts("after"); return 0; }
"#;
    build(sorting, "arm64", "-O1");
    if !cfg!(target_arch = "aarch64") {
        return;
    }
    let out = run(&dir, &again, &[]);
    assert_eq!(out.status.code(), Some(70));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "before\n");
    assert!(String::from_utf8_lossy(&out.stderr).contains("_qsort"), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// C functions that take and give `float` get it in the float registers.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn extern_floats_reach_c() {
    let dir = scratch("floats");
    let (lib, prefix) = if cfg!(windows) { ("msvcrt", "") } else { ("libSystem", "_") };
    let code = format!(
        "extern \"{lib}\" \"{prefix}pow\" fn c_pow(x: float, y: float) -> float\n\
         extern \"{lib}\" \"{prefix}ldexp\" fn c_ldexp(x: float, n: int) -> float\n\
         extern \"{lib}\" \"{prefix}strtod\" fn c_strtod(text: int, end: int) -> float\n\
         print! c_pow(2.0, 10.0), c_ldexp(1.5, 3), c_strtod(addr(\"2.5\") + 16, 0)\n"
    );
    std::fs::write(dir.join("f.bt"), code).unwrap();
    assert_eq!(ok(run(&dir, BT, &["run", "f.bt"])), "1024.0 12.0 2.5\n");
    // A stripped .btb keeps the types: what it decompiles to still passes floats.
    ok(run(&dir, BT, &["build", "f.bt", "--strip", "-o", "f.btb"]));
    ok(run(&dir, BT, &["decompile", "f.btb", "-o", "back.bt"]));
    assert_eq!(ok(run(&dir, BT, &["run", "back.bt"])), "1024.0 12.0 2.5\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file saved with Windows line endings still gets the wrapping pragma.
#[test]
fn the_wrapping_pragma_survives_windows_line_endings() {
    let dir = scratch("crlf");
    std::fs::write(dir.join("w.bt"), "// bt: wrapping\r\nx := 9223372036854775807\r\nprint! x + 1\r\n").unwrap();
    assert_eq!(ok(run(&dir, BT, &["run", "w.bt"])).trim(), "-9223372036854775808");
}

#[test]
fn builds_are_byte_identical_and_carry_a_marker() {
    let dir = scratch("determinism");
    let file = source("hello.bt");
    for flags in [&[][..], &["--strip"], &["--btb"], &["--btb", "--strip"]] {
        let mut outputs = Vec::new();
        for n in 0..2 {
            let out = dir.join(format!("p{n}"));
            let out = if flags.contains(&"--btb") { out.with_extension("btb") } else { out };
            let mut args = vec!["build", &file, "-o", out.to_str().unwrap()];
            args.extend_from_slice(flags);
            ok(run(&dir, BT, &args));
            outputs.push(std::fs::read(&out).unwrap());
        }
        assert_eq!(outputs[0], outputs[1], "{flags:?}: two builds differ");
    }
    // Mirrored output decompiles to the exact source; stripped output still translates.
    let exe = dir.join(if cfg!(windows) { "m.exe" } else { "m" });
    let exe = exe.to_str().unwrap();
    ok(run(&dir, BT, &["build", &file, "-o", exe]));
    assert_eq!(ok(run(&dir, BT, &["decompile", exe])), std::fs::read_to_string(&file).unwrap());
    ok(run(&dir, BT, &["build", &file, "--strip", "-o", exe]));
    assert!(ok(run(&dir, BT, &["decompile", exe])).starts_with("// "));
}

fn built(dir: &Path, flags: &[&str], name: &str) -> PathBuf {
    let out = dir.join(name);
    let mut args = vec!["build", "tests/programs/hello.bt", "-o", out.to_str().unwrap()];
    args.extend_from_slice(flags);
    ok(Command::new(BT).args(&args).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap());
    out
}

fn inspected(dir: &Path, file: &Path) -> Output {
    run(dir, BT, &["inspect", file.to_str().unwrap()])
}

#[test]
fn inspect_reports_mirrored_and_stripped() {
    let dir = scratch("inspect");
    let version = env!("CARGO_PKG_VERSION");
    let mirrored = ok(inspected(&dir, &built(&dir, &[], "m")));
    assert!(mirrored.contains("kind: program"), "{mirrored}");
    assert!(mirrored.contains("source: mirrored, "), "{mirrored}");
    assert!(mirrored.contains(&format!("built by: bt {version}")), "{mirrored}");
    assert!(mirrored.contains("optimisation: -O2"), "{mirrored}");
    let stripped = ok(inspected(&dir, &built(&dir, &["--strip"], "s")));
    assert!(stripped.contains("source: stripped"), "{stripped}");
    let btb = ok(inspected(&dir, &built(&dir, &["--btb"], "b.btb")));
    assert!(btb.contains("kind: btb") && btb.contains("source: mirrored"), "{btb}");
    let btb = ok(inspected(&dir, &built(&dir, &["--btb", "--strip"], "c.btb")));
    assert!(btb.contains("source: stripped"), "{btb}");
}

#[test]
fn inspect_old_and_foreign_files() {
    let dir = scratch("inspect-old");
    // A file from 1.6: the old source mark, no marker.
    let mut old = b"some machine code".to_vec();
    let packed = b"x";
    old.extend_from_slice(b"\0\xB7BACKTAPE\x01\0");
    old.extend_from_slice(&(packed.len() as u32 + 4).to_le_bytes());
    old.extend_from_slice(&[1, 0, 0, 0, 0, b'x']);
    std::fs::write(dir.join("old"), &old).unwrap();
    // Not a recognised executable, but still must not panic.
    let out = inspected(&dir, &dir.join("old"));
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(dir.join("junk"), [1u8, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    assert_eq!(inspected(&dir, &dir.join("junk")).status.code(), Some(2));
    assert_eq!(inspected(&dir, &dir.join("missing")).status.code(), Some(2));
    // A real program that carries no marker: 1.6 style. Cut the marker's mark out of a build.
    let exe = built(&dir, &["--strip"], "plain");
    let mut bytes = std::fs::read(&exe).unwrap();
    let at = bytes.windows(12).rposition(|w| w == b"\0\xB7BACKTAPE\x02\0").unwrap();
    bytes[at + 10] = 9;
    std::fs::write(dir.join("nomark"), &bytes).unwrap();
    let out = ok(inspected(&dir, &dir.join("nomark")));
    assert!(out.contains("no BackTape marker"), "{out}");
}

#[test]
fn every_level_prints_the_same() {
    for name in ["hello", "tour", "features", "stress", "maps", "generics", "escape", "consts", "types", "closures", "options", "enums", "tuples", "more", "missing", "overflow", "wrapping", "math", "bools", "streams"] {
        let dir = scratch(&format!("level-{name}"));
        let file = source(&format!("{name}.bt"));
        let base = run(&dir, BT, &["run", "-O2", &file]);
        for level in ["-O0", "-O1", "-O3"] {
            let out = run(&dir, BT, &["run", level, &file]);
            assert_eq!(out.stdout, base.stdout, "{name} {level}: stdout");
            assert_eq!(out.stderr, base.stderr, "{name} {level}: stderr");
            assert_eq!(out.status.code(), base.status.code(), "{name} {level}: exit");
        }
    }
}

/// Every program that has an expected output beside it.
fn programs_with_output() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(programs())
        .unwrap()
        .filter_map(|e| e.unwrap().path().file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|n| programs().join(format!("{n}.out")).exists() && programs().join(format!("{n}.bt")).exists()))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Builds `file` at `level` into an executable and runs that, so the native code is what is tested.
fn native_run(dir: &Path, file: &str, level: &str) -> (String, String) {
    let exe = dir.join(if cfg!(windows) { "n.exe" } else { "n" });
    ok(run(dir, BT, &["build", level, file, "-o", path_of(&exe)]));
    let o = run(dir, path_of(&exe), &[]);
    (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// The same for source text: what the executable prints, and what it says when it stops.
fn native_prints(dir: &Path, source: &str, level: &str) -> (String, String) {
    let src = dir.join("n.bt");
    std::fs::write(&src, source).unwrap();
    native_run(dir, path_of(&src), level)
}

#[test]
fn every_program_prints_the_same_at_every_level() {
    let dir = scratch("every-program-level");
    for name in programs_with_output() {
        let want = std::fs::read_to_string(programs().join(format!("{name}.out"))).unwrap();
        for level in ["-O0", "-O1", "-O2", "-O3"] {
            assert_eq!(ok(run(&dir, BT, &["run", level, &source(&format!("{name}.bt"))])), want, "{name} {level}");
        }
    }
}

#[test]
fn native_code_prints_the_same_at_every_level() {
    let dir = scratch("native-every-level");
    for name in programs_with_output() {
        let want = std::fs::read_to_string(programs().join(format!("{name}.out"))).unwrap();
        // What a program says on stderr (`streams` prints to it on purpose) is the same at every level too.
        let base = native_run(&dir, &source(&format!("{name}.bt")), "-O0");
        assert_eq!(base.0, want, "{name} -O0");
        for level in ["-O1", "-O2", "-O3"] {
            assert_eq!(native_run(&dir, &source(&format!("{name}.bt")), level), base, "{name} {level}");
        }
    }
}

#[test]
fn a_multiply_by_a_constant_stops_exactly_past_the_edge() {
    let dir = scratch("mul-edge");
    let (min, max) = (i64::MIN as i128, i64::MAX as i128);
    for c in [2i128, 3, 7, 10, -1, -3, 1000003] {
        // The two edges of x for which x * c still fits, and the values next to them.
        let (a, b) = (min / c, max / c);
        let mut xs: Vec<i128> = [a, b].iter().flat_map(|e| [e - 1, *e, e + 1]).filter(|x| (min..=max).contains(x)).collect();
        xs.sort();
        xs.dedup();
        for x in xs {
            let fits = (min..=max).contains(&(x * c));
            let source = format!("xs := [{x}]\nprint! xs[0] * {c}\n");
            for level in ["-O0", "-O1", "-O2", "-O3"] {
                let (out, err) = native_prints(&dir, &source, level);
                if fits {
                    assert_eq!((out.as_str(), err.as_str()), (format!("{}\n", x * c).as_str(), ""), "{x} * {c} {level}");
                } else {
                    assert!(out.is_empty() && err.contains("integer overflow"), "{x} * {c} {level}: {out} {err}");
                }
            }
        }
    }
}

/// Functions that return before they need a stack frame, and ones that look like it but must not.
const EARLY_RETURNS: &str = "fn fib(n: int) -> int {
    if n < 2 { return n }
    fib(n - 1) + fib(n - 2)
}
fn countdown(n: int) -> int {
    if n <= 0 { return 0 }
    n = n - 1
    countdown(n) + n
}
fn many(a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int) -> int {
    if a < 0 { return i }
    many(a - 1, b, c, d, e, f, g, h, i + 1) + b
}
fn scale(x: float, n: int) -> float {
    if n == 0 { return x }
    scale(x * 2.0, n - 1)
}
fn calls_first(n: int) -> int {
    m := fib(n)
    if m < 2 { return m }
    calls_first(n - 1) + m
}
fn looped(n: int) -> int {
    total := 0
    for i in 0..n { total += i }
    if total < 10 { return total }
    looped(n - 1) + total
}
print! fib(20)
print! countdown(30)
print! many(5, 1, 2, 3, 4, 5, 6, 7, 0)
print! scale(1.5, 10)
print! calls_first(12)
print! looped(15)
";

#[test]
fn an_early_return_keeps_every_output() {
    let dir = scratch("early-return");
    let src = dir.join("early.bt");
    std::fs::write(&src, EARLY_RETURNS).unwrap();
    let want = ok(run(&dir, BT, &["run", "--interpret", path_of(&src)]));
    assert!(want.starts_with("6765\n"), "{want}");
    for level in ["-O0", "-O1", "-O2", "-O3"] {
        let (out, err) = native_prints(&dir, EARLY_RETURNS, level);
        assert_eq!((out.as_str(), err.as_str()), (want.as_str(), ""), "{level}");
    }
}

#[test]
fn levels_change_the_size_and_bad_ones_are_refused() {
    let dir = scratch("level-size");
    let file = source("stress.bt");
    let size = |level: &str| {
        let out = dir.join(format!("s{level}.btb"));
        ok(run(&dir, BT, &["build", level, &file, "--strip", "-o", out.to_str().unwrap()]));
        std::fs::metadata(&out).unwrap().len()
    };
    // Cleanup shrinks the program; inlining at -O2 grows it again.
    assert!(size("-O0") > size("-O1"));
    let out = run(&dir, BT, &["build", "-O4", &file]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown option -O4"));
    let inspected = ok(run(&dir, BT, &["inspect", dir.join("s-O0.btb").to_str().unwrap()]));
    assert!(inspected.contains("optimisation: -O0"), "{inspected}");
}

fn verified(dir: &Path, args: &[&str]) -> (i32, String) {
    let o = run(dir, BT, &[&["verify"], args].concat());
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned())
}

fn path_of(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn verify_mirrored_and_stripped_programs() {
    let dir = scratch("verify");
    let hello = format!("{}/tests/programs/hello.bt", env!("CARGO_MANIFEST_DIR"));
    let mirrored = built(&dir, &[], "m");
    let (code, text) = verified(&dir, &[path_of(&mirrored)]);
    assert_eq!((code, text.starts_with("verified:")), (0, true), "{text}");
    let stripped = built(&dir, &["--strip"], "s");
    let (code, text) = verified(&dir, &[path_of(&stripped)]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("stripped: no source to rebuild from"), "{text}");
    let (code, text) = verified(&dir, &[path_of(&stripped), &hello]);
    assert_eq!(code, 0, "{text}");
    // A different source is a mismatch, not an error.
    let other = format!("{}/tests/programs/bools.bt", env!("CARGO_MANIFEST_DIR"));
    let (code, text) = verified(&dir, &[path_of(&stripped), &other]);
    assert_eq!((code, text.starts_with("mismatch:")), (1, true), "{text}");
}

#[test]
fn verify_other_levels_and_kinds() {
    let dir = scratch("verify-kinds");
    let hello = format!("{}/tests/programs/hello.bt", env!("CARGO_MANIFEST_DIR"));
    for flags in [&["-O0"][..], &["-O1", "--strip"], &["-O3"], &["--btb"], &["--btb", "--strip", "-O0"], &["--target", "wasm"]] {
        let name = format!("k{}", flags.join(""));
        let file = built(&dir, flags, &name);
        let strip = flags.contains(&"--strip");
        let args: Vec<&str> = if strip { vec![path_of(&file), &hello] } else { vec![path_of(&file)] };
        let (code, text) = verified(&dir, &args);
        assert_eq!(code, 0, "{flags:?}: {text}");
    }
    // A library, stripped and mirrored.
    let demo = format!("{}/tests/library/demo.bt", env!("CARGO_MANIFEST_DIR"));
    for flags in [&[][..], &["--mirror"]] {
        let out = dir.join(if flags.is_empty() { "libplain.so" } else { "libmirror.so" });
        let mut args = vec!["build", &demo, "--lib", "-o", path_of(&out)];
        args.extend_from_slice(flags);
        ok(run(&dir, BT, &args));
        let given: Vec<&str> = if flags.is_empty() { vec![path_of(&out), &demo] } else { vec![path_of(&out)] };
        let (code, text) = verified(&dir, &given);
        assert_eq!(code, 0, "library {flags:?}: {text}");
    }
}

#[test]
fn verify_catches_edited_markers_and_other_versions() {
    let dir = scratch("verify-edit");
    let hello = format!("{}/tests/programs/hello.bt", env!("CARGO_MANIFEST_DIR"));
    let stripped = std::fs::read(built(&dir, &["--strip"], "s")).unwrap();
    let at = stripped.windows(12).rposition(|w| w == b"\0\xB7BACKTAPE\x02\0").unwrap() + 12;
    // Claim to be mirrored: the rebuild then carries the source, so the bytes differ.
    let mut lie = stripped.clone();
    lie[at] = 1;
    std::fs::write(dir.join("lie"), &lie).unwrap();
    let (code, text) = verified(&dir, &[path_of(&dir.join("lie")), &hello]);
    assert_eq!(code, 1, "{text}");
    // Another version: a byte comparison would mean nothing.
    let mut old = stripped.clone();
    old[at + 1] = 9;
    std::fs::write(dir.join("old"), &old).unwrap();
    let (code, text) = verified(&dir, &[path_of(&dir.join("old")), &hello]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("built by 9."), "{text}");
    // Garbage and 1.6-style files are not verifiable, and not a crash.
    std::fs::write(dir.join("junk"), [7u8; 40]).unwrap();
    let (code, text) = verified(&dir, &[path_of(&dir.join("junk"))]);
    assert_eq!(code, 3, "{text}");
}

fn same_says(dir: &Path, a: &str, b: &str) -> (i32, String) {
    let o = run(dir, BT, &["same", a, b]);
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

const ROUTE_PROGRAMS: [&str; 20] = ["hello", "tour", "features", "stress", "maps", "generics", "escape", "consts", "types", "closures", "options", "enums", "tuples", "more", "missing", "overflow", "wrapping", "math", "bools", "streams"];

#[test]
fn same_with_itself_however_it_was_built() {
    for name in ROUTE_PROGRAMS {
        let dir = scratch(&format!("same-{name}"));
        std::fs::copy(programs().join(format!("{name}.bt")), dir.join("p.bt")).unwrap();
        let build = |args: &[&str], out: &str| {
            let mut a = vec!["build", "p.bt", "-o", out];
            a.extend_from_slice(args);
            ok(run(&dir, BT, &a));
        };
        build(&[], "mirrored");
        build(&["-O3"], "o3");
        build(&["-O0", "--btb"], "mirrored0.btb");
        build(&["--btb", "--strip"], "stripped.btb");
        build(&["-O0", "--btb", "--strip"], "stripped0.btb");
        for other in ["mirrored", "o3", "mirrored0.btb", "stripped.btb", "stripped0.btb"] {
            let (code, text) = same_says(&dir, "p.bt", other);
            assert_eq!((code, text.trim()), (0, "identical"), "{name} vs {other}");
        }
        // A stripped native program is translated back from machine code: identical or cannot tell,
        // and never a failure.
        build(&["--strip"], "stripped");
        let (code, text) = same_says(&dir, "p.bt", "stripped");
        assert!(code == 0 || code == 1, "{name}: {text}");
    }
}

#[test]
fn same_says_cannot_tell_and_never_says_different() {
    let dir = scratch("same-different");
    std::fs::write(dir.join("a.bt"), "fn main!() {\n    x := int(args!()[0] ?? \"1\")\n    print!(\"{x + 1}\")\n}\nmain!()\n").unwrap();
    std::fs::write(dir.join("b.bt"), "fn main!() {\n    x := int(args!()[0] ?? \"1\")\n    print!(\"{x + 2}\")\n}\nmain!()\n").unwrap();
    std::fs::write(dir.join("c.bt"), "print!(\"one\")\n").unwrap();
    std::fs::write(dir.join("d.bt"), "print!(\"two\")\n").unwrap();
    for (a, b) in [("a.bt", "b.bt"), ("c.bt", "d.bt"), ("a.bt", "c.bt")] {
        let (code, text) = same_says(&dir, a, b);
        assert_eq!(code, 1, "{a} {b}: {text}");
        assert!(text.starts_with("cannot tell"), "{text}");
        assert!(!text.contains("differ") && !text.contains("different"), "{text}");
    }
    // Renaming a variable on the same lines changes nothing.
    std::fs::write(dir.join("e.bt"), "fn main!() {\n    y := int(args!()[0] ?? \"1\")\n    print!(\"{y + 1}\")\n}\nmain!()\n").unwrap();
    assert_eq!(same_says(&dir, "a.bt", "e.bt"), (0, "identical\n".into()));
}

#[test]
fn same_refuses_what_it_cannot_read() {
    let dir = scratch("same-bad");
    std::fs::write(dir.join("empty"), "").unwrap();
    std::fs::write(dir.join("junk"), [0u8, 159, 146, 150, 1, 2, 3]).unwrap();
    std::fs::write(dir.join("ok.bt"), "print!(\"x\")\n").unwrap();
    for bad in ["junk", "missing"] {
        let (code, text) = same_says(&dir, "ok.bt", bad);
        assert_eq!(code, 2, "{bad}: {text}");
    }
    // An empty file is an empty program, and not the same as one that prints.
    let (code, _) = same_says(&dir, "ok.bt", "empty");
    assert!(code == 1 || code == 2);
}

#[test]
fn same_programs_built_for_other_targets_cannot_be_told() {
    let dir = scratch("same-targets");
    let file = source("hello.bt");
    ok(run(&dir, BT, &["build", &file, "--target", "linux-x64", "-o", "l"]));
    ok(run(&dir, BT, &["build", &file, "--target", "windows-x64", "-o", "w.exe"]));
    let (code, text) = same_says(&dir, "l", "w.exe");
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("built for linux-x64 and windows-x64"), "{text}");
}

/// Builds `source` as a stripped .btb at each level and gives the file's bytes.
fn btb_at(dir: &Path, source: &str, level: &str) -> Vec<u8> {
    let src = dir.join("o3.bt");
    std::fs::write(&src, source).unwrap();
    let out = dir.join(format!("o3{level}.btb"));
    ok(run(dir, BT, &["build", level, path_of(&src), "--strip", "-o", path_of(&out)]));
    std::fs::read(out).unwrap()
}

fn prints_at(dir: &Path, source: &str, level: &str) -> (String, String) {
    let src = dir.join("o3.bt");
    std::fs::write(&src, source).unwrap();
    let o = run(dir, BT, &["run", level, path_of(&src)]);
    (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

const ARITHMETIC: &str = "fn scale(n: int) -> int { n * 7 + n / 4 + n % 8 + n * 5 }
total := 0
for i in -20..20 {
    total = total + scale(i * 1000003) - 100
}
print!(\"{total}\")
print!(\"{scale(-9223372036854775807 / 1000)}\")
print!(\"{-9223372036854775807 - 1}\")
";

#[test]
fn o3_rewrites_arithmetic_without_changing_a_result() {
    let dir = scratch("o3-strength");
    assert_ne!(btb_at(&dir, ARITHMETIC, "-O2"), btb_at(&dir, ARITHMETIC, "-O3"));
    let base = prints_at(&dir, ARITHMETIC, "-O0");
    assert!(!base.0.is_empty(), "{base:?}");
    for level in ["-O1", "-O2", "-O3"] {
        assert_eq!(prints_at(&dir, ARITHMETIC, level), base, "{level}");
    }
}

#[test]
fn o3_division_by_constants_matches_a_real_divide() {
    let dir = scratch("o3-divide");
    let xs: [i64; 13] = [0, 1, -1, 7, -7, 100, -100, 641, 9223372036854775807, -9223372036854775807, 123456789012345, -987654321098765, 4000000000];
    let program = format!(
        "xs := {xs:?}\nfor x in xs {{\n    print!(\"{{x / 3}} {{x % 3}} {{x / 7}} {{x % 7}} {{x / 10}} {{x % 10}} {{x / -7}} {{x % -7}} {{x / 641}} {{x % 641}} {{udiv(x, 3)}} {{urem(x, 3)}} {{udiv(x, 10)}} {{udiv(x, 1000000007)}}\")\n}}\n"
    );
    let want: String = xs
        .iter()
        .map(|&x| {
            let u = |d: u64| ((x as u64) / d) as i64;
            format!(
                "{} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                x / 3, x % 3, x / 7, x % 7, x / 10, x % 10, x / -7, x % -7, x / 641, x % 641, u(3), ((x as u64) % 3) as i64, u(10), u(1000000007)
            )
        })
        .collect();
    for level in ["-O0", "-O2", "-O3"] {
        let (out, err) = prints_at(&dir, &program, level);
        assert_eq!(out, want, "{level}: {err}");
    }
    assert_ne!(btb_at(&dir, &program, "-O2"), btb_at(&dir, &program, "-O3"));
    // A divisor that is only known at run time still stops at zero, at every level.
    let stop = "d := 0\nprint!(\"{100 / d}\")\n";
    for level in ["-O0", "-O3"] {
        let (out, err) = prints_at(&dir, stop, level);
        assert!(out.is_empty() && err.contains("division by zero"), "{level}: {out} {err}");
    }
}

#[test]
fn o3_inlines_bigger_helpers() {
    let dir = scratch("o3-inline");
    // About thirty instructions: too big to copy at -O2, small enough at -O3.
    let program = "fn mid(a: int, b: int) -> int {
    c := a * b + a - b
    d := c * 3 - a * 2 + b
    e := d / 3 + c % 5
    e * 2 + d - c + a * b - e / 7
}
t := 0
for i in 1..50 {
    t = t + mid(i, i + 1)
}
print!(\"{t}\")
";
    // Not always bigger: -O3 also removes checks and unrolls, and leaves stop paths alone. It is
    // a different program that prints the same thing.
    let (two, three) = (btb_at(&dir, program, "-O2"), btb_at(&dir, program, "-O3"));
    assert_ne!(two, three);
    assert_eq!(prints_at(&dir, program, "-O2"), prints_at(&dir, program, "-O3"));
}

#[test]
fn o3_loop_hoisting_keeps_the_output() {
    let dir = scratch("o3-licm");
    let program = "fn main!() {
    a := 7
    b := 11
    total := 0
    for i in 0..30 {
        for j in 0..i {
            total = total + a * b + 3 + i * j
            if j % 7 == 3 { total = total - a * b }
        }
        print!(\"row {i} {total}\")
    }
    k := 0
    while k < 5 {
        print!(\"k={k} {a * b - 3}\")
        k = k + 1
    }
}
main!()
";
    let base = prints_at(&dir, program, "-O0");
    assert!(base.0.contains("k=4 74"), "{base:?}");
    for level in ["-O1", "-O2", "-O3"] {
        assert_eq!(prints_at(&dir, program, level), base, "{level}");
    }
}

#[test]
fn o3_range_proofs_keep_every_stop_and_every_result() {
    let dir = scratch("o3-ranges");
    let programs = [
        // Bounded: none of these can overflow, so none may stop.
        "t := 0\nfor i in 0..200 {\n    a := i & 255\n    b := i & 1023\n    t = t + a * b - (i + 1) + (a - b)\n}\nprint!(\"{t}\")\n",
        // The counter stops the program on the eighth step, and the message names that line.
        "x := 9223372036854775800\nfor i in 0..20 {\n    x = x + 1\n    print!(\"{i} {x}\")\n}\n",
        "x := -9223372036854775800\nfor i in 0..20 {\n    x = x - 1\n    print!(\"{i} {x}\")\n}\n",
        // A sum, a difference and a product of two values that can be large.
        "a := 4611686018427387904\nb := a\nprint!(\"{a - 1 + b}\")\nprint!(\"{a + b}\")\n",
        "a := 4611686018427387904\nfor i in 1..4 {\n    print!(\"{a * i}\")\n}\n",
        "a := 3037000500\nprint!(\"{a * (a - 1)}\")\nprint!(\"{a * a}\")\n",
        // A loop that reads one past the end of a list.
        "xs := [1, 2, 3]\nt := 0\nfor i in 0..4 {\n    t = t + xs[i]\n}\nprint!(\"{t}\")\n",
        // A loop whose bound is the smallest int: nothing runs, nothing stops.
        "t := 0\nfor i in 0..(-9223372036854775807 - 1) {\n    t = t + i\n}\nprint!(\"{t}\")\n",
    ];
    for (n, program) in programs.iter().enumerate() {
        let base = prints_at(&dir, program, "-O0");
        for level in ["-O2", "-O3"] {
            assert_eq!(prints_at(&dir, program, level), base, "program {n} at {level}\n{program}");
        }
    }
    // The stop is still a stop, with its message, at -O3.
    let (_, stopped) = prints_at(&dir, programs[1], "-O3");
    assert!(stopped.contains("integer overflow"), "{stopped}");
    let (_, bounds) = prints_at(&dir, programs[6], "-O3");
    assert!(bounds.contains("index"), "{bounds}");
}

#[test]
fn o3_unrolled_loops_stop_where_the_loop_would() {
    let dir = scratch("o3-unroll");
    let programs = [
        // Stops on the third pass: same message, same line.
        "x := 9223372036854775805\nfor i in 0..6 {\n    x = x + 1\n    print!(\"{i} {x}\")\n}\n",
        "for i in 0..5 {\n    if i == 3 { continue }\n    for j in 0..3 {\n        print!(\"{i}{j}\")\n    }\n}\n",
        "i := 0\nt := 1\nwhile i < 7 {\n    t = t * 3 + i\n    i = i + 1\n}\nprint!(\"{t} {i}\")\n",
        "for i in 0..8 {\n    if i == 5 { break }\n    print!(\"{i}\")\n}\nprint!(\"after\")\n",
        "xs := [1, 2, 3]\nfor i in 0..4 {\n    print!(\"{xs[i]}\")\n}\n",
        "fn f(n: int) -> int {\n    t := 0\n    for i in 0..4 { t = t + n * i }\n    t\n}\nprint!(\"{f(3)} {f(-2)} {f(4611686018427387904)}\")\n",
    ];
    for (n, program) in programs.iter().enumerate() {
        let base = prints_at(&dir, program, "-O0");
        for level in ["-O2", "-O3"] {
            assert_eq!(prints_at(&dir, program, level), base, "program {n} at {level}\n{program}");
        }
    }
    let (_, stopped) = prints_at(&dir, programs[0], "-O3");
    assert!(stopped.contains(":3: integer overflow"), "{stopped}");
    // The loop really was rewritten.
    assert_ne!(btb_at(&dir, programs[2], "-O2"), btb_at(&dir, programs[2], "-O3"));
}

// ---- found by the 2.0 playtest ----------------------------------------------------------------

/// Writes `source` and asks `bt` about it.
fn bt_on(dir: &Path, source: &str, args: &[&str]) -> (Option<i32>, String, String) {
    std::fs::write(dir.join("t.bt"), source).unwrap();
    let out = run(dir, BT, args);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    let dir = scratch("nest");
    let deep = [
        format!("x: {}int{} := []\n", "[".repeat(100_000), "]".repeat(100_000)),
        format!("x := {}true\n", "not ".repeat(100_000)),
        format!("x: {{int: {}int{}}} := {{}}\n", "{int: ".repeat(100_000), "}".repeat(100_000)),
    ];
    for source in deep {
        let (code, _, err) = bt_on(&dir, &source, &["check", "t.bt"]);
        assert_eq!(code, Some(1), "{err}");
        assert!(err.contains("nested too deeply"), "{err}");
    }
}

#[test]
fn a_byte_order_mark_is_ignored() {
    let dir = scratch("bom");
    std::fs::write(dir.join("m.bt"), "\u{feff}fn one() -> int { 1 }\n").unwrap();
    let (code, out, err) = bt_on(&dir, "\u{feff}import \"m\"\nprint! m.one()\n", &["run", "t.bt"]);
    assert_eq!((code, out.as_str()), (Some(0), "1\n"), "{err}");
}

#[test]
fn a_name_is_not_bound_twice_at_once() {
    let dir = scratch("dups");
    for source in [
        "fn f(a: int, a: int) -> int { a }\nprint! f(1, 2)\n",
        "f := fn(a: int, a: int) -> int { a }\nprint! f(1, 2)\n",
        "enum E { P(int, int) }\nmatch E.P(1, 2) { P(x, x) => print! x }\n",
    ] {
        let (code, _, err) = bt_on(&dir, source, &["check", "t.bt"]);
        assert_eq!(code, Some(1), "{source}");
        assert!(err.contains("twice"), "{err}");
    }
}

#[test]
fn nan_does_not_unsort_the_other_floats() {
    let dir = scratch("nan");
    let source = "xs := [2.0, 0.0 / 0.0, 1.0, -1.0, 0.0, 0.0 / 0.0, -3.0]\nsort(xs)\nprint! xs\n";
    let (_, out, err) = bt_on(&dir, source, &["run", "t.bt"]);
    assert_eq!(out, "[-3.0, -1.0, 0.0, 1.0, 2.0, nan, nan]\n", "{err}");
}

#[test]
fn values_compare_by_what_they_hold() {
    let dir = scratch("equal");
    let source = r#"
type P { n: int, tags: [str], at: (float, bool) }
enum T { L, N(T, int, T) }
a := P { n: 1, tags: ["x"], at: (1.5, true) }
b := P { n: 1, tags: ["x"], at: (1.5, true) }
print! a == b, a != b
b.tags.push("y")
print! a == b, a != b
print! [1, 2] == [1, 2], [1, 2] == [1], [[true]] == [[true]], [true] == [false]
print! (1, "a") == (1, "a"), (1, "a") == (1, "b")
print!({"k": 1, "j": 2} == {"j": 2, "k": 1}, {"k": 1} == {"k": 2}, {1: "a"} == {2: "a"})
x := T.N(T.L, 3, T.L)
print! x == T.N(T.L, 3, T.L), x == T.N(T.L, 4, T.L), x != T.L, x == x
e: [int] := []
print! e == [], [0.0 / 0.0] == [0.0 / 0.0]
opts: [int?] := [1, none]
same: [int?] := [1, none]
print! opts == same
"#;
    let want = "true false\nfalse true\ntrue false true false\ntrue false\ntrue false false\ntrue false true true\ntrue false\ntrue\n";
    for args in [&["run", "t.bt"][..], &["run", "--interpret", "t.bt"]] {
        let (_, out, err) = bt_on(&dir, source, args);
        assert_eq!(out, want, "{err}");
    }
    let (code, _, err) = bt_on(&dir, "fs := [fn() -> int { 1 }]\nprint! fs == fs\n", &["check", "t.bt"]);
    assert_eq!(code, Some(1), "{err}");
}

#[test]
fn a_closed_pipe_ends_quietly() {
    use std::process::Stdio;
    let dir = scratch("pipe");
    std::fs::write(dir.join("t.bt"), "for i in 0..200000 { print! i }\n").unwrap();
    for args in [&["help"][..], &["run", "t.bt"], &["run", "--interpret", "t.bt"]] {
        let mut child = Command::new(BT).args(args).current_dir(&dir).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        drop(child.stdout.take());
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("panicked") && !err.contains("crashed"), "{args:?}: {err}");
    }
}

/// A program that has used threads watches for the end of their stacks. Any other fault still ends it as before.
#[cfg(unix)]
#[test]
fn a_fault_that_is_no_deep_recursion_keeps_its_signal() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    let dir = scratch("fault");
    let threads = "fn f(n: int) -> int { if n < 1 { 0 } else { f(n - 1) + 1 } }\nprint! sum(each i in 0..2000 -> f(1))\n";
    std::fs::write(dir.join("t.bt"), format!("{threads}print! len(input!())\n")).unwrap();
    ok(run(&dir, BT, &["build", "t.bt", "-o", "t"]));
    let bus = if cfg!(target_os = "macos") { 10 } else { 7 };
    for (name, number) in [("-BUS", bus), ("-SEGV", 11)] {
        let mut child =
            Command::new(dir.join("t")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "2000\n");
        ok(run(&dir, "kill", &[name, &child.id().to_string()]));
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.signal(), Some(number), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    }
    if cfg!(target_os = "macos") {
        let null = format!("extern \"libSystem\" \"_strlen\" fn length(at: int) -> int\n{threads}print! length(0)\n");
        std::fs::write(dir.join("null.bt"), null).unwrap();
        ok(run(&dir, BT, &["build", "null.bt", "-o", "null"]));
        let out = run(&dir, dir.join("null").to_str().unwrap(), &[]);
        assert_eq!(out.status.signal(), Some(11), "{}", String::from_utf8_lossy(&out.stderr));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn input_is_never_dropped_in_silence() {
    let dir = scratch("extra");
    for args in [&["check", "t.bt", "other.bt"][..], &["build", "t.bt", "--btb", "--polyglot"]] {
        let (code, _, err) = bt_on(&dir, "print! 1\n", args);
        assert_eq!(code, Some(1), "{args:?}: {err}");
    }
}

#[test]
fn a_library_cannot_take_a_name_from_the_c_headers() {
    let dir = scratch("cnames");
    for name in ["div", "abs", "labs", "sin", "strlen", "printf", "getline"] {
        let (code, _, err) = bt_on(&dir, &format!("export fn {name}(x: int) -> int {{ x }}\n"), &["build", "t.bt", "--lib"]);
        assert_eq!(code, Some(1), "{name}");
        assert!(err.contains("C library"), "{err}");
    }
}

#[test]
fn a_one_file_script_can_be_read_back() {
    let dir = scratch("polyback");
    let source = "print! \"hello from one file\"\n";
    let (code, _, err) = bt_on(&dir, source, &["build", "t.bt", "--polyglot", "-o", "p.cmd"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(ok(run(&dir, BT, &["decompile", "p.cmd"])), source);
    let report = ok(run(&dir, BT, &["inspect", "p.cmd"]));
    assert!(report.contains("one-file script") && report.contains("linux-x64") && report.contains("windows-x64"), "{report}");
}

/// Windows gives stack memory a page at a time, so a function with more than a page of variables
/// touches each page on the way down.
#[test]
fn a_frame_larger_than_a_page_runs() {
    let dir = scratch("big-frame");
    let mut source = String::from("fn id(x: int) -> int { x }\n");
    for i in 0..1200 {
        source += &format!("v{i} := id({i})\n");
    }
    source += "total := 0\n";
    for i in 0..1200 {
        source += &format!("total += v{i}\n");
    }
    source += "print! total\n";
    std::fs::write(dir.join("t.bt"), source).unwrap();
    assert_eq!(ok(run(&dir, BT, &["run", "t.bt"])), "719400\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(not(any(feature = "windows-arm64", all(windows, target_arch = "aarch64"))))]
#[test]
fn windows_arm64_has_to_be_added() {
    let dir = scratch("arm-added");
    std::fs::write(dir.join("t.bt"), "print! 1\n").unwrap();
    let bt = |args: &[&str]| std::process::Command::new(BT).args(args).current_dir(&dir).env("BT_HOME", dir.join("home")).env_remove("CARGO_HOME").output().unwrap();
    let refused = bt(&["build", "t.bt", "--target", "windows-arm64"]);
    assert!(!refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("bt feature add windows-arm64"), "{refused:?}");
    ok(bt(&["build", "t.bt", "--polyglot", "-o", "p.cmd"]));
    let script = std::fs::read_to_string(dir.join("p.cmd")).unwrap();
    assert!(script.contains("#<windows-x64>") && !script.contains("\n#<windows-arm64>\n"));

    // Once added, the build is handed to the copy that was installed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let folder = dir.join("home/features").join(env!("CARGO_PKG_VERSION")).join("windows-arm64");
        std::fs::create_dir_all(&folder).unwrap();
        let copy = folder.join("bt-feature-windows-arm64");
        std::fs::write(&copy, "#!/bin/sh\necho \"added: $*\"\n").unwrap();
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(ok(bt(&["build", "t.bt", "--target", "windows-arm64"])), "added: build t.bt --target windows-arm64\n");
        assert_eq!(ok(bt(&["run", "t.bt"])), "1\n", "other commands stay here");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_is_there_for_every_command_and_names_every_feature() {
    let bt = |args: &[&str]| std::process::Command::new(BT).args(args).output().unwrap();
    for command in ["run", "build", "check", "decompile", "add", "translate", "feature"] {
        let out = ok(bt(&[command, "--help"]));
        assert!(out.contains("bt build FILE") && out.contains("windows-arm64)"), "{command}: {out}");
    }
    let list = ok(std::process::Command::new(BT).args(["feature", "list"]).env("BT_HOME", scratch("help-list")).output().unwrap());
    let starts: Vec<_> = list.lines().map(|l| l.find("not ").or_else(|| l.find("built ")).or_else(|| l.find("installed"))).collect();
    assert!(starts.windows(2).all(|w| w[0] == w[1]), "columns: {list}");
}

/// A `.btb` with two bytes changed used to be read as altered code, and could loop forever.
#[test]
fn a_damaged_btb_is_refused() {
    let dir = scratch("damaged");
    ok(run(&dir, BT, &["build", &source("hello.bt"), "-o", "p.btb"]));
    assert_eq!(ok(run(&dir, BT, &["p.btb"])), ok(run(&dir, BT, &["run", &source("hello.bt")])));
    let mut bytes = std::fs::read(dir.join("p.btb")).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x55;
    bytes[middle + 1] ^= 0xAA;
    std::fs::write(dir.join("bad.btb"), &bytes).unwrap();
    for args in [&["run", "--interpret", "bad.btb"][..], &["bad.btb"], &["decompile", "bad.btb"]] {
        let o = run(&dir, BT, args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("damaged"), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_mistyped_command_is_answered_shortly() {
    let run = |command: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_bt")).args([command, "x.bt"]).env("NO_COLOR", "1").output().unwrap();
        assert!(!o.status.success());
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let said = run("biuld");
    assert!(said.contains("did you mean 'build'?") && said.lines().count() <= 3, "{said}");
    assert!(!run("zzzzzz").contains("did you mean"));
}

/// The far too long list has to be refused before any memory is asked for: a system that promises
/// everything would swap until it stops.
#[test]
fn slices_and_filled_lists_stop_where_they_should() {
    let dir = scratch("fill-stops");
    for (program, said) in [
        ("n := -1\nprint! [0; n]\n", "p.bt:2: a list cannot have a length of -1"),
        ("n := 0\nprint! [str(n); n - 5]\n", "p.bt:2: a list cannot have a length of -5"),
        ("print! len([0; 9000000000000000000])\n", "out of memory"),
        // the index is checked before the value is worked out, as for numbers
        ("rows := [[1]]\nrows[1] += if true { push(rows, [2]); [3] } else { [4] }\n", "p.bt:2: index 1 is out of bounds (length 1)"),
        ("print! [1, 2][1..5]\n", "p.bt:1: slice 1..5 is outside length 2"),
        ("print! \"abc\"[4..]\n", "p.bt:1: slice 4..3 is outside length 3"),
    ] {
        std::fs::write(dir.join("p.bt"), program).unwrap();
        for flags in [&["run", "p.bt"][..], &["run", "--interpret", "p.bt"], &["run", "-O3", "p.bt"]] {
            let o = run(&dir, env!("CARGO_BIN_EXE_bt"), flags);
            let err = String::from_utf8_lossy(&o.stderr).into_owned();
            assert!(!o.status.success() && err.contains(said), "{program}{flags:?}: {err}");
        }
    }
}

/// Each thread writes its message in pieces, so only the first one that stops may write.
#[test]
fn threads_that_stop_together_give_one_message() {
    let dir = std::env::temp_dir().join(format!("bt-one-message-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let stops = "fn f(n: int) -> int { 10 / (n % 7) }\nprint! \"before\"\nprint! each i in 0..2000 -> f(i)\n";
    let index = "xs := [1, 2, 3]\nprint! \"before\"\nprint! each i in 0..2000 -> xs[i / 1000 + 3]\n";
    for (name, source, want) in [("stops", stops, "stops.bt:1: division by zero\n"), ("index", index, "index.bt:3: index ")] {
        std::fs::write(dir.join(format!("{name}.bt")), source).unwrap();
        let program = dir.join(format!("{name}.exe"));
        let built = Command::new(env!("CARGO_BIN_EXE_bt")).args(["build", &format!("{name}.bt"), "-o"]).arg(&program).current_dir(&dir).output().unwrap();
        assert!(built.status.success(), "{built:?}");
        for _ in 0..40 {
            let out = Command::new(&program).output().unwrap();
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(said.starts_with(want) && said.lines().count() == 1 && said.matches(".bt:").count() == 1, "{said}");
            assert_eq!((String::from_utf8_lossy(&out.stdout).replace('\r', ""), out.status.code()), ("before\n".into(), Some(1)));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Rust prints the fewest digits that read back as the same number. So must `print!`, in its own form, and `float(...)`
/// must read them back.
#[test]
fn decimals_are_printed_and_read_exactly() {
    let dir = scratch("exact-decimals");
    let want = |x: f64| {
        if x.is_nan() {
            return "nan".to_string();
        }
        if x.is_infinite() || x == 0.0 {
            return format!("{x:?}");
        }
        let shortest = format!("{x:e}");
        // A tie goes to the even digit, as in Python. Rust does that only when it is told how many digits to write.
        let places = shortest.split_once('e').unwrap().0.split_once('.').map_or(0, |d| d.1.len());
        let even = format!("{x:.places$e}");
        let text = if even.parse() == Ok(x) { even } else { shortest };
        let (digits, exp) = text.split_once('e').unwrap();
        if x.abs() >= 1.0e15 || x.abs() < 1.0e-4 {
            return format!("{digits}{}e{exp}", if digits.contains('.') { "" } else { ".0" });
        }
        let places = (places as i32 - exp.parse::<i32>().unwrap()).max(1) as usize;
        let plain = format!("{x:.places$}");
        if plain.parse() == Ok(x) { plain } else { format!("{x}") }
    };
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    // Every power of two, where the gap below is half the gap above, and its neighbours.
    let mut all: Vec<f64> = (0..2047u64).flat_map(|e| [(e << 52).wrapping_sub(1), e << 52, (e << 52) + 1]).chain((0..52).map(|k| 1 << k)).map(f64::from_bits).collect();
    all.extend((-330..=308).map(|k| format!("1e{k}").parse::<f64>().unwrap()));
    all.extend((0..4000).map(|_| f64::from_bits(random())));
    all.extend((0..4000).map(|_| (random() >> 11) as f64 / 2f64.powi((random() % 80) as i32)));
    all.extend((0..4000).map(|_| (random() % 1_000_000_000) as f64 / 10f64.powi((random() % 14) as i32)));
    all.extend([0.1 + 0.2, 1.0 / 3.0, 999999999999999.9, 1.0e15, 0.0001, 0.00009999999999999999, 0.015625, 0.015624999999999998, f64::MAX, f64::MIN_POSITIVE, f64::INFINITY, f64::NAN]);
    let all: Vec<f64> = all.iter().flat_map(|x| [*x, -*x]).collect();
    // Texts that no float prints as: long ones, some of them right between two floats, and very long ones.
    let mut texts: Vec<String> = [
        "9007199254740993", "9007199254740993.0000000000000000000000001", "9007199254740992.9999999999", "1.00000000000000011102230246251565404236316680908203125",
        "1.00000000000000011102230246251565404236316680908203124", "2.4703282292062327e-324", "2.4703282292062328e-324", "1.7976931348623158e308",
        "1.7976931348623159e308", "123456789012345678901234567890", "0.000000000000000000000000000001234567890123456789e-280", "1e400", "1e-400", "00000000000000000000000000001.5", "0e999",
        "2.2250738585072011e-308", "8.5", "4503599627370497.5", "4503599627370496.5",
    ]
    .map(String::from)
    .to_vec();
    texts.push(format!("{:.1074}", f64::from_bits(1)));
    texts.push(format!("0.5{}1", "0".repeat(900)));
    texts.push(format!("9007199254740993.{}1", "0".repeat(900)));
    // Exponents that a long run of zeros cancels, and ones that do not fit in a word.
    let zeros = "0".repeat(100_000);
    texts.extend([format!("0.{zeros}1e100001"), format!("-0.{zeros}25e100002"), format!("1{zeros}e-100001"), format!("0.{zeros}1e99999")]);
    texts.extend(["0e99999999999999999999", "1e99999999999999999999", "-1e-99999999999999999999", "1e18446744073709551617", "1e00000000000000000000005"].map(String::from));
    texts.extend((0..3000).map(|_| format!("{}.{}e{}", random() % 1000, random(), (random() % 650) as i64 - 335)));
    texts.extend((0..2000).map(|_| format!("{}.{:017}", random() % 1000, random() % 100_000_000_000_000_000)));
    let lines = |v: Vec<String>| v.join("\n") + "\n";
    std::fs::write(dir.join("bits"), lines(all.iter().map(|x| (x.to_bits() as i64).to_string()).collect())).unwrap();
    std::fs::write(dir.join("texts"), lines(texts.clone())).unwrap();
    std::fs::write(
        dir.join("p.bt"),
        "for l in lines(read!(\"bits\")) { x := frombits(int(l))\n s := str(x)\n print! s, x - x != 0.0 or bits(float(s)) == bits(x) }\nfor l in lines(read!(\"texts\")) { print! bits(float(l)) }\n",
    )
    .unwrap();
    let got = ok(run(&dir, BT, &["run", "p.bt"]));
    let mut got = got.lines();
    for x in &all {
        assert_eq!(got.next().unwrap(), format!("{} true", want(*x)), "{:#x}", x.to_bits());
    }
    for t in &texts {
        assert_eq!(got.next().unwrap(), (t.parse::<f64>().unwrap().to_bits() as i64).to_string(), "{t}");
    }
}

/// The last digit is right at points that people know, and at the edges.
#[test]
fn well_known_angles_are_exact() {
    let dir = scratch("angles");
    let source = "print! atan(1.0) * 4.0, acos(-1.0), acos(0.0) * 2.0, exp(1.0), exp(-1.0), acos(0.5), asin(0.5)
print! atan2(1.0, -5.0e-324), atan2(-1.0, -5.0e-324), atan2(1.0, 5.0e-324), atan2(0.0, -1.0), atan2(1.7e308, 1.7e308), atan2(5.0e-324, 5.0e-324)
print! atan(5.0e-324), asin(-5.0e-324), atan(-0.0), atan(1.0 / 0.0), atan2(1.0 / 0.0, -1.0), asin(1.0), asin(-1.0)
print! atan2(5.0e-324, 1.5e-323), atan2(1.5e-323, 5.0e-324), atan2(1.0e-323, 1.5e-323), atan2(5.0e-324, -1.5e-323)
";
    std::fs::write(dir.join("p.bt"), source).unwrap();
    let want = "3.141592653589793 3.141592653589793 3.141592653589793 2.718281828459045 0.36787944117144233 1.0471975511965979 0.5235987755982989
1.5707963267948966 -1.5707963267948966 1.5707963267948966 3.141592653589793 0.7853981633974483 0.7853981633974483
5.0e-324 -5.0e-324 -0.0 1.5707963267948966 1.5707963267948966 1.5707963267948966 -1.5707963267948966
0.3217505543966422 1.2490457723982544 0.5880026035475675 2.819842099193151
";
    assert_eq!(ok(run(&dir, BT, &["run", "p.bt"])), want);
}
