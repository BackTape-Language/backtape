//! EZwrap: `.ez` files become plain BackTape, and plain BackTape is left as it is.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn bt(args: &[&Path]) -> Output {
    Command::new(BT).args(args).output().unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-ezwrap-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

/// Each rule has a pair: the `.ez` file and the plain BackTape it must become. Both must also do the same.
#[test]
fn each_rule_gives_the_expected_plain_backtape_and_the_same_output() {
    for name in ["effects", "variables", "words"] {
        let (ez, plain) = (root().join(format!("tests/ezwrap/{name}.ez")), root().join(format!("tests/ezwrap/{name}.bt")));
        let wrapped = stdout(&bt(&[Path::new("ezwrap"), &ez]));
        assert_eq!(wrapped, std::fs::read_to_string(&plain).unwrap(), "{name}");
        // Rewriting the result again changes nothing.
        let again = scratch(name).join("again.bt");
        std::fs::write(&again, &wrapped).unwrap();
        assert_eq!(stdout(&bt(&[Path::new("ezwrap"), &again])), wrapped, "{name} twice");
        assert_eq!(stdout(&bt(&[Path::new("run"), &ez])), stdout(&bt(&[Path::new("run"), &plain])), "{name} output");
    }
}

/// A program that is already plain BackTape comes out as it went in, so the rules are safe to leave on.
#[test]
fn plain_backtape_is_left_alone() {
    let mut checked = 0;
    for folder in ["tests/programs", "examples", "benches"] {
        let mut files: Vec<PathBuf> = std::fs::read_dir(root().join(folder)).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "bt")).collect();
        files.sort();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            assert_eq!(stdout(&bt(&[Path::new("ezwrap"), &file])), text, "{}", file.display());
            checked += 1;
        }
    }
    assert!(checked > 20, "only {checked} programs were found");
}

/// A mistake is shown against the `.ez` text, in the `.ez` columns, though the compiler read other text.
#[test]
fn a_mistake_points_at_the_ez_line_and_column() {
    let file = scratch("error").join("bad.ez");
    std::fs::write(&file, "def hi(n: int) { print nope + n }\ntotal = 0\nx = 1 + \"a\"\n").unwrap();
    let o = bt(&[Path::new("check"), &file]);
    assert_eq!(o.status.code(), Some(1));
    let said = String::from_utf8_lossy(&o.stderr).replace('\\', "/");
    let said = said.lines().map(|l| l.split_once("bad.ez").map_or(l.to_string(), |(_, rest)| format!("bad.ez{rest}"))).collect::<Vec<_>>().join("\n");
    assert!(said.contains("bad.ez:1:24: error: 'nope' does not exist\n  def hi(n: int) { print nope + n }\n                         ^^^^\n"), "{said}");
    assert!(said.contains("bad.ez:3:7: error: both sides must have the same type"), "{said}");
    assert!(said.contains("  x = 1 + \"a\"\n        ^\n"), "{said}");
}

/// A name the program makes itself is not taken for the I/O name; the compiler then says how to write it.
#[test]
fn a_function_the_file_defines_beats_the_io_name_of_the_same_spelling() {
    let file = scratch("own").join("own.ez");
    std::fs::write(&file, "fn read(n: int) -> int { n + 1 }\nprint read(1)\n").unwrap();
    let plain = stdout(&bt(&[Path::new("ezwrap"), &file]));
    assert_eq!(plain, "fn read(n: int) -> int { n + 1 }\nprint! read(1)\n");
    assert_eq!(stdout(&bt(&[Path::new("run"), &file])), "2\n");
}

/// `-o` writes a file, and never over the file it reads.
#[test]
fn the_output_goes_to_a_file_when_asked_and_never_over_the_input() {
    let dir = scratch("out");
    let (ez, out) = (dir.join("a.ez"), dir.join("a.bt"));
    std::fs::write(&ez, "print \"hi\"\n").unwrap();
    assert!(bt(&[Path::new("ezwrap"), &ez, Path::new("-o"), &out]).status.success());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "print! \"hi\"\n");
    let o = bt(&[Path::new("ezwrap"), &ez, Path::new("-o"), &ez]);
    assert!(!o.status.success());
    assert_eq!(std::fs::read_to_string(&ez).unwrap(), "print \"hi\"\n");
}

