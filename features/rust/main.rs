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
mod emit;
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

struct Loader<'a> {
    cfg: &'a parser::Cfg,
    ids: u32,
    files: Vec<String>,
    /// Lines carry the file in them: `file * LINES_PER_FILE + line`.
    refused: Vec<(u32, String)>,
}

pub const LINES_PER_FILE: u32 = 1_000_000;

impl Loader<'_> {
    /// Reads a file and the modules it names. `below` is where its `mod x;` files are.
    fn file(&mut self, path: &Path, below: Option<PathBuf>) -> Result<Vec<ast::Item>, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let first = self.files.len() as u32 * LINES_PER_FILE;
        self.files.push(path.display().to_string());
        let below = below.unwrap_or_else(|| {
            let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            match path.file_stem().and_then(|s| s.to_str()) {
                Some("main" | "lib" | "mod") | None => dir,
                Some(stem) => dir.join(stem),
            }
        });
        match parser::parse_file(&src, self.cfg, &mut self.ids, first) {
            Ok(parsed) => {
                self.refused.extend(parsed.refusals);
                let mut r = refuse::Refuser::new();
                r.file(&parsed.file);
                self.refused.extend(r.found);
                let mut items = parsed.file.items;
                self.modules(&mut items, &below)?;
                Ok(items)
            }
            Err(e) => {
                self.refused.push((e.line, format!("syntax this translator does not read: {}", e.what)));
                Ok(vec![])
            }
        }
    }

    fn modules(&mut self, items: &mut [ast::Item], below: &Path) -> Result<(), String> {
        for item in items {
            let ast::ItemKind::Mod { name, items } = &mut item.kind else { continue };
            if let Some(n) = name.strip_suffix(';') {
                let n = n.to_string();
                let flat = below.join(format!("{n}.rs"));
                if item.attrs.iter().any(|a| a.name == "path") {
                    self.refused.push((item.line, "the attribute #[path]".into()));
                } else if flat.is_file() {
                    *items = self.file(&flat, Some(below.join(&n)))?;
                } else {
                    *items = self.file(&below.join(&n).join("mod.rs"), Some(below.join(&n)))?;
                }
                *name = n;
            } else if name.ends_with('!') {
                self.modules(items, below)?;
            } else {
                let inner = below.join(name.as_str());
                self.modules(items, &inner)?;
            }
        }
        Ok(())
    }
}

fn translate(out: &Path, cfg: &parser::Cfg, inputs: &[String]) -> Result<(Vec<String>, Vec<Refusal>), String> {
    let mut written = Vec::new();
    let mut refused = Vec::new();
    for input in inputs {
        let mut loader = Loader { cfg, ids: 0, files: vec![], refused: vec![] };
        let path = Path::new(input);
        let items = loader.file(path, Some(path.parent().unwrap_or(Path::new(".")).to_path_buf()))?;
        let mut text = String::new();
        let mut items = items;
        let mut ids = loader.ids;
        // What the standard library declares and translations need, after the program's own lines.
        let prelude = parser::parse_file(include_str!("prelude.rs"), cfg, &mut ids, 999 * LINES_PER_FILE);
        items.extend(prelude.map_err(|e| format!("the built-in declarations: {}", e.what))?.file.items);
        if loader.refused.is_empty() {
            let prog = program::Program::build(&items, false);
            let done = emit::translate(&prog);
            text = done.text;
            loader.refused = done.errors;
        }
        loader.refused.sort();
        loader.refused.dedup();
        if loader.refused.is_empty() {
            let name = path.file_stem().ok_or_else(|| format!("{input} has no file name"))?;
            let to = out.join(name).with_extension("bt");
            std::fs::create_dir_all(out).map_err(|e| format!("cannot make {}: {e}", out.display()))?;
            std::fs::write(&to, text).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
            written.push(to.display().to_string());
        }
        for (line, what) in loader.refused {
            let file = loader.files.get((line / LINES_PER_FILE) as usize).unwrap_or(input).clone();
            refused.push(Refusal { file, line: line % LINES_PER_FILE, construct: what });
        }
    }
    Ok((written, refused))
}
