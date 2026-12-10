//! `bt`: the BackTape command line.

mod arm64;
mod ast;
mod check;
mod compile;
mod elf;
mod ir;
mod lex;
mod lower;
mod macho;
mod msl;
mod native;
mod opt;
mod parse;
mod pe;
mod sha256;
mod vm;
mod x64;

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
    use compile::Target;
    let arm = matches!(target, Target::MacArm | Target::LinuxArm);
    let mut code = if arm { arm64::generate(module, target) } else { x64::generate(module, target) };
    let fixup = if arm { arm64::relocate } else { x64::relocate };
    Ok(match target {
        Target::MacArm | Target::MacX64 => macho::write(&mut code, module, arm, fixup),
        Target::LinuxX64 | Target::LinuxArm => {
            if let Some(i) = module.imports.first() {
                return Err(format!(
                    "'extern' is not supported for Linux programs, which are built static (found {})",
                    i.symbol
                ));
            }
            elf::write(&mut code, module, arm, fixup)
        }
        Target::WindowsX64 => pe::write(&mut code, module, fixup),
        Target::Vm => return Err("not a native target".into()),
    })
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
            let mut target = compile::Target::host();
            let mut out = Path::new(path).with_extension("");
            let mut rest = args[2..].iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
                match flag.as_str() {
                    "-o" => out = value.into(),
                    "--target" => {
                        target = Some(compile::Target::parse(value).ok_or_else(|| format!("unknown target {value}"))?)
                    }
                    _ => return Err(format!("unknown option {flag}")),
                }
            }
            let target = target.ok_or("this computer has no native target")?;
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