/// A function of a file this one imports, written without its `!`, gets it, and so do the functions that call it.
#[test]
fn a_call_into_an_imported_file_gets_its_bang() {
    let dir = scratch("modules");
    std::fs::write(dir.join("tally.bt"), "fn say!(w: str) { print! w }\nfn twice(n: int) -> int { n * 2 }\n").unwrap();
    let main = dir.join("main.ez");
    std::fs::write(&main, "import \"tally\"\ndef hello() {\n    tally.say(\"hi\")\n}\nprint tally.twice(4)\nhello()\n").unwrap();
    let plain = stdout(&bt(&[Path::new("ezwrap"), &main]));
    assert_eq!(plain, "import \"tally\"\nfn hello!() {\n    tally.say!(\"hi\")\n}\nprint! tally.twice(4)\nhello!()\n");
    assert_eq!(stdout(&bt(&[Path::new("run"), &main])), "8\nhi\n");
}

/// `bt test` reads `.ez` files.
/// Names that belong to a loop or to a closure without types are not variables of the code around them.
#[test]
fn names_of_loops_and_short_closures_stay_inside() {
    let file = scratch("inside").join("p.ez");
    for (ez, prints) in [
        ("xs = [\"a\", \"b\"]\nfor i, x in xs { print \"{i} {x}\" }\nx = 5\ni = 6\nprint x, i\n", "0 a\n1 b\n5 6\n"),
        ("for i, read in [\"a\"] { print read }\n", "a\n"),
        ("xs = [3, 1, 2]\nsort(xs, fn(a, b) { a > b })\na = 7\nprint xs, a\n", "[3, 2, 1] 7\n"),
        ("y = 100\nbig = filter([1, 2, 3], fn(x) {\n    y = x * 2\n    y > 2\n})\nprint big, y\n", "[2, 3] 100\n"),
        ("y = 100\nbig = filter([1, 2, 3], fn(x) -> bool {\n    y = x * 2\n    y > 2\n})\nprint big, y\n", "[2, 3] 100\n"),
        ("print filter([\"a\", \"b\"], fn(read) { read == \"a\" })\n", "[\"a\"]\n"),
        ("fn go(fs: [fn(int) -> int], x: int) -> int { fs[0](x) }\nx = 2\nprint go([fn(a) { a * x }], 4)\n", "8\n"),
    ] {
        std::fs::write(&file, ez).unwrap();
        let o = bt(&[Path::new("run"), &file]);
        assert_eq!(stdout_of(&o), prints, "{ez}{}", String::from_utf8_lossy(&o.stderr));
    }
}

#[test]
fn bt_test_reads_ez_files() {
    let file = scratch("tools").join("sums.ez");
    std::fs::write(&file, "def test_adds() { assert(1 + 1 == 2, \"sum\") }\n\ndef test_prints() {\n    print \"x\"\n}\n").unwrap();
    let o = bt(&[Path::new("test"), &file]);
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && said.contains("ok      test_adds") && said.contains("ok      test_prints") && !said.contains("test_prints!"), "{said}{}", String::from_utf8_lossy(&o.stderr));
}

