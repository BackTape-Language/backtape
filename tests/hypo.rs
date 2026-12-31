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
        (&["build", "--hypo"], "--hypo needs a choice: all, or parts by number or name, such as 1 or 1+2: 1 deep, 2 simd, 3 threads, 4 memo, 5 ahead, 6 cpu"),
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

    /// A new part adds its combinations here. `all` runs most programs while they are built, which hides
    /// what the other parts do, so those are also here without `ahead`.
    const CHOICES: [&str; 3] = ["1", "1+2+3+4", "all"];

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

    /// Loops whose checks may move, at every edge where a wrong move would show.
    #[test]
    fn loops_stop_where_they_did() {
        const MAX: &str = "9223372036854775807";
        let dir = scratch("loops");
        let list = "xs: [int] := []\nfor i in 0..10 { xs.push(i * 3) }\n";
        let mut programs = Vec::new();
        // The limit below, at, just past and far past the length; every start and step that matters.
        for limit in ["0", "9", "10", "11", "50", MAX] {
            for (start, step) in [("0", "3"), ("0", "1"), ("9", "1"), ("-1", "1"), ("0", "4611686018427387904")] {
                programs.push(format!(
                    "{list}fn go!(xs: [int], j0: int, n: int, step: int) {{\n j := j0\n while j < n {{ show! \"\"\n xs[j] = j\n j += step }}\n print! j\n}}\n\
                     fn quiet(xs: [int], j0: int, n: int, step: int) -> int {{\n j := j0\n while j < n {{ xs[j] = j\n j += step }}\n j\n}}\n\
                     print! xs\nprint! quiet(xs, {start}, min({limit}, 10), {step}), xs\ngo!(xs, {start}, {limit}, {step})\n"
                ));
                programs.push(format!(
                    "{list}fn quiet(xs: [int], j0: int, n: int, step: int) -> int {{\n j := j0\n while j <= n {{ xs[j] += 1\n j += step }}\n j\n}}\n\
                     print! quiet(xs, {start}, {limit}, {step}), xs\n"
                ));
            }
        }
        // What was stored before the stop is seen: the list is printed by the caller's own test run.
        for body in [
            "s := 0\nfor i in 0..12 { s += xs[i] }\nprint! s",
            "s := 0\nfor i in 0..len(xs) { s += xs[i] }\nprint! s",
            "s := 0\nfor x in xs { s += x }\nprint! s",
            "i := 0\nwhile i < len(xs) { xs[i] = i * i\n i += 1 }\nprint! xs, i",
            // A step of zero, or down, with a way out.
            "i := 0\nk := 0\nstep := len(xs) - 10\nwhile i < 10 { xs[i] += 1\n i += step\n k += 1\n if k > 5 { break } }\nprint! xs, i",
            "i := 5\nk := 0\nstep := 9 - len(xs)\nwhile i < 10 { xs[i] += 1\n i += step\n k += 1\n if k > 9 { break } }\nprint! xs, i",
            // The list grows, here and in a function.
            "for i in 0..10 { if xs[i] < 9 { xs.push(xs[i]) } }\nprint! xs",
            "fn more(xs: [int]) { xs.push(1) }\ni := 0\nwhile i < 15 { xs[i] += 1\n more(xs)\n i += 1 }\nprint! xs",
            "for x in xs { if len(xs) < 20 { xs.push(x + 1) } }\nprint! xs",
            // Two lists, one of them shorter; one list under two names.
            "ys := [1, 2, 3]\nfor i in 0..10 { xs[i] = ys[i] }",
            "ys := slice(xs, 0, 10)\nfor i in 0..10 { ys[i] = xs[i] + 1 }\nprint! xs, ys",
            "ys := xs\nfor i in 0..10 { ys[i] = xs[i] + 1 }\nprint! xs, ys",
            // Lists of lists, a list picked again on every trip, text, bools, and an index of its own.
            "g := [[1, 2, 3], [4, 5], [6, 7, 8]]\nfor r in g { t := 0\n for i in 0..3 { t += r[i] }\n print! t }",
            "g := [[1, 2, 3], [4, 5, 6]]\nfor i in 0..3 { g[i % 2][i] = i }\nprint! g",
            "g := [[1, 2], [3, 4]]\nfor i in 0..2 { g[i] = [i] }\nprint! g",
            "t := \"hello\"\ns := 0\nfor i in 0..6 { s += t[i] }\nprint! s",
            "b := [true, false, true]\nfor i in 0..3 { b[i] = not b[i] }\nprint! b",
            "for i in 0..9 { xs[i + 1] = xs[i] }\nprint! xs",
            "for i in 0..10 { xs[9 - i] = i }\nprint! xs\nfor i in 0..11 { xs[9 - i] = i }",
            // The check is not on every trip, and the value stops the program first.
            "for i in 0..20 { if i < 10 { xs[i] = 1 } }\nprint! xs",
            "for i in 0..20 { if i % 7 == 6 { xs[i] = 1 } }\nprint! xs",
            "for i in 0..12 { xs[i] = 10 / (5 - i) }",
            // Never runs, over nothing.
            "none_: [int] := []\nfor i in 0..0 { none_[i] = 1 }\nfor x in none_ { print! x }\nprint! none_",
            // A list that may be missing.
            "m: [int]? := none\nfor i in 0..3 { match m { none => exit!(4)  p => print! p[i] } }",
            "m: [int]? := none\ns := 0\nfor i in 0..3 { match m { none => { s += 1 }  p => { s += p[i] } } }\nprint! s",
        ] {
            programs.push(format!("{list}{body}\n"));
        }
        programs.push(format!("// bt: wrapping\n{list}i := {MAX} - 1\nk := 0\nwhile i <= {MAX} {{ k += 1\n if k > 3 {{ break }}\n i += 1\n if i < 0 {{ print! xs[i] }} }}\nprint! k\n"));
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let (dir, programs, next) = (dir.join(worker.to_string()), &programs, &next);
                std::fs::create_dir_all(&dir).unwrap();
                scope.spawn(move || {
                    while let Some(text) = programs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let file = dir.join("loop.bt");
                        std::fs::write(&file, text).unwrap();
                        let first = std::panic::catch_unwind(|| same_as_unoptimised(&dir, &file, &dir));
                        assert!(first.is_ok(), "{text}");
                    }
                });
            }
        });
    }

    #[test]
    fn a_build_without_the_flag_has_no_record() {
        let dir = scratch("plain");
        ok(&dir, &["build", "-O3", "p.bt", "-o", "plain"]);
        assert!(ok(&dir, &["inspect", "plain"]).contains("optimisation: -O3\n"));
    }

    #[test]
    fn a_part_that_does_not_exist_is_refused() {
        let dir = scratch("later");
        for parts in ["1+7", "search"] {
            let said = fails(&dir, &["build", "--hypo", parts, "p.bt", "-o", "p"]);
            assert!(said.contains("--hypo needs a choice") && said.contains("6 cpu"), "{said}");
        }
    }

    /// Whatever the place in a batch: the trips before an overflow are done, that trip stops.
    #[test]
    fn an_overflow_stops_at_its_own_trip() {
        let dir = scratch("overflow-place");
        for (k, op) in [("+", "9223372036854775807"), ("-", "(-9223372036854775807)")] {
            let source = format!(
                "fn go(xs: [int], ys: [int], k: int) {{ for i in 0..len(xs) {{ ys[i] = xs[i] {k} k }} }}\n\
                 at := int(read!(\"at\"))\nxs := each i in 0..21 -> if i == at {{ {op} }} else {{ i }}\nys := [0; 21]\n\
                 go(xs, ys, 0)\nprint! ys[20], ys[at] == xs[at]\ngo(xs, ys, 7)\nprint! ys\n"
            );
            std::fs::write(dir.join("o.bt"), source).unwrap();
            for (flag, exe) in [("-O0", "a.exe"), ("simd", "b.exe")] {
                let args: &[&str] = if flag == "-O0" { &["build", "-O0", "o.bt", "-o", exe] } else { &["build", "--hypo", flag, "o.bt", "-o", exe] };
                assert!(bt(&dir, args).status.success());
            }
            for at in 0..21 {
                std::fs::write(dir.join("at"), at.to_string()).unwrap();
                let run = |exe: &str| {
                    let o = Command::new(dir.join(exe)).current_dir(&dir).output().unwrap();
                    (o.status.code(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
                };
                let (want, got) = (run("a.exe"), run("b.exe"));
                assert!(want.0 != Some(0) && want.2.contains("o.bt:1"), "{want:?}");
                assert_eq!(got, want, "{k} at {at}");
            }
        }
    }

    /// Loops at the points where a wrong step would show: nearly every one of these found a mistake that was
    /// made on purpose. Unit tests in hypo_threads.rs and hypo_pairs.rs check which of them are changed.
    fn all_do_what_they_did(name: &str, source: &str, parts: &str) {
        let dir = scratch(name);
        let programs: Vec<&str> = source.split("//// ").filter(|p| !p.trim().is_empty()).collect();
        assert!(programs.len() > 4);
        std::thread::scope(|scope| {
            for program in &programs {
                let dir = dir.join(program.split(':').next().unwrap());
                scope.spawn(move || {
                    std::fs::create_dir_all(&dir).unwrap();
                    std::fs::write(dir.join("c.bt"), program.split_once('\n').unwrap().1).unwrap();
                    let run = |flags: &[&str], avx: &str| {
                        ok(&dir, &[&["build", "c.bt", "-o", "c.exe"], flags].concat());
                        let mut c = Command::new(dir.join("c.exe"));
                        c.env("ROSETTA_ADVERTISE_AVX", avx);
                        said(c, &dir)
                    };
                    let want = run(&["-O0"], "0");
                    assert_eq!(run(&["--hypo", parts], "0"), want, "{program}");
                    // An Intel program on a Mac with Rosetta, with AVX2 and without.
                    let rosetta = cfg!(all(target_os = "macos", target_arch = "aarch64"))
                        && Command::new("arch").args(["-x86_64", "/usr/bin/true"]).status().is_ok_and(|s| s.success());
                    for avx in if rosetta { &["1", "0"][..] } else { &[] } {
                        let flags = ["--hypo", parts, "--target", "macos-x64"];
                        assert_eq!(run(&flags, avx), want, "AVX2 {avx}: {program}");
                    }
                });
            }
        });
    }

    #[test]
    fn loops_on_all_cores_do_what_they_did() {
        all_do_what_they_did("cores", include_str!("cores.txt"), "1+2+3+4+6");
    }

    #[test]
    fn inner_loops_that_run_for_several_trips_do_what_they_did() {
        all_do_what_they_did("pairs", include_str!("pairs.txt"), "2+6");
    }

    #[test]
    fn totals_and_choices_in_batches_do_what_they_did() {
        all_do_what_they_did("totals", include_str!("totals.txt"), "1+2+6");
    }

    #[test]
    fn functions_and_loops_in_their_new_shape_do_what_they_did() {
        all_do_what_they_did("shape", include_str!("shape.txt"), "1");
    }

    #[test]
    fn choices_without_a_jump_do_what_they_did() {
        all_do_what_they_did("picks", include_str!("picks.txt"), "1");
    }

    /// Built with every part that writes other machine code, without its source, translated back and built again: it
    /// prints the same and stops the same, and no instruction is left untranslated.
    #[test]
    fn a_stripped_program_is_read_back() {
        let dir = scratch("read-back");
        let files = [include_str!("cores.txt"), include_str!("pairs.txt"), include_str!("totals.txt"), include_str!("shape.txt"), include_str!("picks.txt")];
        // Translated programs have no threads, and without them this one does not end.
        let ends = |p: &(&str, &str)| !p.0.starts_with("endless_after_a_stop");
        let programs: Vec<_> = files.iter().flat_map(|f| f.split("//// ").skip(1)).map(|p| p.split_once('\n').unwrap()).filter(ends).collect();
        assert!(programs.len() > 90, "only {} programs were found", programs.len());
        let rosetta = cfg!(all(target_os = "macos", target_arch = "aarch64"))
            && Command::new("arch").args(["-x86_64", "/usr/bin/true"]).status().is_ok_and(|s| s.success());
        let targets: &[&[&str]] = if rosetta { &[&[], &["--target", "macos-x64"]] } else { &[&[]] };
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let (dir, programs, next) = (dir.join(worker.to_string()), &programs, &next);
                std::fs::create_dir_all(&dir).unwrap();
                scope.spawn(move || {
                    while let Some((name, source)) = programs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        std::fs::write(dir.join("p.bt"), source).unwrap();
                        for target in targets {
                            ok(&dir, &[&["build", "--hypo", "1+2+3+4+6", "--strip", "p.bt", "-o", "p.exe"], *target].concat());
                            let want = said(Command::new(dir.join("p.exe")), &dir);
                            let read = bt(&dir, &["decompile", "p.exe", "-o", "back.bt"]);
                            let notes = String::from_utf8_lossy(&read.stderr);
                            let gaps: Vec<_> = notes.lines().filter(|l| !l.starts_with("bt: its AVX2 instructions are left out")).collect();
                            assert_eq!(gaps, [""; 0], "{name} {target:?}");
                            ok(&dir, &[&["build", "back.bt", "-o", "back.exe"], *target].concat());
                            assert_eq!(said(Command::new(dir.join("back.exe")), &dir), want, "{name} {target:?}");
                        }
                    }
                });
            }
        });
    }

    /// A program that asks for nothing becomes what it says; one that asks is built normally.
    #[test]
    fn a_program_runs_ahead_only_when_it_asks_for_nothing() {
        let dir = scratch("ahead");
        let build = |source: &str| {
            std::fs::write(dir.join("a.bt"), source).unwrap();
            let out = bt(&dir, &["build", "--hypo", "ahead", "a.bt", "-o", "a.exe"]);
            assert!(out.status.success(), "{source}");
            ok(&dir, &["verify", "a.exe", "a.bt"]);
            let ahead = ok(&dir, &["inspect", "a.exe"]).contains("result: worked out while it was built");
            (ahead, String::from_utf8(out.stderr).unwrap())
        };
        for source in [
            "print! \"two\"\nxs := [1, 2, 3]\nn := 7\nprint! xs[n]\n",
            "print! 300\nexit! 7\n",
            "n := 0\n",
            "print! sum(each i in 0..100 -> i * i)\n",
        ] {
            assert_eq!(build(source), (true, String::new()), "{source}");
            let got = said(Command::new(dir.join("a.exe")), &dir);
            ok(&dir, &["build", "-O0", "a.bt", "-o", "a.exe"]);
            assert_eq!(got, said(Command::new(dir.join("a.exe")), &dir), "{source}");
        }
        for source in ["print! args!()\n", "print! clock!() > 0\n", "print! random!(5) < 5\n", "print! exists!(\"a.bt\")\n", "sleep! 1\n"] {
            assert_eq!(build(source), (false, String::new()), "{source}");
        }
        for (source, why) in [
            ("for i in 0..200000 { print! i }\n", "it prints more than 1 MB"),
            ("xs := [0; 40000000]\nprint! len(xs)\n", "it uses more than 256 MB of memory"),
            ("fn deep(n: int) -> int { if n == 0 { 0 } else { 1 + deep(n - 1) } }\nprint! deep(100000)\n", "it calls itself too deeply"),
        ] {
            let (ahead, note) = build(source);
            assert!(!ahead && note.contains(&format!("did not run this program ahead, because {why}")), "{source}: {note}");
        }
    }

    /// Copying calls into their callers has a limit: this one would grow to 8 * 8 * 8 copies.
    #[test]
    fn a_function_with_many_calls_to_itself_stays_small() {
        let dir = scratch("many-calls");
        let calls: Vec<String> = (1..9).map(|i| format!("wide(n - {i}) * {i}")).collect();
        let source = format!("fn wide(n: int) -> int {{ if n < 1 {{ 1 }} else {{ ({}) % 1000003 }} }}\nprint! wide(12)\n", calls.join(" + "));
        std::fs::write(dir.join("wide.bt"), source).unwrap();
        for (flag, out) in [("-O3", "plain"), ("--hypo", "deep")] {
            let args: Vec<&str> = if flag == "-O3" { vec!["build", "-O3", "wide.bt", "-o", out] } else { vec!["build", "--hypo", "1", "wide.bt", "-o", out] };
            assert!(bt(&dir, &args).status.success(), "{flag}");
        }
        let size = |name: &str| std::fs::metadata(dir.join(name)).unwrap().len();
        assert!(size("deep") < size("plain") + 100_000, "{} against {}", size("deep"), size("plain"));
        let run = |name: &str| std::process::Command::new(dir.join(name)).output().unwrap().stdout;
        assert_eq!(run("deep"), run("plain"));
    }

    /// Answers that are remembered from a call with less stack in use must not hide that the stack runs out.
    #[test]
    fn a_recursion_that_is_too_deep_still_is() {
        let dir = scratch("deep");
        let source = "fn f(n: int) -> int { if n < 2 { 1 } else { max(f(n - 1), f(n % 2)) } }\n\
                      for k in 1..100 { print! k, f(k * 100000) }\n";
        std::fs::write(dir.join("d.bt"), source).unwrap();
        let said = |args: &[&str]| {
            assert!(bt(&dir, args).status.success());
            let o = Command::new(dir.join("d.exe")).current_dir(&dir).output().unwrap();
            assert!(!o.status.success());
            (String::from_utf8(o.stdout).unwrap().lines().count(), String::from_utf8(o.stderr).unwrap())
        };
        let want = said(&["build", "-O3", "d.bt", "-o", "d.exe"]);
        let got = said(&["build", "--hypo", "memo", "d.bt", "-o", "d.exe"]);
        assert!(want.1.contains("recursion is too deep") && got.1 == want.1, "{want:?} {got:?}");
        // A bigger frame may cost some of the calls that fit, but remembering must not add any.
        assert!(got.0 > 0 && got.0 <= want.0 + 1, "{want:?} {got:?}");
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
