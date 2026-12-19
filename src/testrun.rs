//! `bt test`: runs the `test_` functions of files and folders.
//!
//! A test is a function named `test_...` that takes nothing and returns nothing; it fails when it
//! stops the program (a failed `assert`, a division by zero, an index out of range). A stop ends the
//! whole program, so each file is compiled once with a few lines added at its end that run the one
//! test named by the first argument, and the program is started once per test.

use crate::compile::{self, Target};
use crate::lex::{self, Tok};
use crate::{build_module, executable, interpret, modules, private_dir, write_executable};
use std::path::{Path, PathBuf};
use std::time::Instant;

const USAGE: &str = "usage: bt test [--filter NAME] [--list] [FILE or FOLDER]...";

/// Does the text declare a test? Read as words, so `fn  test_a` counts and a comment does not. A text that
/// does not lex is let through, for the compiler to report.
fn declares_a_test(text: &str) -> bool {
    match lex::lex(text, 1, 1) {
        Ok(tokens) => tokens.windows(2).any(|w| w[0].tok == Tok::Ident("fn".into()) && matches!(&w[1].tok, Tok::Ident(n) if n.starts_with("test_"))),
        Err(_) => text.contains("test_"),
    }
}

/// The `.bt` files of a folder that declare a test, in name order. `bt_modules`, `target` and folders that
/// start with a dot are packages and build output, not the program's own tests. Links are not followed, to
/// a folder or to a file: a link back to its own folder cannot make the search go round, and a test outside
/// the folder is not run by asking for the folder. What could not be read goes to `problems`.
fn tests_below(folder: &Path, found: &mut Vec<PathBuf>, problems: &mut Vec<String>) -> Result<(), String> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| format!("cannot read {}: {e}", folder.display()))? {
        match entry.and_then(|e| Ok((e.path(), e.file_type()?))) {
            Ok(found) => entries.push(found),
            Err(e) => problems.push(format!("cannot read an entry of {}: {e}", folder.display())),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, kind) in entries {
        let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if kind.is_dir() {
            if !(name.starts_with('.') || name == "bt_modules" || name == "target") {
                tests_below(&path, found, problems)?;
            }
        } else if kind.is_file() && name.ends_with(".bt") {
            match std::fs::read_to_string(&path) {
                Ok(text) if declares_a_test(&text) => found.push(path),
                Ok(_) => {}
                Err(e) => problems.push(format!("cannot read {}: {e}", path.display())),
            }
        }
    }
    Ok(())
}

/// What happened to one test: `None` when it passed, else what it said.
struct Outcome {
    name: String,
    failure: Option<String>,
    millis: u128,
}

/// A code for "the test ran to its end", new for each run and above the ones programs choose by habit, so
/// that an `exit!` in the file, with 0 or 42 or any number it has in mind, is not taken for it.
/// shortcut: a file that exits with exactly this number by chance, or looks it up, passes; a run is told from
/// another by the clock and the process number only.
fn finished_code() -> i32 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    100 + ((nanos ^ (u128::from(std::process::id()) << 7)) % 150) as i32
}

/// The names of the file's own tests, and the lines to add to run one by name.
fn tests_of(path: &Path, own: &str, finished: i32) -> Result<(Vec<String>, String), String> {
    let shown = path.display().to_string();
    let bundled = modules::bundle(path, own.to_string())?;
    let (prog, _) = compile::front(&bundled, Target::host().unwrap_or(Target::Vm)).map_err(|e| e.show(&shown, &bundled))?;
    let mut names = Vec::new();
    for f in prog.funcs.iter().filter(|f| !f.prelude && f.module.is_empty() && f.name.starts_with("test_")) {
        if !f.params.is_empty() || f.ret.is_some() || !f.generics.is_empty() {
            return Err(format!("{shown}:{}: error: the test '{}' must take no arguments and return nothing", f.line, f.name));
        }
        names.push(f.name.clone());
    }
    // A name the file does not use, so its own variables cannot clash with it.
    let mut var = String::from("bt_test_name");
    while own.contains(&var) {
        var.push('_');
    }
    let mut add = format!("\n// added by bt test: run the test named by the first argument\n{var} := args!()[0]\n");
    for n in &names {
        add.push_str(&format!("if {var} == \"{n}\" {{ {n}(); exit!({finished}) }}\n"));
    }
    Ok((names, add))
}

