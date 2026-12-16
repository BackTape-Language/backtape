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
const REFUSED: [(&str, &str, u32); 13] = [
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
