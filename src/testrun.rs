//! `bt test`: runs the `test_` functions of files and folders.
//!
//! A test is a function named `test_...` that takes nothing and returns nothing; it fails when it
//! stops the program (a failed `assert`, a division by zero, an index out of range). A stop ends the
//! whole program, so each file is compiled once with a few lines added at its end that run the one
//! test named by the first argument, and the program is started once per test.

use crate::compile::{self, Target};
use crate::{build_module, executable, interpret, modules, private_dir, write_executable};
use std::path::{Path, PathBuf};
use std::time::Instant;

const USAGE: &str = "usage: bt test [--filter NAME] [--list] [FILE or FOLDER]...";

/// The `.bt` files of a folder that mention a test, in name order. `bt_modules`, `target` and
/// folders that start with a dot are packages and build output, not the program's own tests.
fn tests_below(folder: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).map_err(|e| format!("cannot read {}: {e}", folder.display()))?.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if path.is_dir() {
            if !(name.starts_with('.') || name == "bt_modules" || name == "target") {
                tests_below(&path, found)?;
            }
        } else if name.ends_with(".bt") && std::fs::read_to_string(&path).is_ok_and(|t| t.contains("fn test_")) {
            found.push(path);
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
    let mut add = String::from("\n// added by bt test: run the test named by the first argument\nbt_test_name := args!()[0]\n");
    for n in &names {
        add.push_str(&format!("if bt_test_name == \"{n}\" {{ {n}() }}\n"));
    }
    Ok((names, add))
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
            let dir = private_dir()?;
            let file = dir.join(if cfg!(windows) { format!("{run_name}.exe") } else { run_name.clone() });
            let result = executable(&source, path, target, false).and_then(|program| write_executable(&file, &program)).map(|()| {
                for name in wanted {
                    let started = Instant::now();
                    let failure = match std::process::Command::new(&file).arg(name).output() {
                        Ok(o) if o.status.success() => None,
                        Ok(o) => {
                            let said = [String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)].concat();
                            Some(if o.status.code().is_none() { format!("{said}the program crashed") } else { said })
                        }
                        Err(e) => Some(format!("cannot start the program: {e}")),
                    };
                    outcomes.push(Outcome { name: name.clone(), failure, millis: started.elapsed().as_millis() });
                }
            });
            let _ = std::fs::remove_dir_all(&dir);
            result?;
        }
        // No code generator for this computer: the interpreter, which reports a stop instead of dying.
        None => {
            let module = build_module(&source, path, Target::Vm)?;
            for name in wanted {
                let started = Instant::now();
                let failure = match interpret(&module, &[run_name.clone(), name.clone()], Path::new("")) {
                    Ok(0) => None,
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
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() { tests_below(&path, &mut files)? } else { files.push(path) }
    }
    let started = Instant::now();
    let (mut passed, mut failed, mut broken) = (0, 0, 0);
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
        return Ok(0);
    }
    let note = if broken > 0 { format!(", {broken} file(s) did not compile") } else { String::new() };
    let total = passed + failed;
    println!("{total} test{}: {passed} passed, {failed} failed{note} ({:.2} s)", if total == 1 { "" } else { "s" }, started.elapsed().as_secs_f64());
    if passed + failed + broken == 0 {
        eprintln!("bt: no tests found (a test is a function named test_..., taking nothing and returning nothing)");
    }
    Ok(i32::from(failed + broken > 0 || passed == 0))
}