/// `bt fmt` lays out `.ez` files like `.bt` files: same words, same output, a second run changes nothing, and a
/// folder means its `.ez` files too.
#[test]
fn bt_fmt_formats_ez_files() {
    let dir = scratch("fmt");
    let file = dir.join("messy.ez");
    let messy = "def  add( a:int,b:int )->int{\n  a+b\n}\ntotal=0\nfor n in 0..4 {\ntotal=total+add(n,1)\n}\n\n\n\nprint \"total {total}\"\n";
    std::fs::write(&file, messy).unwrap();
    let before = stdout(&bt(&[Path::new("run"), &file]));
    let o = bt(&[Path::new("fmt"), Path::new("--check"), &dir]);
    assert_eq!(o.status.code(), Some(1), "--check names a file that would change: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    stdout(&bt(&[Path::new("fmt"), &dir]));
    let tidy = std::fs::read_to_string(&file).unwrap();
    assert_eq!(tidy, "def add(a: int, b: int) -> int {\n    a + b\n}\ntotal = 0\nfor n in 0..4 {\n    total = total + add(n, 1)\n}\n\nprint \"total {total}\"\n");
    assert_eq!(stdout(&bt(&[Path::new("run"), &file])), before);
    assert_eq!(bt(&[Path::new("fmt"), Path::new("--check"), &file]).status.code(), Some(0));
}

/// An `.ez` file can import another `.ez` file (and a `.bt` one): the module's I/O functions get their `!` at
/// the call, two modules that import each other stop, and a mistake inside a module names the `.ez` file.
#[test]
fn an_ez_file_can_import_an_ez_module() {
    let dir = scratch("ezmodules");
    std::fs::write(dir.join("geom.ez"), "def double(n: int) -> int { n * 2 }\n").unwrap();
    std::fs::write(dir.join("speak.ez"), "import \"geom\"\ndef say(s: str) { print \"{s} {geom.double(2)}\" }\n").unwrap();
    std::fs::write(dir.join("shapes.bt"), "fn area(w: int, h: int) -> int { w * h }\n").unwrap();
    let main = dir.join("main.ez");
    std::fs::write(&main, "import \"speak\"\nimport \"geom\"\nimport \"shapes\"\nspeak.say(\"hi\")\nprint geom.double(21), shapes.area(2, 3)\n").unwrap();
    assert_eq!(stdout(&bt(&[Path::new("run"), &main])), "hi 4\n42 6\n");
    // The plain BackTape of main calls the module's function with its `!`.
    assert!(stdout(&bt(&[Path::new("ezwrap"), &main])).contains("speak.say!(\"hi\")"));

    std::fs::write(dir.join("a.ez"), "import \"b\"\ndef one() -> int { 1 }\n").unwrap();
    std::fs::write(dir.join("b.ez"), "import \"a\"\ndef two() -> int { 2 }\n").unwrap();
    let cycle = dir.join("cycle.ez");
    std::fs::write(&cycle, "import \"a\"\nprint a.one()\n").unwrap();
    assert_eq!(stdout(&bt(&[Path::new("run"), &cycle])), "1\n");

    std::fs::write(dir.join("bad.ez"), "def f(n: int) -> int {\n    n + \"x\"\n}\n").unwrap();
    let broken = dir.join("broken.ez");
    std::fs::write(&broken, "import \"bad\"\nprint bad.f(1)\n").unwrap();
    let o = bt(&[Path::new("run"), &broken]);
    assert!(!o.status.success());
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(said.contains("bad.ez:2:"), "{said}");

    // A mistake in a module is shown against the module's `.ez` text: its column, and no `!` in the line.
    std::fs::write(dir.join("quiet.ez"), "def f() {\n    print missing\n}\n").unwrap();
    let quiet = dir.join("quiet_main.ez");
    std::fs::write(&quiet, "import \"quiet\"\nquiet.f()\n").unwrap();
    let said = String::from_utf8_lossy(&bt(&[Path::new("check"), &quiet]).stderr).into_owned();
    assert!(said.contains("quiet.ez:2:11: error: 'missing' does not exist") && said.contains("\n      print missing\n            ^^^^^^^"), "{said}");
}

/// The example in `examples/` builds and runs.
#[test]
fn the_example_runs() {
    let said = stdout(&bt(&[Path::new("run"), &root().join("examples/easy.ez")]));
    assert!(said.contains("hello, EZwrap!") && said.contains("best score: 9"), "{said}");
}

/// A new name that is spelled like an I/O name is a variable (`read = 5`), and a function written with its
/// `!` can be called without it.
#[test]
fn a_new_variable_named_like_io_stays_and_a_declared_bang_covers_bare_calls() {
    let dir = scratch("review");
    let file = dir.join("r.ez");
    std::fs::write(&file, "read = 5\nprint read\ndef emit!() { print! \"hello\" }\ndef again() { emit() }\nagain()\n").unwrap();
    let plain = stdout(&bt(&[Path::new("ezwrap"), &file]));
    assert_eq!(plain, "read := 5\nprint! read\nfn emit!() { print! \"hello\" }\nfn again!() { emit!() }\nagain!()\n");
    assert_eq!(stdout(&bt(&[Path::new("run"), &file])), "5\nhello\n");
}

/// Errors in an `.ez` file talk the way the file does: no `!` on names, `=` and not `:=`, and a name made
/// inside a block is said to be gone after it.
#[test]
fn errors_in_an_ez_file_are_said_in_ez_spelling() {
    let dir = scratch("spelling");
    let said = |name: &str, text: &str| {
        std::fs::write(dir.join(name), text).unwrap();
        let o = Command::new(BT).current_dir(&dir).args(["run", name]).output().unwrap();
        assert!(!o.status.success());
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let gone = said("gone.ez", "if 1 < 2 {\n    status = \"yes\"\n}\nprint status\n");
    assert!(gone.contains("make it first with 'status = ...'") && gone.contains("make it before the block"), "{gone}");
    assert!(!gone.contains(":="), "{gone}");
    let outer = said("outer.ez", "rate = 0.1\ndef tax(price: float) -> float { price * rate }\nprint tax(2.0)\n");
    assert!(outer.contains("a function cannot see a variable made outside it") && !outer.contains("before the block"), "{outer}");
    let file = said("file.ez", "append \"notes.txt\", \"x\"\n");
    assert!(file.contains("with f = append path"), "{file}");
    assert!(!file.contains("append!"), "{file}");
}

/// A file opened with `with` is read with `lines(f)`: the `!` goes on it, since a file is not text.
#[test]
fn lines_of_an_opened_file_gets_its_bang() {
    let dir = scratch("handle");
    std::fs::write(dir.join("notes.txt"), "alpha\nbeta\n").unwrap();
    std::fs::write(dir.join("h.ez"), "with f = open \"notes.txt\" {\n    for line in lines(f) { print \"line: {line}\" }\n}\ntext = \"a\\nb\"\nprint len(lines(text))\n").unwrap();
    let plain = Command::new(BT).current_dir(&dir).args(["ezwrap", "h.ez"]).output().unwrap();
    assert!(stdout(&plain).contains("lines!(f)") && stdout(&plain).contains("len(lines(text))"), "{}", stdout(&plain));
    let o = Command::new(BT).current_dir(&dir).args(["run", "h.ez"]).output().unwrap();
    assert_eq!(stdout(&o), "line: alpha\nline: beta\n2\n");
}

/// `for x in lines("notes.txt")` reads the file, on the same lines; `lines(text)` of a variable is still the text.
#[test]
fn lines_of_a_quoted_path_in_a_for_loop_reads_that_file() {
    let dir = scratch("path");
    std::fs::write(dir.join("notes.txt"), "alpha\nbeta\n\ngamma").unwrap();
    let ez = "total = 0\nfor line in lines(\"notes.txt\") {\n    if line == \"gamma\" { break }\n    total += len(line)\n}\nprint \"total {total}\"\ntext = \"x\\ny\"\nfor t in lines(text) { print \"text: {t}\" }\nfor m in lines(\"missing.txt\") { print m }\n";
    std::fs::write(dir.join("p.ez"), ez).unwrap();
    let plain = stdout(&Command::new(BT).current_dir(&dir).args(["ezwrap", "p.ez"]).output().unwrap());
    assert_eq!(plain.lines().count(), ez.lines().count(), "no line is added or removed:\n{plain}");
    assert!(plain.contains("with ez_file_1 := open!(\"notes.txt\") { for line in lines!(ez_file_1) {") && plain.contains("for t in lines(text)"), "{plain}");
    let o = Command::new(BT).current_dir(&dir).args(["run", "p.ez"]).output().unwrap();
    assert_eq!(stdout_of(&o), "total 9\ntext: x\ntext: y\n");
    // A file that is not there stops the program at the line of the loop, as in plain BackTape.
    assert!(String::from_utf8_lossy(&o.stderr).contains("p.ez:9: cannot open 'missing.txt'"), "{}", String::from_utf8_lossy(&o.stderr));
}

fn stdout_of(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}
