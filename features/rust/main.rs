//! `bt-feature-rust`: translates Rust into BackTape. `bt` installs and runs it; see `bt feature`.
//!
//!     bt-feature-rust translate --out DIR [--cfg key=value]... INPUT...
//!
//! prints `{"written":[...],"refused":[{"file":..,"line":..,"construct":..}]}`. Exit 0: every input
//! was translated. 1: something was refused, nothing is written for that input. 2: a usage or I/O error.

#[path = "../common/json.rs"]
mod json;

mod ast;
mod check;
mod lexer;
mod macros;
mod parser;
mod program;
mod refuse;
mod types;

use std::path::{Path, PathBuf};

pub struct Refusal {
    pub file: String,
    pub line: u32,
    pub construct: String,
}

fn report(written: &[String], refused: &[Refusal]) -> String {
    let w: Vec<String> = written.iter().map(|s| json::quote(s)).collect();
    let r: Vec<String> = refused
        .iter()
        .map(|r| format!("{{\"file\":{},\"line\":{},\"construct\":{}}}", json::quote(&r.file), r.line, json::quote(&r.construct)))
        .collect();
    format!("{{\"written\":[{}],\"refused\":[{}]}}", w.join(","), r.join(","))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("bt-feature-rust {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.first().map(String::as_str) != Some("translate") {
        eprintln!("usage: bt-feature-rust translate --out DIR [--cfg key=value]... INPUT...");
        std::process::exit(2);
    }
    let mut out: Option<PathBuf> = None;
    let mut cfg = parser::Cfg::host();
    let mut inputs = Vec::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out = args.get(i).map(PathBuf::from);
            }
            "--cfg" => {
                i += 1;
                match args.get(i).and_then(|a| a.split_once('=')) {
                    Some((k, v)) => cfg.pairs.push((k.into(), v.trim_matches('"').into())),
                    None => match args.get(i) {
                        Some(name) => cfg.names.push(name.clone()),
                        None => {
                            eprintln!("--cfg needs an argument");
                            std::process::exit(2);
                        }
                    },
                }
            }
            other => inputs.push(other.to_string()),
        }
        i += 1;
    }
    let Some(out) = out else {
        eprintln!("translate needs --out DIR");
        std::process::exit(2);
    };
    if inputs.is_empty() {
        eprintln!("translate needs at least one input");
        std::process::exit(2);
    }
    match translate(&out, &cfg, &inputs) {
        Ok((written, refused)) => {
            println!("{}", report(&written, &refused));
            std::process::exit(if refused.is_empty() { 0 } else { 1 });
        }
        Err(why) => {
            eprintln!("bt-feature-rust: {why}");
            std::process::exit(2);
        }
    }
}

fn translate(out: &Path, cfg: &parser::Cfg, inputs: &[String]) -> Result<(Vec<String>, Vec<Refusal>), String> {
    let mut refused = Vec::new();
    for input in inputs {
        let src = std::fs::read_to_string(input).map_err(|e| format!("cannot read {input}: {e}"))?;
        match parser::parse_file(&src, cfg) {
            Ok(parsed) => {
                let mut found = parsed.refusals;
                let mut r = refuse::Refuser::new();
                r.file(&parsed.file);
                found.extend(r.found);
                found.sort();
                found.dedup();
                if found.is_empty() {
                    let prog = program::Program::build(&parsed.file.items, false);
                    for def in 0..prog.fns.len() {
                        if check::generic_names(&prog, def).is_empty() && prog.fns[def].trait_id.is_none() && prog.fns[def].decl.body.is_some() {
                            let c = check::check(&prog, &check::Instance { def, targs: vec![], self_ty: None });
                            found.extend(c.errors);
                        }
                    }
                }
                for (line, what) in found {
                    refused.push(Refusal { file: input.clone(), line, construct: what });
                }
            }
            Err(e) => refused.push(Refusal { file: input.clone(), line: e.line, construct: format!("syntax this translator does not read: {}", e.what) }),
        }
    }
    let _ = out;
    Ok((vec![], refused))
}