/// Compiles `path` and runs each test of `wanted` in its own process.
fn run_file(path: &Path, filter: Option<&str>, list: bool) -> Result<Vec<Outcome>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut own = String::from_utf8(bytes).map_err(|_| format!("{} is not a text file", path.display()))?;
    modules::strip_mark(&mut own);
    let finished = finished_code();
    let (names, add) = tests_of(path, &own, finished)?;
    let wanted: Vec<&String> = names.iter().filter(|n| filter.is_none_or(|f| n.contains(f))).collect();
    if list || wanted.is_empty() {
        if list {
            wanted.iter().for_each(|n| println!("{}: {n}", path.display()));
        }
        return Ok(Vec::new());
    }
    if !own.ends_with('\n') {
        own.push('\n');
    }
    own.push_str(&add);
    let source = modules::bundle(path, own)?;
    let run_name = path.file_stem().map_or_else(|| "tests".into(), |n| n.to_string_lossy().into_owned());
    let mut outcomes = Vec::new();
    match Target::host() {
        Some(target) => {
            let program = executable(&source, path, target, false)?;
            let exe = if cfg!(windows) { format!("{run_name}.exe") } else { run_name.clone() };
            // The folder and the program in it. A long suite can have its folder swept away as an old one,
            // so it is made again when the program is gone, before the next test starts.
            let mut home: Option<(PathBuf, PathBuf)> = None;
            for name in wanted {
                if !home.as_ref().is_some_and(|h| h.1.exists()) {
                    if let Some((old, _)) = home.take() {
                        let _ = std::fs::remove_dir_all(old);
                    }
                    let dir = private_dir()?;
                    let file = dir.join(&exe);
                    if let Err(e) = write_executable(&file, &program) {
                        let _ = std::fs::remove_dir_all(&dir);
                        return Err(e);
                    }
                    home = Some((dir, file));
                }
                let file = &home.as_ref().expect("made above").1;
                let started = Instant::now();
                let failure = match std::process::Command::new(file).arg(name).output() {
                    Ok(o) if o.status.code() == Some(finished) => None,
                    Ok(o) => {
                        let said = [String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)].concat();
                        Some(match o.status.code() {
                            None => format!("{said}the program crashed"),
                            Some(0) => format!("{said}the program ended with exit! before the test finished"),
                            Some(_) if said.trim().is_empty() => "the program ended with exit! before the test finished".into(),
                            Some(_) => said,
                        })
                    }
                    Err(e) => Some(format!("cannot start the program: {e}")),
                };
                outcomes.push(Outcome { name: name.clone(), failure, millis: started.elapsed().as_millis() });
            }
            if let Some((dir, _)) = home {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        // No code generator for this computer: the interpreter, which reports a stop instead of dying.
        // shortcut: it prints to the screen as it goes, so a passing test's output is not hidden; capture it per test if that machine matters.
        None => {
            let module = build_module(&source, path, Target::Vm)?;
            for name in wanted {
                let started = Instant::now();
                let failure = match interpret(&module, &[run_name.clone(), name.clone()], Path::new("")) {
                    Ok(code) if code == finished => None,
                    Ok(0) => Some("the program ended with exit! before the test finished".into()),
                    Ok(code) => Some(format!("exit code {code}")),
                    Err(why) => Some(why),
                };
                outcomes.push(Outcome { name: name.clone(), failure, millis: started.elapsed().as_millis() });
            }
        }
    }
    Ok(outcomes)
}

/// `bt test`: 0 when every test passed, 1 when one failed or none was found.
pub fn cli(args: &[String]) -> Result<i32, String> {
    let (mut filter, mut list, mut paths) = (None, false, Vec::new());
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--filter" => filter = Some(rest.next().ok_or("--filter needs a name")?.as_str()),
            "--list" => list = true,
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}\n{USAGE}")),
            path => paths.push(PathBuf::from(path)),
        }
    }
    if paths.is_empty() {
        paths.push(PathBuf::from("."));
    }
    let (mut files, mut problems) = (Vec::new(), Vec::new());
    for path in paths {
        if path.is_dir() { tests_below(&path, &mut files, &mut problems)? } else { files.push(path) }
    }
    let started = Instant::now();
    let (mut passed, mut failed, mut broken) = (0, 0, problems.len());
    problems.iter().for_each(|p| eprintln!("{p}"));
    for file in &files {
        match run_file(file, filter, list) {
            Ok(outcomes) if outcomes.is_empty() => {}
            Ok(outcomes) => {
                println!("{}", file.display());
                for o in outcomes {
                    match o.failure {
                        None => {
                            passed += 1;
                            println!("  ok      {}  ({} ms)", o.name, o.millis);
                        }
                        Some(said) => {
                            failed += 1;
                            println!("  FAILED  {}  ({} ms)", o.name, o.millis);
                            said.lines().filter(|l| !l.trim().is_empty()).for_each(|l| println!("          {l}"));
                        }
                    }
                }
            }
            Err(why) => {
                broken += 1;
                eprintln!("{}", why.trim_end());
            }
        }
    }
    if list {
        return Ok(i32::from(broken > 0));
    }
    let note = if broken > 0 { format!(", {broken} file(s) did not compile") } else { String::new() };
    let total = passed + failed;
    println!("{total} test{}: {passed} passed, {failed} failed{note} ({:.2} s)", if total == 1 { "" } else { "s" }, started.elapsed().as_secs_f64());
    if passed + failed + broken == 0 {
        eprintln!("bt: no tests found (a test is a function named test_..., taking nothing and returning nothing)");
    }
    Ok(i32::from(failed + broken > 0 || passed == 0))
}
