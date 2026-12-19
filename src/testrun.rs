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
fn tests_below(folder: &Path, found: &mut Vec<PathBuf>, problems: &mut Vec<String>) {
    let mut entries = Vec::new();
    let listing = match std::fs::read_dir(folder) {
        Ok(listing) => listing,
        Err(e) => return problems.push(format!("cannot read {}: {e}", folder.display())),
    };
    for entry in listing {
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
                tests_below(&path, found, problems);
            }
        } else if kind.is_file() && name.ends_with(".bt") {
            match std::fs::read_to_string(&path) {
                Ok(text) if declares_a_test(&text) => found.push(path),
                Ok(_) => {}
                Err(e) => problems.push(format!("cannot read {}: {e}", path.display())),
            }
        }
    }
}

/// What happened to one test: `None` when it passed, else what it said.
struct Outcome {
    name: String,
    failure: Option<String>,
    millis: u128,
}

/// The names of the file's own tests, and the lines to add to run one by name.
fn tests_of(path: &Path, own: &str) -> Result<(Vec<String>, String), String> {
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
    // The test's name and the file to write when it has run to its end come as the two arguments. Only a
    // test that returns gets as far as writing the file, so an exit! of any number, before or inside a test,
    // leaves it out and the test fails.
    let mut add = format!("\n// added by bt test: run the test named by the first argument\n{var} := args!()[0]\n{var}_mark := args!()[1]\n");
    for n in &names {
        add.push_str(&format!("if {var} == \"{n}\" {{ {n}(); with {var}_file := create!({var}_mark) {{ write!({var}_file, \"done\") }} }}\n"));
    }
    Ok((names, add))
}

/// Changes the folder's own time, which is what the sweep reads. Making a file does it; writing over one that
/// is there does not, so the file goes again at once.
fn touch(folder: &Path) -> bool {
    let mark = folder.join("alive");
    let made = std::fs::write(&mark, b"").is_ok();
    let _ = std::fs::remove_file(&mark);
    made
}

/// Starts the test program with `args`, in a folder of its own. The folder is touched before each start,
/// which keeps the sweep of old temp folders off it for another hour, and made again if it is gone anyway.
fn spawn_test(home: &mut Option<(PathBuf, PathBuf)>, exe: &str, program: &[u8], args: &[&str]) -> Result<std::process::Output, String> {
    if !home.as_ref().is_some_and(|h| h.1.exists() && touch(&h.0)) {
        if let Some((old, _)) = home.take() {
            let _ = std::fs::remove_dir_all(old);
        }
        let dir = private_dir()?;
        let file = dir.join(exe);
        if let Err(e) = write_executable(&file, program) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
        *home = Some((dir, file));
    }
    let file = &home.as_ref().expect("made above").1;
    std::process::Command::new(file).args(args).output().map_err(|e| format!("cannot start the program: {e}"))
}

/// Compiles `path` and runs each test of `wanted` in its own process.
fn run_file(path: &Path, filter: Option<&str>, list: bool) -> Result<Vec<Outcome>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut own = String::from_utf8(bytes).map_err(|_| format!("{} is not a text file", path.display()))?;
    modules::strip_mark(&mut own);
    let (names, add) = tests_of(path, &own)?;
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
            let mut home: Option<(PathBuf, PathBuf)> = None;
            let result = wanted.into_iter().try_for_each(|name| {
                let started = Instant::now();
                // shortcut: a single test that runs for over an hour can lose this folder to the sweep and then
                // fails; give the folder a touch from the runner if tests that long matter.
                let marks = private_dir()?;
                let mark = marks.join("done");
                let run = spawn_test(&mut home, &exe, &program, &[name, &mark.to_string_lossy()]);
                let finished = mark.exists();
                let _ = std::fs::remove_dir_all(&marks);
                let failure = match run {
                    Ok(_) if finished => None,
                    Ok(o) => {
                        let said = [String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)].concat();
                        Some(match o.status.code() {
                            None => format!("{said}the program crashed"),
                            Some(_) if said.trim().is_empty() => "the program ended with exit! before the test finished".into(),
                            Some(_) => said,
                        })
                    }
                    Err(e) => Some(e),
                };
                outcomes.push(Outcome { name: name.clone(), failure, millis: started.elapsed().as_millis() });
                Ok::<(), String>(())
            });
            if let Some((dir, _)) = home {
                let _ = std::fs::remove_dir_all(dir);
            }
            result?;
        }
        // No code generator for this computer: the interpreter, which reports a stop instead of dying.
        // shortcut: it prints to the screen as it goes, so a passing test's output is not hidden; capture it per test if that machine matters.
        None => {
            let module = build_module(&source, path, Target::Vm)?;
            for name in wanted {
                let started = Instant::now();
                let marks = private_dir()?;
                let mark = marks.join("done");
                let ran = interpret(&module, &[run_name.clone(), name.clone(), mark.to_string_lossy().into_owned()], Path::new(""));
                let finished = mark.exists();
                let _ = std::fs::remove_dir_all(&marks);
                let failure = match ran {
                    Ok(_) if finished => None,
                    Ok(_) => Some("the program ended with exit! before the test finished".into()),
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
        if path.is_dir() { tests_below(&path, &mut files, &mut problems) } else { files.push(path) }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_folder_is_made_again_when_it_is_swept_away() {
        let Some(target) = Target::host() else { return };
        let program = executable("print!(\"hi\")\n", Path::new("t.bt"), target, false).unwrap();
        let mut home = None;
        let said = |o: std::process::Output| String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(said(spawn_test(&mut home, "t", &program, &[]).unwrap()), "hi\n");
        let first = home.as_ref().unwrap().0.clone();
        std::fs::remove_dir_all(&first).unwrap();
        assert_eq!(said(spawn_test(&mut home, "t", &program, &[]).unwrap()), "hi\n");
        // Every start renews the folder's time, or a long suite of short tests would look idle to the sweep.
        #[cfg(unix)]
        {
            spawn_test(&mut home, "t", &program, &[]).unwrap(); // the file the touch makes is there from now on
            let dir = home.as_ref().unwrap().0.clone();
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
            std::fs::File::open(&dir).unwrap().set_modified(old).unwrap();
            spawn_test(&mut home, "t", &program, &[]).unwrap();
            let age = std::fs::metadata(&dir).unwrap().modified().unwrap().elapsed().unwrap();
            assert!(age < std::time::Duration::from_secs(600), "the folder still looks idle: {age:?}");
        }
        std::fs::remove_dir_all(&home.as_ref().unwrap().0).unwrap();
    }
}
