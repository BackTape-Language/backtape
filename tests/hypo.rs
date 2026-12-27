//! Hyper-O from the command line. What needs the feature runs with `cargo test --features hypo`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

/// An empty folder of this test's own, with a small program in it.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-hypo-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.bt"), "export fn twice(n: int) -> int { n * 2 }\nprint! twice(21)\n").unwrap();
    std::fs::write(dir.join("lib.bt"), "export fn twice(n: int) -> int { n * 2 }\n").unwrap();
    dir
}

/// Runs `bt` with a home of its own, so that nothing installed on this computer takes part.
fn bt(dir: &Path, args: &[&str]) -> Output {
    Command::new(BT).args(args).current_dir(dir).env("BT_HOME", dir.join("home")).output().unwrap()
}

fn fails(dir: &Path, args: &[&str]) -> String {
    let out = bt(dir, args);
    assert!(!out.status.success(), "{args:?} should fail");
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn a_missing_choice_or_file_is_explained() {
    let dir = scratch("explained");
    let cases: [(&[&str], &str); 6] = [
        (&["build", "--hypo"], "--hypo needs a choice: 1, 2, 3, several such as 1+2, or all"),
        (&["build", "--hypo", "p.bt"], "--hypo needs a choice"),
        (&["build", "--hypo", "1"], "put quotes around \"1&2\", or write 1+2"),
        (&["build", "--hypo", "1", "-O2", "p.bt"], "--hypo starts from -O3 and cannot be combined with -O2"),
        (&["build", "-O3", "p.bt", "--hypero", "1"], "--hypo starts from -O3 and cannot be combined with -O3"),
        (&["run", "--hypo", "1", "p.bt"], "--hypo goes with bt build"),
    ];
    for (args, want) in cases {
        let said = fails(&dir, args);
        assert!(said.contains(want), "{args:?}: {said}");
    }
}

#[test]
#[cfg(not(feature = "hypo"))]
fn without_the_feature_it_says_how_to_get_it() {
    let dir = scratch("install");
    for flag in ["--hypo", "--hypero"] {
        for parts in ["1", "2", "all"] {
            let said = fails(&dir, &["build", flag, parts, "p.bt", "-o", "p"]);
            assert!(said.contains("run `bt feature add hypo`"), "{said}");
            assert!(!dir.join("p").exists());
        }
    }
}

#[cfg(feature = "hypo")]
mod with_the_feature {
    use super::*;

    fn ok(dir: &Path, args: &[&str]) -> String {
        let out = bt(dir, args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn a_build_says_its_parts_and_verifies() {
        let dir = scratch("verifies");
        let kinds: [(&[&str], &str); 6] = [
            (&[], "prog.exe"),
            (&["--strip"], "prog.exe"),
            (&["--btb"], "prog.btb"),
            (&["--lib", "--mirror"], if cfg!(windows) { "p.dll" } else { "libp.so" }),
            (&["--python"], "p.so"),
            (&["--target", "wasm"], "p.wasm"),
        ];
        for (flags, name) in kinds {
            let source = if flags.contains(&"--lib") { "lib.bt" } else { "p.bt" };
            let build = |out: &str| {
                std::fs::create_dir_all(dir.join(out).parent().unwrap()).unwrap();
                ok(&dir, &[&["build", "--hypo", "1", source, "-o", out], flags].concat());
                std::fs::read(dir.join(out)).unwrap()
            };
            let (first, second) = (format!("a/{name}"), format!("b/{name}"));
            assert!(build(&first) == build(&second), "{flags:?}: two builds differ");
            let said = ok(&dir, &["inspect", &first]);
            assert!(said.contains("optimisation: -O3, Hyper-O 1\n"), "{flags:?}: {said}");
            ok(&dir, &["verify", &first, source]);
        }
    }

    #[test]
    fn a_build_without_the_flag_has_no_record() {
        let dir = scratch("plain");
        ok(&dir, &["build", "-O3", "p.bt", "-o", "plain"]);
        assert!(ok(&dir, &["inspect", "plain"]).contains("optimisation: -O3\n"));
    }

    #[test]
    fn a_part_that_is_not_there_yet_is_refused() {
        let dir = scratch("later");
        let said = fails(&dir, &["build", "--hypo", "1+3", "p.bt", "-o", "p"]);
        assert!(said.contains("does not have part 3 yet; it has 1"), "{said}");
    }
}
