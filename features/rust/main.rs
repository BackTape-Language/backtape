//! `bt-feature-rust`: translates Rust into BackTape. `bt` installs and runs it; see `bt feature`.
//!
//!     bt-feature-rust translate --out DIR [--cfg key=value]... [--crate ID=ROOT.rs]...
//!                               [--feature ID=a,b]... [--link [FROM:]NAME=ID]... INPUT...
//!
//! prints `{"written":[...],"refused":[{"file":..,"line":..,"construct":..}]}`. Exit 0: every input
//! was translated. 1: something was refused, nothing is written for that input. 2: a usage or I/O error.

// Only `bt` reads the reports; a feature writes them.
#[allow(dead_code)]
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
    let mut crates = Crates::default();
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
            // Without a `main`, translate private functions too: an inline block's are all called.
            "--all" => crates.all = true,
            flag @ ("--crate" | "--feature" | "--link") => {
                i += 1;
                let Some((left, right)) = args.get(i).and_then(|a| a.split_once('=')) else {
                    eprintln!("{flag} needs NAME=VALUE");
                    std::process::exit(2);
                };
                match flag {
                    "--crate" => crates.roots.push((left.into(), right.into())),
                    "--feature" => crates.features.extend(right.split(',').filter(|f| !f.is_empty()).map(|f| (left.to_string(), f.to_string()))),
                    _ => {
                        let (from, name) = left.split_once(':').unwrap_or(("", left));
                        crates.links.push((from.into(), name.into(), right.into()));
                    }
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
    match translate(&out, &cfg, &crates, &inputs) {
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

struct Loader {
    ids: u32,
    files: Vec<String>,
    /// The same files as written into the output: from their crate's folder, never a full path.
    names: Vec<String>,
    /// Lines carry the file in them: `file * LINES_PER_FILE + line`.
    refused: Vec<(u32, String)>,
    /// The files being read right now, so a module that leads back to one of them is caught.
    loading: Vec<PathBuf>,
}

pub const LINES_PER_FILE: u32 = 1_000_000;

impl Loader {
    /// Reads a crate from its root file.
    fn root(&mut self, path: &Path, cfg: &parser::Cfg, id: &str) -> Result<Vec<ast::Item>, String> {
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        self.file(path, cfg, Some(dir.clone()), &dir, id)
    }

    /// Reads a file and the modules it names. `below` is where its `mod x;` files are.
    fn file(&mut self, path: &Path, cfg: &parser::Cfg, below: Option<PathBuf>, dir: &Path, id: &str) -> Result<Vec<ast::Item>, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let first = self.files.len() as u32 * LINES_PER_FILE;
        self.files.push(path.display().to_string());
        // The name ends up in a comment of the output, so a line break in a file name must not get there.
        let inside = path.strip_prefix(dir).unwrap_or(path).to_string_lossy().replace('\\', "/").replace(|c: char| c.is_control(), "?");
        self.names.push(if id.is_empty() { inside } else { format!("{id}/{inside}") });
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.loading.contains(&canon) {
            self.refused.push((first + 1, "modules that load each other".into()));
            return Ok(vec![]);
        }
        self.loading.push(canon);
        let below = below.unwrap_or_else(|| {
            let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
            match path.file_stem().and_then(|s| s.to_str()) {
                Some("main" | "lib" | "mod") | None => dir,
                Some(stem) => dir.join(stem),
            }
        });
        let read = match parser::parse_file(&src, cfg, &mut self.ids, first) {
            Ok(parsed) => {
                self.refused.extend(parsed.refusals);
                let mut r = refuse::Refuser::new();
                r.file(&parsed.file);
                self.refused.extend(r.found);
                let mut items = parsed.file.items;
                let here = path.parent().unwrap_or(Path::new("")).to_path_buf();
                self.modules(&mut items, cfg, &below, &here, dir, id).map(|()| items)
            }
            Err(e) => {
                self.refused.push((e.line, format!("syntax this translator does not read: {}", e.what)));
                Ok(vec![])
            }
        };
        self.loading.pop();
        read
    }

    /// Reads the files of the `mod x;` items. `below` is where their files are looked for, and `base`
    /// is what a `#[path]` is relative to: the folder of the file for the modules in it, and the folder
    /// of an inline module for those inside it.
    fn modules(&mut self, items: &mut [ast::Item], cfg: &parser::Cfg, below: &Path, base: &Path, dir: &Path, id: &str) -> Result<(), String> {
        for item in items {
            let ast::ItemKind::Mod { name, items } = &mut item.kind else { continue };
            let named = item.attrs.iter().find(|a| a.name == "path").map(|a| a.tokens.iter().find_map(|t| if let lexer::Tok::Str(s) = &t.tok { Some(s.clone()) } else { None }));
            if let Some(n) = name.strip_suffix(';') {
                let n = n.to_string();
                let flat = below.join(format!("{n}.rs"));
                if let Some(named) = named {
                    // `#[path = "x.rs"]` names the file. It must stay inside the crate's own folder.
                    let Some(file) = named.and_then(|f| inside(&base.join(f), dir)) else {
                        self.refused.push((item.line, "the attribute #[path] without a file name inside the crate's folder".into()));
                        continue;
                    };
                    let own = file.parent().unwrap_or(Path::new("")).to_path_buf();
                    *items = self.file(&file, cfg, Some(own), dir, id)?;
                } else if flat.is_file() {
                    *items = self.file(&flat, cfg, Some(below.join(&n)), dir, id)?;
                } else {
                    *items = self.file(&below.join(&n).join("mod.rs"), cfg, Some(below.join(&n)), dir, id)?;
                }
                *name = n;
            } else if name.ends_with('!') {
                self.modules(items, cfg, below, base, dir, id)?;
            } else {
                // An inline module is a folder of its own, or the one its `#[path = "folder"]` names.
                let (inner, base) = match named.flatten().and_then(|f| inside(&base.join(f), dir)) {
                    Some(own) => (own.clone(), own),
                    // Inside an inline module, a `#[path]` goes by the folder `below` names: for a file called
                    // `foo.rs` that is `foo/`, not the folder `foo.rs` is in.
                    None => (below.join(name.as_str()), below.join(name.as_str())),
                };
                self.modules(items, cfg, &inner, &base, dir, id)?;
            }
        }
        Ok(())
    }
}

/// `path` without its `.` and `..`, if it is then still inside `root`; also when both exist and a link would lead out.
fn inside(path: &Path, root: &Path) -> Option<PathBuf> {
    fn plain(p: &Path) -> Option<PathBuf> {
        let mut out = PathBuf::new();
        for part in p.components() {
            match part {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    if !out.pop() {
                        return None;
                    }
                }
                other => out.push(other),
            }
        }
        Some(out)
    }
    // A root given as `lib.rs` has no folder in it, so both are made absolute first.
    let (path, root) = (plain(&std::path::absolute(path).ok()?)?, plain(&std::path::absolute(root).ok()?)?);
    if !path.starts_with(&root) {
        return None;
    }
    if let (Ok(real), Ok(top)) = (std::fs::canonicalize(&path), std::fs::canonicalize(&root))
        && !real.starts_with(top)
    {
        return None;
    }
    Some(path)
}

/// The crates around the input: `--crate`, `--feature` and `--link`.
#[derive(Default)]
struct Crates {
    all: bool,
    /// Id and root file, in the order given.
    roots: Vec<(String, PathBuf)>,
    features: Vec<(String, String)>,
    /// Who depends (empty for the input), the name it uses, and on what.
    links: Vec<(String, String, String)>,
}

impl Crates {
    fn cfg(&self, base: &parser::Cfg, id: &str) -> parser::Cfg {
        let mut cfg = base.clone();
        cfg.pairs.extend(self.features.iter().filter(|f| f.0 == id).map(|f| ("feature".to_string(), f.1.clone())));
        cfg
    }
}

fn translate(out: &Path, cfg: &parser::Cfg, crates: &Crates, inputs: &[String]) -> Result<(Vec<String>, Vec<Refusal>), String> {
    let mut written = Vec::new();
    let mut refused = Vec::new();
    for input in inputs {
        let mut loader = Loader { ids: 0, files: vec![], names: vec![], refused: vec![], loading: vec![] };
        let path = Path::new(input);
        let mut items = loader.root(path, &crates.cfg(cfg, ""), "")?;
        let mut deps = Vec::new();
        for (id, root) in &crates.roots {
            deps.push((id, loader.root(root, &crates.cfg(cfg, id), id)?));
        }
        // What the standard library declares and translations need, after the program's own lines.
        let mut ids = loader.ids;
        let prelude = parser::parse_file(include_str!("prelude.rs"), cfg, &mut ids, 999 * LINES_PER_FILE);
        items.extend(prelude.map_err(|e| format!("the built-in declarations: {}", e.what))?.file.items);
        let mut text = String::new();
        if loader.refused.is_empty() {
            let mut prog = program::Program::build(&items, false);
            let mut modules = std::collections::HashMap::from([("", 0)]);
            for (id, items) in &deps {
                modules.insert(id.as_str(), prog.add_crate(id, items));
            }
            for (from, name, to) in &crates.links {
                let (Some(&from), Some(&to)) = (modules.get(from.as_str()), modules.get(to.as_str())) else {
                    return Err(format!("--link {from}:{name}={to} names a crate that was not given"));
                };
                prog.mods[from].externs.insert(name.clone(), to);
            }
            let done = emit::translate(&prog, &loader.names, crates.all);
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
