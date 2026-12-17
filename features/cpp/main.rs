//! The `cpp` feature: translates C and C++ into BackTape, from the typed tree Clang builds.
//!
//!     bt-feature-cpp translate --out DIR [-I DIR]... [-D NAME=V]... [-std=STD] INPUT...
//!
//! Developed against Apple clang 21; CI runs the tests with each runner's Clang. A kind of node it does not know is
//! refused, so another version cannot change what a program means without a word.

// Only `bt` reads the reports; a feature writes them.
#[allow(dead_code)]
#[path = "../common/json.rs"]
mod json;

mod c;
mod emit;
mod expr;
mod library;
mod read;
mod types;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Refusal {
    file: String,
    line: u32,
    construct: String,
}

/// Runs Clang on one input and translates what it says. `Ok(Err(..))` is a refusal.
fn translate(input: &str, flags: &[String]) -> Result<Result<String, Vec<Refusal>>, String> {
    let path = Path::new(input);
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let plain_c = extension == "c";
    let compiler = std::env::var("BT_CLANG").unwrap_or_else(|_| if plain_c { "clang" } else { "clang++" }.into());
    let mut command = Command::new(&compiler);
    command.args(["-fsyntax-only", "-fno-color-diagnostics", "-Xclang", "-ast-dump=json"]);
    // Otherwise `sprintf` and `strcpy` are macros for other functions on some systems.
    command.arg("-D_FORTIFY_SOURCE=0");
    // glibc hides `getline` and `ssize_t` from a strict `-std=c17` without this.
    command.arg("-D_DEFAULT_SOURCE");
    let header = matches!(extension, "h" | "hh" | "hpp");
    command.args(["-x", match (plain_c, header) {
        (true, _) => "c",
        (false, true) => "c++-header",
        (false, false) => "c++",
    }]);
    if !flags.iter().any(|f| f.starts_with("-std=")) {
        command.arg(if plain_c { "-std=c17" } else { "-std=c++17" });
    }
    // The newest MSVC library refuses a Clang older than the one it was shipped with. Only its
    // headers are read here, never compiled into anything.
    if cfg!(windows) && !plain_c {
        command.arg("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH");
    }
    command.args(flags).arg(path).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| {
        format!("cannot run {compiler}: {e}. The cpp feature needs Clang (on macOS arm64 `bt translate --exe` can do without it)")
    })?;
    // Read on the side: a full error pipe would stop Clang while its output is being read.
    let mut diagnostics = child.stderr.take().ok_or("no error pipe")?;
    let diagnostics = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = diagnostics.read_to_string(&mut text);
        text
    });

    let folder = path.canonicalize().map_err(|e| format!("cannot read {input}: {e}"))?;
    let folder = folder.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut seen: HashMap<String, bool> = HashMap::new();
    let mut inside = |file: &str| {
        *seen.entry(file.to_string()).or_insert_with(|| Path::new(file).canonicalize().is_ok_and(|f| f.starts_with(&folder)))
    };
    let mut declarations = Vec::new();
    let output = child.stdout.take().ok_or("no output pipe")?;
    let mut reader = read::Reader::new(output);
    let done = reader.declarations(&mut inside, |d| declarations.push(d));
    if done.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| format!("{compiler} did not finish: {e}"))?;
    let said = diagnostics.join().unwrap_or_default();
    if !status.success() && !said.is_empty() {
        return Err(format!("{compiler} rejects {input}:\n{}", said.trim()));
    }
    done?;
    if !status.success() {
        return Err(format!("{compiler} failed on {input}"));
    }
    Ok(emit::translate(&declarations, &folder, header).map_err(|found| {
        found.into_iter().map(|(file, line, construct)| Refusal { file: if file.is_empty() { input.to_string() } else { file.trim_start_matches(r"\\?\").to_string() }, line, construct }).collect()
    }))
}

fn run(args: &[String]) -> Result<i32, String> {
    let (mut out, mut inputs, mut flags) = (PathBuf::from("."), Vec::new(), Vec::new());
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--out" => out = rest.next().ok_or("--out needs a folder")?.into(),
            "-I" | "-D" => flags.extend([a.clone(), rest.next().ok_or_else(|| format!("{a} needs a value"))?.clone()]),
            f if f.starts_with("-I") || f.starts_with("-D") || f.starts_with("-std=") => flags.push(a.clone()),
            f if f.starts_with('-') => return Err(format!("unknown option {f}")),
            _ => inputs.push(a.clone()),
        }
    }
    if inputs.is_empty() {
        return Err("no input files".into());
    }
    let (mut written, mut refused) = (Vec::new(), Vec::new());
    for input in &inputs {
        match translate(input, &flags)? {
            Ok(text) => {
                let name = Path::new(input).file_name().ok_or_else(|| format!("{input} has no file name"))?;
                let to = out.join(name).with_extension("bt");
                std::fs::create_dir_all(&out).map_err(|e| format!("cannot make {}: {e}", out.display()))?;
                std::fs::write(&to, text).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
                written.push(json::quote(&to.display().to_string()));
            }
            Err(found) => refused.extend(found.iter().map(|r| format!("{{\"file\":{},\"line\":{},\"construct\":{}}}", json::quote(&r.file), r.line, json::quote(&r.construct)))),
        }
    }
    println!("{{\"written\":[{}],\"refused\":[{}]}}", written.join(","), refused.join(","));
    Ok(if refused.is_empty() { 0 } else { 1 })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("bt-feature-cpp {}", env!("CARGO_PKG_VERSION")),
        Some("translate") => {
            let rest = args[1..].to_vec();
            // The tree is walked by recursion, and expressions can be deep.
            let done = std::thread::Builder::new().stack_size(512 << 20).spawn(move || run(&rest)).map(|t| t.join());
            let code = match done {
                Ok(Ok(Ok(code))) => code,
                Ok(Ok(Err(why))) => {
                    eprintln!("bt-feature-cpp: {why}");
                    2
                }
                _ => {
                    eprintln!("bt-feature-cpp: the translator failed");
                    2
                }
            };
            std::process::exit(code);
        }
        _ => {
            eprintln!("usage: bt-feature-cpp translate --out DIR INPUT... | --version");
            std::process::exit(2);
        }
    }
}
