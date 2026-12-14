//! `import`: every file a program uses is appended to its source, each behind a marker line, so
//! that one text is the whole program. That text is what gets compiled, embedded and decompiled.

use crate::lex::{Part, Tok, lex};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// Starts a carried module: the rest of the line is its path from the main file, without `.bt`.
const MARK: &str = "//bt:module ";

pub struct Section<'a> {
    /// `None` for the main file.
    pub spec: Option<&'a str>,
    /// Line of the whole text where this section starts.
    pub line: u32,
    pub text: &'a str,
}

/// The main file, then each carried module.
pub fn split(source: &str) -> Vec<Section<'_>> {
    let mut out = vec![Section { spec: None, line: 1, text: "" }];
    let (mut start, mut at, mut line) = (0, 0, 1);
    for l in source.split_inclusive('\n') {
        if let Some(spec) = l.strip_prefix(MARK) {
            out.last_mut().unwrap().text = &source[start..at];
            out.push(Section { spec: Some(spec.trim_end()), line: line + 1, text: "" });
            start = at + l.len();
        }
        at += l.len();
        line += 1;
    }
    out.last_mut().unwrap().text = &source[start..];
    out
}

/// Which module a line of the whole text is in, and its line number there.
pub fn locate(source: &str, line: u32) -> (Option<&str>, u32) {
    split(source)
        .iter()
        .rev()
        .find(|s| s.line <= line)
        .map_or((None, line), |s| (s.spec, line - s.line + 1))
}

/// What a module is called in code: the last part of its path.
pub fn name_of(spec: &str) -> &str {
    spec.rsplit('/').next().unwrap_or(spec)
}

/// The `import "..."` statements among these tokens: line and path.
pub fn imports(toks: &[crate::lex::Token]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for (i, w) in toks.windows(2).enumerate() {
        let first = i == 0 || matches!(toks[i - 1].tok, Tok::Newline | Tok::Punct(";"));
        if first
            && matches!(&w[0].tok, Tok::Ident(s) if s == "import")
            && let Tok::Str(parts) = &w[1].tok
            && let [Part::Lit(path)] = &parts[..]
        {
            out.push((w[0].line, path.strip_suffix(".bt").unwrap_or(path).to_string()));
        }
    }
    out
}

/// `source`, read from `path`, with everything it imports appended.
pub fn bundle(path: &Path, source: String) -> Result<String, String> {
    let root = path.parent().unwrap_or_else(|| Path::new(""));
    // Module name to the file it was read from; `None` when the text already carries it.
    let mut seen: HashMap<String, Option<PathBuf>> =
        split(&source).iter().filter_map(|s| s.spec).map(|s| (name_of(s).to_string(), None)).collect();
    // Folder of the importing file (from the main file's), its name for messages, its text.
    let mut queue: VecDeque<(String, String, u32, String)> = split(&source)
        .iter()
        .map(|s| {
            let folder = s.spec.and_then(|s| s.rsplit_once('/')).map_or("", |s| s.0);
            let label = s.spec.map_or_else(|| path.display().to_string(), |s| root.join(format!("{s}.bt")).display().to_string());
            (folder.to_string(), label, s.line, s.text.to_string())
        })
        .collect();
    let mut out = source;
    while let Some((folder, from, start, text)) = queue.pop_front() {
        // A file that does not lex is reported by the compiler.
        let Ok(toks) = lex(&text, 1, 1) else { continue };
        for (line, import) in imports(&toks) {
            let fail = |why: String| Err(format!("{from}:{}: error: {why}", start + line - 1));
            if Path::new(&import).is_absolute() {
                return fail("an import path starts from the importing file's folder".into());
            }
            let spec = if folder.is_empty() { import } else { format!("{folder}/{import}") };
            let name = name_of(&spec).to_string();
            let word = !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_alphanumeric() || c == '_');
            if name.is_empty() || !word || matches!(name.as_str(), "int" | "float" | "bool" | "str") {
                return fail(format!("'{name}' cannot be a module name: use letters, digits and '_'"));
            }
            let file = root.join(format!("{spec}.bt"));
            match seen.get(&name) {
                Some(None) => continue,
                Some(Some(other)) => {
                    if std::fs::canonicalize(other).ok() != std::fs::canonicalize(&file).ok() {
                        return fail(format!("two different modules are called '{name}'"));
                    }
                    continue;
                }
                None => {}
            }
            let module = match std::fs::read_to_string(&file) {
                Ok(module) => module,
                Err(e) => return fail(format!("cannot read {}: {e}", file.display())),
            };
            seen.insert(name, Some(file.clone()));
            if !out.ends_with('\n') {
                out.push('\n');
            }
            let start = out.lines().count() as u32 + 2;
            out.push_str(&format!("{MARK}{spec}\n{module}"));
            let folder = spec.rsplit_once('/').map_or("", |s| s.0).to_string();
            queue.push_back((folder, file.display().to_string(), start, module));
        }
    }
    Ok(out)
}
