//! `bt new`, `bt completions` and `bt clean`.

use std::path::PathBuf;
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-qol-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bt(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(BT).args(args).current_dir(dir).env("NO_COLOR", "1").output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\r', "")
}

#[test]
fn a_new_project_runs_and_passes_its_own_test() {
    let dir = scratch("new");
    let made = bt(&dir, &["new", "demo"]);
    assert!(made.status.success(), "{made:?}");
    for file in ["main.bt", "bt.toml", "README.md"] {
        assert!(dir.join("demo").join(file).is_file(), "{file} is missing");
    }
    let ran = bt(&dir.join("demo"), &["run", "main.bt"]);
    assert_eq!(text(&ran.stdout), "Hello, world!\n", "{ran:?}");
    let tested = bt(&dir.join("demo"), &["test"]);
    assert!(tested.status.success() && text(&tested.stdout).contains("1 test: 1 passed"), "{tested:?}");
    // The starter is already in the standard layout, and `bt add` can use its bt.toml.
    assert!(bt(&dir.join("demo"), &["fmt", "--check", "main.bt"]).status.success());
}

#[test]
fn bt_new_never_writes_into_what_is_there_and_checks_the_name() {
    let dir = scratch("new-refuse");
    std::fs::create_dir(dir.join("taken")).unwrap();
    std::fs::write(dir.join("taken").join("mine.txt"), "keep").unwrap();
    let refused = bt(&dir, &["new", "taken"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stderr).contains("already exists"), "{refused:?}");
    assert_eq!(std::fs::read_to_string(dir.join("taken").join("mine.txt")).unwrap(), "keep");
    assert!(!dir.join("taken").join("main.bt").exists());
    for bad in ["", "-x", ".hidden", "a/b", "a b"] {
        let o = bt(&dir, &["new", bad]);
        assert_eq!(o.status.code(), Some(1), "{bad:?}");
    }
    assert_eq!(bt(&dir, &["new"]).status.code(), Some(1));
}

#[test]
fn completions_name_every_command_and_the_scripts_parse() {
    let dir = scratch("completions");
    for shell in ["bash", "zsh", "fish"] {
        let o = bt(&dir, &["completions", shell]);
        let script = text(&o.stdout);
        assert!(o.status.success() && script.contains("build") && script.contains("completions") && script.contains("target"), "{shell}: {o:?}");
    }
    // fish takes one letter after -s, so -O0 must be an old-style option.
    let fish = String::from_utf8_lossy(&bt(&dir, &["completions", "fish"]).stdout).into_owned();
    assert!(fish.contains("-o O0") && !fish.contains("-s O0"), "{fish}");
    assert_eq!(bt(&dir, &["completions", "powershell"]).status.code(), Some(1));
    assert_eq!(bt(&dir, &["completions"]).status.code(), Some(1));
    // Where the shell is installed, it must at least read what we print.
    if cfg!(unix) {
        for (shell, flag) in [("bash", "-n"), ("zsh", "-n")] {
            let script = bt(&dir, &["completions", shell]).stdout;
            let Ok(mut child) = Command::new(shell).arg(flag).stdin(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn() else { continue };
            use std::io::Write;
            child.stdin.take().unwrap().write_all(&script).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{shell} does not read its script: {}", text(&out.stderr));
        }
    }
}

#[test]
fn clean_removes_the_cache_and_old_temporary_folders_and_nothing_else() {
    let dir = scratch("clean");
    let (home, temp) = (dir.join("home"), dir.join("temp"));
    std::fs::create_dir_all(home.join("cache/inline")).unwrap();
    std::fs::write(home.join("cache/inline/a.bt"), vec![b'x'; 3000]).unwrap();
    std::fs::create_dir_all(home.join("features")).unwrap();
    // `bt-PID-TIME`: a time of 1 nanosecond after 1970 is far over an hour old; a time far ahead is not.
    std::fs::create_dir_all(temp.join("bt-4242-1")).unwrap();
    std::fs::write(temp.join("bt-4242-1/leftover"), vec![b'y'; 2000]).unwrap();
    let young = format!("bt-4242-{}", u64::MAX);
    std::fs::create_dir_all(temp.join(&young)).unwrap();
    std::fs::create_dir_all(temp.join("not-ours")).unwrap();
    let run = || {
        Command::new(BT)
            .arg("clean")
            .env("BT_HOME", &home)
            .env("TMPDIR", &temp)
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .output()
            .unwrap()
    };
    let first = run();
    let said = text(&first.stdout);
    assert!(first.status.success(), "{first:?}");
    assert!(said.contains("inline-translation cache (3 KB)") && said.contains("1 old temporary folder (2 KB)") && said.contains("freed 5 KB"), "{said}");
    assert!(!home.join("cache/inline").exists() && !temp.join("bt-4242-1").exists());
    assert!(home.join("features").is_dir() && temp.join(&young).is_dir() && temp.join("not-ours").is_dir(), "something that was not ours went");
    assert!(text(&run().stdout).contains("nothing to clean"));
}
