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

    /// Every choice this version has. A new part adds its combinations here.
    const CHOICES: [&str; 1] = ["1"];

    /// What the program prints, what it says when it stops, and its exit code.
    type Said = (String, String, Option<i32>);

    fn said(mut command: Command, dir: &Path) -> Said {
        let o = command.current_dir(dir).output().unwrap();
        (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned(), o.status.code())
    }

    /// Builds `source` with `flags`, natively and as a `.btb`, and runs both in `at`.
    fn both(dir: &Path, source: &Path, flags: &[&str], at: &Path) -> [Said; 2] {
        let (exe, btb) = (dir.join("n.exe"), dir.join("n.btb"));
        for out in [&exe, &btb] {
            ok(dir, &[&["build", source.to_str().unwrap(), "-o", out.to_str().unwrap()], flags].concat());
        }
        let mut interpreted = Command::new(BT);
        interpreted.arg("run").arg("--interpret").arg(&btb);
        [said(Command::new(&exe), at), said(interpreted, at)]
    }

    fn copy_folder(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for file in std::fs::read_dir(from).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()) {
            std::fs::copy(&file, to.join(file.file_name().unwrap())).unwrap();
        }
    }

    fn same_as_unoptimised(dir: &Path, source: &Path, at: &Path) -> Said {
        let want = both(dir, source, &["-O0"], at);
        for choice in CHOICES {
            assert_eq!(both(dir, source, &["--hypo", choice], at), want, "{} with --hypo {choice}", source.display());
        }
        want.into_iter().next().unwrap()
    }

    #[test]
    fn every_program_prints_the_same_with_every_choice() {
        let dir = scratch("programs");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let files: Vec<PathBuf> = ["tests/programs", "examples"]
            .iter()
            .flat_map(|folder| std::fs::read_dir(root.join(folder)).unwrap().map(|e| e.unwrap().path()))
            .filter(|f| f.extension().is_some_and(|e| e == "bt"))
            .collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        // Four at a time, each in a folder of its own: most of the time is spent starting programs.
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let (dir, files, next) = (dir.join(worker.to_string()), &files, &next);
                std::fs::create_dir_all(&dir).unwrap();
                scope.spawn(move || {
                    // Some programs read or write files beside them, so each worker runs in a copy.
                    for folder in ["programs", "examples"] {
                        copy_folder(&root.join(if folder == "programs" { "tests/programs" } else { folder }), &dir.join(folder));
                    }
                    while let Some(file) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let (out, _, _) = same_as_unoptimised(&dir, file, &dir.join(file.parent().unwrap().file_name().unwrap()));
                        if let Ok(want) = std::fs::read_to_string(file.with_extension("out")) {
                            assert_eq!(out.replace("\r\n", "\n"), want.replace("\r\n", "\n"), "{}", file.display());
                        }
                    }
                });
            }
        });
        let count = files.len();
        assert!(count > 20, "only {count} programs were found");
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

/// The normal `bt` gives the work to the installed copy, here a script that says what it was asked.
#[cfg(all(unix, not(feature = "hypo")))]
mod handing_over {
    use super::*;

    const VERSION: &str = env!("CARGO_PKG_VERSION");

    fn stand_in(dir: &Path, name: &str) {
        use std::os::unix::fs::PermissionsExt;
        let folder = dir.join("home/features").join(VERSION).join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join(format!("bt-feature-{name}"));
        std::fs::write(&program, format!("#!/bin/sh\necho \"{name}: $*\"\nexit 7\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_normal_bt_hands_the_build_over() {
        let dir = scratch("hand-over");
        stand_in(&dir, "hypo");
        stand_in(&dir, "windows-arm64");
        // A file that says it was built with part 1, as `hypo::record` writes it.
        assert!(bt(&dir, &["build", "-O3", "p.bt", "-o", "made"]).status.success());
        let mut file = std::fs::read(dir.join("made")).unwrap();
        file.extend_from_slice(b"\0\xB7BACKTAPE\x05\0\x01");
        std::fs::write(dir.join("made"), file).unwrap();
        let cases: [&[&str]; 4] = [
            &["build", "--hypo", "1", "p.bt"],
            &["build", "p.bt", "--hypero", "all"],
            &["build", "--hypo", "1", "--target", "windows-arm64", "p.bt"],
            &["verify", "made"],
        ];
        for args in cases {
            let out = bt(&dir, args);
            assert_eq!(String::from_utf8_lossy(&out.stdout), format!("hypo: {}\n", args.join(" ")));
            assert_eq!(out.status.code(), Some(7), "{args:?}: the copy's exit code is ours");
        }
        let plain = bt(&dir, &["build", "-O3", "p.bt", "-o", "plain"]);
        assert!(plain.status.success() && plain.stdout.is_empty() && dir.join("plain").exists());
    }
}
