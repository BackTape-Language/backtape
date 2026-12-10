//! `bt`: the BackTape command line.

mod arm64;
mod ast;
mod check;
mod compile;
mod ir;
mod lex;
mod lower;
mod macho;
mod msl;
mod native;
mod opt;
mod parse;
mod sha256;
mod vm;

use std::path::Path;
use std::process::ExitCode;

#[derive(Debug)]
pub struct Error {
    pub line: u32,
    pub col: u32,
    pub msg: String,
}

impl Error {
    pub fn new(line: u32, col: u32, msg: String) -> Error {
        Error { line, col, msg }
    }

    fn within(mut self, place: &str) -> Error {
        self.msg = format!("{} (in the {place})", self.msg);
        self
    }
}

fn read_source(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))
}

fn build_module(path: &str, target: compile::Target) -> Result<ir::Module, String> {
    let source = read_source(path)?;
    compile::compile(&source, Path::new(path), target)
        .map_err(|e| format!("{path}:{}:{}: error: {}", e.line, e.col, e.msg))
}

fn run_module(module: &ir::Module, args: &[String]) -> Result<i32, String> {
    let mut machine = vm::Vm::new(module, args);
    match machine.run() {
        Ok(_) => Ok(0),
        Err(vm::Stop::Exit(code)) => Ok(code),
        Err(vm::Stop::Fault(why)) => Err(format!("bt: {why}")),
    }
}

/// Writes a fresh file; macOS kills a binary that was rewritten in place.
fn write_executable(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    if path.is_file() {
        std::fs::remove_file(path).map_err(fail)?;
    }
    std::fs::write(path, bytes).map_err(fail)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(fail)?;
    }
    Ok(())
}

fn executable(module: &ir::Module, target: compile::Target) -> Result<Vec<u8>, String> {
    match target {
        compile::Target::MacArm => {
            let mut code = arm64::generate(module, target);
            Ok(macho::write(&mut code, module, true, arm64::relocate))
        }
        _ => Err(format!("building for {} is not supported yet", target.name())),
    }
}

fn cli(args: Vec<String>) -> Result<i32, String> {
    let Some(command) = args.first() else { return Err("usage: bt run file.bt".into()) };
    match command.as_str() {
        "run" => {
            let path = args.get(1).ok_or("usage: bt run file.bt")?;
            let module = build_module(path, compile::Target::Vm)?;
            run_module(&module, &args[1..])
        }
        "build" => {
            let path = args.get(1).ok_or("usage: bt build file.bt [-o out]")?;
            let target = compile::Target::host().ok_or("this computer has no native target")?;
            let out = match args.get(2).map(String::as_str) {
                Some("-o") => args.get(3).ok_or("-o needs a file name")?.into(),
                _ => Path::new(path).with_extension(""),
            };
            let module = build_module(path, target)?;
            write_executable(&out, &executable(&module, target)?)?;
            Ok(0)
        }
        _ => Err(format!("unknown command '{command}'")),
    }
}

fn main() -> ExitCode {
    match cli(std::env::args().skip(1).collect()) {
        Ok(code) => ExitCode::from(code as u8),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
