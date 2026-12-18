//! The Rust translator: what it reads, what it refuses, and (with `rustc`) what it translates.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FEATURE: &str = env!("CARGO_BIN_EXE_bt-feature-rust");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-rust-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn translate(dir: &Path, file: &Path) -> Output {
    Command::new(FEATURE).args(["translate", "--out"]).arg(dir.join("out")).arg(file).output().unwrap()
}

fn json_of(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rust_programs").join(name)
}

#[test]
fn every_form_of_the_syntax_is_read() {
    let dir = scratch("syntax");
    let o = translate(&dir, &fixture("syntax.rs"));
    let out = json_of(&o);
    // Reading is what is tested here: nothing in the fixture is refused for its syntax.
    assert!(!out.contains("syntax this translator does not read"), "{out} {}", String::from_utf8_lossy(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Each snippet, the construct the translator must name, and the line it is on.
const REFUSED: [(&str, &str, u32); 19] = [
    ("fn main() {\n    unsafe { let x = 1; }\n}\n", "unsafe", 2),
    ("fn f(x: Box<dyn Fn(i32) -> i32>) {}\nfn main() {}\n", "dyn Trait", 1),
    ("async fn f() {}\nfn main() {}\n", "async", 1),
    ("use std::rc::Rc;\nfn main() { let a = Rc::new(1); }\n", "Rc", 1),
    ("fn main() {\n    let a: f32 = 1.0;\n}\n", "f32", 2),
    ("fn main() {\n    let a: u128 = 1;\n}\n", "u128", 2),
    ("#[derive(serde::Serialize)]\nstruct S;\nfn main() {}\n", "derive(serde::Serialize)", 1),
    ("extern \"C\" { fn abs(x: i32) -> i32; }\nfn main() {}\n", "extern block", 1),
    ("static mut N: i32 = 0;\nfn main() {}\n", "static mut", 1),
    ("fn main() {\n    let p = &1 as *const i32;\n}\n", "raw pointer", 2),
    ("fn f() -> impl Iterator<Item = i32> { 0..3 }\nfn main() {}\n", "impl Trait in return position", 1),
    ("use std::sync::Mutex;\nfn main() {}\n", "Mutex", 1),
    ("fn main() {\n    thread_it!();\n}\n", "the macro thread_it!", 2),
    // What only the translation itself finds.
    ("use std::io::{BufRead, BufReader};\nfn main() {\n    for x in BufReader::new(std::fs::File::open(\"a\").unwrap()).split(b',') {}\n}\n", "splitting a file at anything but", 3),
    ("fn main() {\n    let mut it = [1].iter().peekable();\n}\n", "an iterator kept in a variable", 2),
    ("fn main() {\n    let mut n = 0;\n    let mut f = || n += 1;\n    f();\n}\n", "a stored closure that changes a variable it captured", 3),
    ("fn main() {\n    let x = std::fs::remove_file(\"a\");\n}\n", "std::fs", 2),
    ("use std::collections::VecDeque;\nfn main() {\n    let q: VecDeque<i32> = VecDeque::new();\n}\n", "VecDeque", 3),
    ("fn main() {\n    for i in [1].iter().zip((1..).map(|x| x)) {}\n}\n", "an iterator that never ends", 2),
];

#[test]
fn what_is_outside_the_subset_is_refused_by_name_with_its_line() {
    for (i, (src, construct, line)) in REFUSED.iter().enumerate() {
        let dir = scratch(&format!("refuse{i}"));
        let file = dir.join("x.rs");
        std::fs::write(&file, src).unwrap();
        let o = translate(&dir, &file);
        let out = json_of(&o);
        assert_eq!(o.status.code(), Some(1), "{construct}: {out} {}", String::from_utf8_lossy(&o.stderr));
        assert!(out.contains(construct), "{construct} not named in {out}");
        assert!(out.contains(&format!("\"line\":{line}")), "{construct} not at line {line}: {out}");
        assert!(!dir.join("out").join("x.bt").exists(), "{construct}: a refused file was written");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// What a real crate does, as small programs: each is read and translated, with nothing refused.
#[test]
fn what_crates_write_around_their_code_is_read() {
    let cases = [
        // Items that are not built here are not read, so what they use is not refused.
        ("cfg_off", "#[cfg(test)]\nmod tests {\n    unsafe fn f() {}\n    fn g() { let p = &1 as *const i32; }\n}\n#[cfg(feature = \"never\")]\ncompile_error!(\"no\");\n#[cfg(feature = \"never\")]\nunsafe impl<#[may_dangle] T> Drop for S<T> { fn drop(&mut self) {} }\npub fn one() -> i64 { 1 }\n"),
        // A lifetime binder, a closure attribute, and `<<` at the front of generic arguments.
        ("binders", "pub fn f<T>(x: T) -> i64 where for<'a> &'a T: Sized { 1 }\npub fn g(v: Vec<i64>) -> i64 { v.iter().fold(0, #[inline] |a, b| a + b) }\npub struct W<A, B> { a: A, b: B }\npub fn h(w: W<Vec<<Vec<i64> as Clone>::Output>, i64>) -> i64 { 1 }\n"),
    ];
    for (name, src) in cases {
        let dir = scratch(name);
        let file = dir.join("x.rs");
        std::fs::write(&file, src).unwrap();
        let o = translate(&dir, &file);
        let out = json_of(&o);
        let refused = out.split("\"refused\":").nth(1).unwrap_or("");
        if name == "cfg_off" {
            assert!(o.status.success() && refused.starts_with("[]"), "{name}: {out}");
        } else {
            // Read, then refused for what it is, not for its spelling.
            assert!(!out.contains("syntax this translator does not read"), "{name}: {out}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn a_module_can_name_its_file_with_path_or_cfg_attr() {
    let dir = scratch("path");
    std::fs::write(dir.join("lib.rs"), "#[cfg_attr(not(feature = \"x\"), path = \"other.rs\")]\nmod m;\n#[path = \"third.rs\"]\nmod t;\npub fn f() -> i64 { m::one() + t::two() }\n").unwrap();
    std::fs::write(dir.join("other.rs"), "pub fn one() -> i64 { 1 }\n").unwrap();
    std::fs::write(dir.join("third.rs"), "pub fn two() -> i64 { 2 }\n").unwrap();
    let o = translate(&dir, &dir.join("lib.rs"));
    let out = json_of(&o);
    assert!(o.status.success() && out.contains("\"refused\":[]"), "{out} {}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(dir.join("out/lib.bt")).unwrap_or_default();
    assert!(text.contains("fn m_one") && text.contains("fn t_two"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Writes `files` under a new folder `crate/src`, translates `src/lib.rs`, and gives the report and the output.
fn crate_of(name: &str, files: &[(&str, &str)]) -> (Output, String, PathBuf) {
    let dir = scratch(name);
    for (file, text) in files {
        let at = dir.join("src").join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    std::fs::write(dir.join("outside.rs"), "pub fn leaked() -> i64 { 9 }\n").unwrap();
    let o = translate(&dir, &dir.join("src/lib.rs"));
    let out = std::fs::read_to_string(dir.join("out/lib.bt")).unwrap_or_default();
    (o, out, dir)
}

#[test]
fn a_path_attribute_cannot_leave_the_crate_folder() {
    for (name, attr) in [("up", "../outside.rs"), ("absolute", "/etc/hostname")] {
        let (o, out, dir) = crate_of(name, &[("lib.rs", &format!("#[path = \"{attr}\"]\nmod m;\npub fn f() -> i64 {{ 1 }}\n"))]);
        let said = json_of(&o);
        assert_eq!(o.status.code(), Some(1), "{name}: {said}");
        assert!(said.contains("inside the crate"), "{name}: {said}");
        assert!(!out.contains("leaked"), "{name}: the file outside was read");
        std::fs::remove_dir_all(&dir).unwrap();
    }
    // A `..` that stays inside is fine, and so is a file named through a `cfg_attr`.
    let (o, out, dir) = crate_of("within", &[("lib.rs", "mod a;\npub fn f() -> i64 { a::g() }\n"), ("a/mod.rs", "#[path = \"../b.rs\"]\nmod b;\npub fn g() -> i64 { b::h() }\n"), ("b.rs", "pub fn h() -> i64 { 3 }\n")]);
    assert!(o.status.success() && out.contains("fn b_h"), "{} {out}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The crate root named as `lib.rs` from inside its folder, and a `#[path]` that is a link out of it.
#[test]
fn the_crate_folder_is_known_for_a_bare_root_and_links_do_not_lead_out() {
    let dir = scratch("bare");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("outside.rs"), "pub fn leaked() -> i64 { 9 }\n").unwrap();
    let outside = dir.join("outside.rs");
    std::fs::write(dir.join("src/lib.rs"), format!("#[path = \"{}\"]\nmod m;\npub fn f() -> i64 {{ 1 }}\n", outside.display().to_string().replace('\\', "/"))).unwrap();
    let run = || Command::new(FEATURE).current_dir(dir.join("src")).args(["translate", "--out", "../out", "lib.rs"]).output().unwrap();
    let o = run();
    assert_eq!(o.status.code(), Some(1), "{}", json_of(&o));
    assert!(json_of(&o).contains("inside the crate"), "{}", json_of(&o));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, dir.join("src/link.rs")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "#[path = \"link.rs\"]\nmod m;\npub fn f() -> i64 { 1 }\n").unwrap();
        let o = run();
        assert_eq!(o.status.code(), Some(1), "{}", json_of(&o));
        assert!(!std::fs::read_to_string(dir.join("out/lib.bt")).unwrap_or_default().contains("leaked"));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn path_attributes_follow_inline_modules_and_stop_at_cycles() {
    // `mod inline { #[path = "other.rs"] mod m; }` is `inline/other.rs`; an inline `#[path = "alt"]` renames the folder.
    let (o, out, dir) = crate_of("inline", &[("lib.rs", "mod inline {\n    #[path = \"other.rs\"]\n    pub mod m;\n}\n#[path = \"alt\"]\nmod renamed {\n    #[path = \"deep.rs\"]\n    pub mod d;\n}\npub fn f() -> i64 { inline::m::one() + renamed::d::two() }\n"), ("inline/other.rs", "pub fn one() -> i64 { 1 }\n"), ("other.rs", "pub fn one() -> i64 { 100 }\n"), ("alt/deep.rs", "pub fn two() -> i64 { 2 }\n")]);
    assert!(o.status.success() && out.contains("// from inline/other.rs") && !out.contains("// from other.rs") && out.contains("fn m_one") && out.contains("// from alt/deep.rs") && out.contains("fn d_two"), "{} {out}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
    // In a file that is not `lib.rs`, `foo.rs`, the folder is `foo/inline`.
    let (o, out, dir) = crate_of("inline_foo", &[("lib.rs", "mod foo;\npub fn f() -> i64 { foo::g() }\n"), ("foo.rs", "mod inline {\n    #[path = \"other.rs\"]\n    pub mod m;\n}\npub fn g() -> i64 { inline::m::one() }\n"), ("foo/inline/other.rs", "pub fn one() -> i64 { 1 }\n"), ("inline/other.rs", "pub fn one() -> i64 { 100 }\n")]);
    assert!(o.status.success() && out.contains("// from foo/inline/other.rs"), "{} {out}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
    // A module that loads itself is refused, not followed for ever.
    let (o, _, dir) = crate_of("cycle", &[("lib.rs", "#[path = \"lib.rs\"]\nmod again;\npub fn f() -> i64 { 1 }\n")]);
    assert!(json_of(&o).contains("load each other"), "{}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cfg_is_honoured_wherever_it_can_be_written() {
    // A `cfg` that a `cfg_attr` makes false removes the module before its file is read.
    let (o, _, dir) = crate_of("cfg_attr_false", &[("lib.rs", "#[cfg_attr(all(), cfg(any()), path = \"missing.rs\")]\nmod m;\npub fn f() -> i64 { 1 }\n")]);
    assert!(o.status.success(), "{}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
    // A constant whose value has braces in it is skipped whole.
    let (o, _, dir) = crate_of("const_braces", &[("lib.rs", "#[cfg(any())]\nconst X: i64 = {1} + 2;\n#[cfg(any())]\npub(crate) static Y: [i64; 1] = { [3] };\npub fn f() -> i64 { 1 }\n")]);
    assert!(o.status.success(), "{}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
    // On an expression it would change what the program computes, so it is refused, not dropped.
    let (o, _, dir) = crate_of("cfg_expr", &[("lib.rs", "pub fn f() -> i64 { [#[cfg(any())] 1, 2][0] }\n")]);
    assert!(json_of(&o).contains("a #[cfg] on an expression"), "{}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_file_name_with_a_line_break_stays_in_its_comment() {
    let (_, _, dir) = crate_of("newline", &[("lib.rs", "#[path = \"x\\nINJECT.rs\"]\nmod m;\npub fn f() -> i64 { m::g() }\n")]);
    // The escape in the source is a real line break in the name; make the file that has one.
    std::fs::write(dir.join("src/x\nINJECT.rs"), "pub fn g() -> i64 { 1 }\n").unwrap();
    let o = translate(&dir, &dir.join("src/lib.rs"));
    let out = std::fs::read_to_string(dir.join("out/lib.bt")).unwrap_or_default();
    assert!(o.status.success() && out.contains("INJECT"), "{} {out}", json_of(&o));
    assert!(!out.lines().any(|l| l.starts_with("INJECT")), "{out}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Every program under `tests/rust_programs/run`, and the comparison programs, built by `rustc` and
/// by way of BackTape: the same output, and both succeed or both fail.
#[test]
fn translations_print_what_rustc_builds_print() {
    if Command::new("rustc").arg("--version").output().is_err() {
        assert!(std::env::var_os("BT_REQUIRE_RUSTC").is_none(), "rustc is required and missing");
        eprintln!("skipped: no rustc");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut programs: Vec<PathBuf> = std::fs::read_dir(fixture("run")).unwrap().map(|e| e.unwrap().path()).collect();
    programs.extend(["fib", "sieve", "mandel", "strings", "collatz", "words", "lines"].map(|n| root.join(format!("benches/compare/{n}.rs"))));
    programs.sort();
    let mut wrong = Vec::new();
    for file in &programs {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let dir = scratch(&format!("run-{name}"));
        // What the programs that read files read: a carriage return, an empty line, no last newline.
        let data = "alpha\r\nbeta\n\ngamma data\nthe last one";
        std::fs::write(dir.join("data.txt"), data).unwrap();
        std::fs::write(dir.join("big.txt"), data.repeat(3)).unwrap();
        let o = translate(&dir, file);
        if !o.status.success() {
            wrong.push(format!("{name}: {}{}", json_of(&o), String::from_utf8_lossy(&o.stderr)));
            continue;
        }
        let exe = dir.join(format!("native{}", std::env::consts::EXE_SUFFIX));
        let built = Command::new("rustc")
            .args(["--edition", "2024", "-O", "-C", "overflow-checks=on", "-A", "warnings", "-o"])
            .arg(&exe)
            .arg(file)
            .output()
            .unwrap();
        assert!(built.status.success(), "{name}: {}", String::from_utf8_lossy(&built.stderr));
        let want = Command::new(&exe).current_dir(&dir).output().unwrap();
        let got = Command::new(env!("CARGO_BIN_EXE_bt")).arg("run").arg(dir.join("out").join(format!("{name}.bt"))).current_dir(&dir).output().unwrap();
        if want.stdout != got.stdout || want.status.success() != got.status.success() {
            wrong.push(format!(
                "{name}: rustc ({}) printed\n{}\nthe translation ({}) printed\n{}\n{}",
                want.status,
                String::from_utf8_lossy(&want.stdout),
                got.status,
                String::from_utf8_lossy(&got.stdout),
                String::from_utf8_lossy(&got.stderr),
            ));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(wrong.is_empty(), "{} of {} differ:\n{}", wrong.len(), programs.len(), wrong.join("\n\n"));
}

#[test]
fn a_library_exports_its_text_functions_and_names_what_it_cannot() {
    let dir = scratch("library");
    let file = dir.join("lib.rs");
    std::fs::write(&file, "pub fn size(a: impl AsRef<str>) -> usize { a.as_ref().len() }\npub fn same<T: PartialEq>(a: T, b: T) -> bool { a == b }\n").unwrap();
    let o = translate(&dir, &file);
    assert!(o.status.success(), "{}{}", json_of(&o), String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(dir.join("out/lib.bt")).unwrap();
    assert!(text.contains("fn size(a: str) -> int") && text.contains("// Not translated, because they are generic: same."), "{text}");

    std::fs::write(&file, "pub fn same<T: PartialEq>(a: T, b: T) -> bool { a == b }\n").unwrap();
    let o = translate(&dir, &file);
    assert!(json_of(&o).contains("every public function is generic (the first is same)"), "{}", json_of(&o));
    std::fs::remove_dir_all(&dir).unwrap();
}
