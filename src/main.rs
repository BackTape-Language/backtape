//! `bt`: the BackTape command line.

mod ast;
mod check;
mod compile;
mod ir;
mod lex;
mod lower;
mod msl;
mod opt;
mod parse;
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

fn cli(args: Vec<String>) -> Result<i32, String> {
    let Some(command) = args.first() else { return Err("usage: bt run file.bt".into()) };
    match command.as_str() {
        "run" => {
            let path = args.get(1).ok_or("usage: bt run file.bt")?;
            let module = build_module(path, compile::Target::Vm)?;
            run_module(&module, &args[1..])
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
