//! Golden tests for error messages: every `tests/errors/NAME.bt` is checked with `bt check`, and what
//! it prints must equal `NAME.txt`. A message that changes fails here until the saved text is
//! updated on purpose: `BLESS=1 cargo test --test errors` rewrites every `.txt`.

use std::path::Path;
use std::process::Command;

#[test]
fn every_bad_program_says_what_was_saved() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/errors");
    let bless = std::env::var_os("BLESS").is_some();
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.unwrap().file_name().to_str()?.strip_suffix(".bt").map(String::from)).collect();
    names.sort();
    assert!(!names.is_empty());
    let mut wrong = Vec::new();
    for name in &names {
        let o = Command::new(env!("CARGO_BIN_EXE_bt")).args(["check", &format!("{name}.bt")]).current_dir(&dir).env("NO_COLOR", "1").output().unwrap();
        assert!(!o.status.success(), "{name}.bt is supposed to be wrong");
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        let saved = dir.join(format!("{name}.txt"));
        if bless {
            std::fs::write(&saved, &said).unwrap();
        } else if std::fs::read_to_string(&saved).unwrap_or_default() != said {
            wrong.push(format!("--- {name}\nsaved:\n{}\nnow:\n{said}", std::fs::read_to_string(&saved).unwrap_or_default()));
        }
    }
    assert!(wrong.is_empty(), "{}\nIf the change is on purpose: BLESS=1 cargo test --test errors", wrong.join("\n"));
}

#[test]
fn a_character_you_cannot_see_is_written_out() {
    let dir = std::env::temp_dir().join(format!("bt-errors-control-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nul.bt"), "print! 1\0print! 2\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_bt")).args(["check", "nul.bt"]).current_dir(&dir).env("NO_COLOR", "1").output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success() && said.contains("unexpected character '\\0'"), "{said}");
    assert!(!o.stderr.contains(&0), "a raw NUL is still in what bt said");
    let _ = std::fs::remove_dir_all(&dir);
}
