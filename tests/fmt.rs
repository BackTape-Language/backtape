//! `bt fmt`: the standard layout, and that it never changes a program.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-fmt-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `bt fmt -` on a text.
fn fmt(text: &str) -> Output {
    let mut child = Command::new(BT).args(["fmt", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn formatted(text: &str) -> String {
    let o = fmt(text);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

/// Every `.bt` file directly in `dir`.
fn programs(dir: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(root().join(dir)).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "bt")).collect();
    found.sort();
    found
}

#[test]
fn a_messy_file_becomes_the_saved_text() {
    let dir = root().join("tests/fmt");
    let got = formatted(&std::fs::read_to_string(dir.join("messy.bt")).unwrap());
    let saved = dir.join("messy.expected.bt");
    if std::env::var_os("BLESS").is_some() {
        std::fs::write(&saved, &got).unwrap();
    }
    assert_eq!(got, std::fs::read_to_string(&saved).unwrap(), "If the change is on purpose: BLESS=1 cargo test --test fmt");
}

#[test]
fn formatting_twice_is_formatting_once_and_the_program_is_the_same() {
    let dir = scratch("same");
    let mut all = programs("examples");
    all.extend(programs("tests/programs"));
    assert!(all.len() > 15);
    for file in all {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&file).unwrap();
        let once = formatted(&text);
        assert_eq!(formatted(&once), once, "{name}: a second formatting changed it");
        // `bt same` says whether the two are one program after both are put in the same form. Files
        // that import look for their modules beside them, so those are only formatted.
        if !text.lines().any(|l| l.starts_with("import ")) {
            let copy = dir.join(&name);
            std::fs::write(&copy, &once).unwrap();
            let o = Command::new(BT).arg("same").arg(&file).arg(&copy).output().unwrap();
            assert!(String::from_utf8_lossy(&o.stdout).contains("identical"), "{name}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn files_are_rewritten_and_check_only_says_which_would_change() {
    let dir = scratch("files");
    let (messy, tidy) = (dir.join("messy.bt"), dir.join("tidy.bt"));
    std::fs::write(&messy, "x:=1\n").unwrap();
    std::fs::write(&tidy, "x := 1\n").unwrap();
    let check = Command::new(BT).args(["fmt", "--check"]).arg(&tidy).arg(&messy).output().unwrap();
    assert_eq!(check.status.code(), Some(1));
    let said = String::from_utf8_lossy(&check.stdout);
    assert!(said.contains("messy.bt") && !said.contains("tidy.bt"), "{said}");
    assert_eq!(std::fs::read_to_string(&messy).unwrap(), "x:=1\n", "--check writes nothing");
    assert_eq!(Command::new(BT).args(["fmt", "--check"]).arg(&tidy).status().unwrap().code(), Some(0));
    assert!(Command::new(BT).arg("fmt").arg(&messy).status().unwrap().success());
    assert_eq!(std::fs::read_to_string(&messy).unwrap(), "x := 1\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_that_does_not_read_is_left_as_it_is() {
    let dir = scratch("broken");
    let file = dir.join("broken.bt");
    std::fs::write(&file, "x:=1\ny := \"open\n").unwrap();
    let o = Command::new(BT).arg("fmt").arg(&file).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(said.contains("broken.bt:2:6: error: string is not closed"), "{said}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x:=1\ny := \"open\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_is_not_code_is_kept() {
    // A first line, comments (also after code), and another language's block exactly as written.
    let text = "#!/usr/bin/env bt\n// top\nx:=1   // one\nrust! {\n    fn f(x: i64) -> i64 {   x+1 }\n        // odd   spacing }\n}   // after\n// last\n";
    let got = formatted(text);
    assert_eq!(got, "#!/usr/bin/env bt\n// top\nx := 1 // one\nrust! {\n    fn f(x: i64) -> i64 {   x+1 }\n        // odd   spacing }\n}   // after\n// last\n");
    // A comment that was set apart keeps its column when the code allows it.
    assert_eq!(formatted("a := 1        // far\n"), "a := 1        // far\n");
    // Line endings and a byte order mark are the file's own.
    assert_eq!(formatted("\u{feff}x:=1\r\ny:=2\r\n"), "\u{feff}x := 1\r\ny := 2\r\n");
    // Blank lines: none at the start, one at most between, one line break at the end.
    assert_eq!(formatted("\n\nx := 1\n\n\n\ny := 2\n\n\n"), "x := 1\n\ny := 2\n");
    assert_eq!(formatted(""), "");
}

#[test]
fn spaces_that_mean_something_stay() {
    // `f(x)` and `f (x)`, `xs[0]`, `print! -x`, and `<` that may close a type are not touched.
    for same in ["f(x)\n", "f (x)\n", "print! xs[0]\n", "print! -x\n", "ok := a<b\n", "p: Pair<int> := q\n"] {
        assert_eq!(formatted(same), same);
    }
    assert_eq!(formatted("z:=a-b*2\n"), "z := a - b * 2\n");
    assert_eq!(formatted("m:={\"a\":1,\"b\":2}\n"), "m := { \"a\": 1, \"b\": 2 }\n");
}

#[cfg(unix)]
#[test]
fn a_rewrite_keeps_the_mode_and_the_link_and_leaves_no_other_file() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = scratch("keep");
    let real = dir.join("real.bt");
    let link = dir.join("link.bt");
    std::fs::write(&real, "x:=1\n").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&real, &link).unwrap();
    assert!(Command::new(BT).arg("fmt").arg(&link).status().unwrap().success());
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "x := 1\n");
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_means_the_bt_files_below_it_and_not_packages_or_build_output() {
    let dir = scratch("folder");
    for (file, text) in [("a.bt", "x   :=   1\n"), ("sub/b.bt", "y := 2\n"), ("bt_modules/c.bt", "z   := 3\n"), ("target/d.bt", "w   := 4\n"), (".hidden/e.bt", "v   := 5\n")] {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), text).unwrap();
    }
    // Only a.bt would change: sub/b.bt is already tidy and the others are not looked at.
    let o = Command::new(BT).args(["fmt", "--check"]).arg(&dir).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).replace('\\', "/");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(said.contains("a.bt") && !said.contains("sub/b.bt") && !said.contains("c.bt") && !said.contains("d.bt") && !said.contains("e.bt"), "{said}");
    let o = Command::new(BT).arg("fmt").arg(&dir).output().unwrap();
    assert!(o.status.success(), "{o:?}");
    assert_eq!(std::fs::read_to_string(dir.join("a.bt")).unwrap(), "x := 1\n");
    assert_eq!(std::fs::read_to_string(dir.join("bt_modules/c.bt")).unwrap(), "z   := 3\n");
}
