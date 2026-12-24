//! `import`: every file a program uses is appended to its source, each behind a marker line, so
//! that one text is the whole program. That text is what gets compiled, embedded and decompiled.

use crate::git::{self, HOST};
use crate::inline;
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

/// The line number of a line of the whole text inside its own section (the main file or a module), not moved
/// by inline blocks.
pub fn section_line(source: &str, line: u32) -> u32 {
    split(source).iter().rev().find(|s| s.line <= line).map_or(line, |s| line - s.line + 1)
}

/// Which module a line of the whole text is in, and its line number there. A line translated from
/// an inline block is reported where the block is.
pub fn locate(source: &str, line: u32) -> (Option<&str>, u32) {
    let sections = split(source);
    let Some(s) = sections.iter().rev().find(|s| s.line <= line) else { return (None, line) };
    let here = line - s.line + 1;
    (s.spec, inline::origins(s.text).take_while(|o| o.0 <= here).last().map_or(here, |o| o.1))
}

/// Path and version. Only an address has one.
fn versioned(spec: &str) -> (&str, Option<&str>) {
    match spec.split_once('@') {
        Some((path, version)) if path.starts_with(HOST) => (path, Some(version)),
        _ => (spec, None),
    }
}

/// What a module is called in code: the last part of its path.
pub fn name_of(spec: &str) -> &str {
    let path = versioned(spec).0;
    path.rsplit('/').next().unwrap_or(path)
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
            let (file, version) = versioned(path);
            let file = file.strip_suffix(".bt").unwrap_or(file);
            out.push((w[0].line, version.map_or_else(|| file.to_string(), |v| format!("{file}@{v}"))));
        }
    }
    out
}

/// A file still to be looked through for imports.
struct Pending {
    /// Folder it is in, as imports from it are written: from the main file's, or an address.
    folder: String,
    /// Its name for messages.
    label: String,
    line: u32,
    text: String,
    /// For a fetched file: its repository's address and the folder holding it.
    fence: Option<(String, PathBuf)>,
}

/// `spec` with `.` and `..` worked out; `None` when it climbs out of `repo`.
fn within(repo: &str, spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for p in spec.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p),
        }
    }
    let out = parts.join("/");
    out.strip_prefix(repo)?.starts_with('/').then_some(out)
}

/// Windows editors start a UTF-8 file with a byte order mark. It is not part of the program.
pub fn strip_mark(source: &mut String) {
    if source.starts_with('\u{feff}') {
        source.remove(0);
    }
}

/// `source`, read from `path`, with everything it imports appended.
pub fn bundle(path: &Path, source: String) -> Result<String, String> {
    let root = path.parent().unwrap_or_else(|| Path::new(""));
    let source = inline::expand(source, &path.display().to_string())?;
    // Module name to the file it was read from; `None` when the text already carries it.
    let mut seen: HashMap<String, Option<PathBuf>> =
        split(&source).iter().filter_map(|s| s.spec).map(|s| (name_of(s).to_string(), None)).collect();
    let mut queue: VecDeque<Pending> = split(&source)
        .iter()
        .map(|s| {
            let folder = s.spec.and_then(|s| s.rsplit_once('/')).map_or("", |s| s.0);
            let label = s.spec.map_or_else(|| path.display().to_string(), |s| root.join(format!("{s}.bt")).display().to_string());
            Pending { folder: folder.to_string(), label, line: s.line, text: s.text.to_string(), fence: None }
        })
        .collect();
    let mut out = source;
    while let Some(Pending { folder, label: from, line: start, text, fence }) = queue.pop_front() {
        // A file that does not lex is reported by the compiler.
        let Ok(toks) = lex(&text, 1, 1) else { continue };
        for (line, import) in imports(&toks) {
            let fail = |why: String| Err(format!("{from}:{}: error: {why}", start + line - 1));
            let (import, version) = versioned(&import);
            if Path::new(import).is_absolute() {
                return fail("an import path starts from the importing file's folder".into());
            }
            // Text that already carries a module needs nothing read or fetched for it.
            if seen.get(name_of(import)) == Some(&None) {
                continue;
            }
            let address = import.starts_with(HOST);
            if !address && import.rsplit('/').next().is_some_and(|last| last.contains('@')) {
                return fail(format!("'{import}': only an address has a version, as in {HOST}user/repo/file@v1"));
            }
            // What the module is called in the whole text, and for a fetched one the repository
            // it belongs to.
            let (spec, fence) = if address {
                let (repo, _) = match git::split(import) {
                    Ok(parts) => parts,
                    Err(why) => return fail(why),
                };
                let Some(version) = version else {
                    return fail(format!("'{import}' needs a version: add @ and a tag, a branch or a commit"));
                };
                match git::checkout(&root.join("bt.lock"), &repo, version) {
                    Ok(dir) => (import.to_string(), Some((format!("{HOST}{repo}"), dir))),
                    Err(why) => return fail(why),
                }
            } else if let Some((repo, dir)) = &fence {
                if import.contains(['\\', ':']) {
                    return fail("an import path starts from the importing file's folder".into());
                }
                let Some(spec) = within(repo, &format!("{folder}/{import}")) else {
                    return fail(format!("'{import}' is outside its repository"));
                };
                (spec, Some((repo.clone(), dir.clone())))
            } else if folder.is_empty() {
                (import.to_string(), None)
            } else {
                (format!("{folder}/{import}"), None)
            };
            let name = name_of(&spec).to_string();
            let word = !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_alphanumeric() || c == '_');
            if name.is_empty() || !word || matches!(name.as_str(), "int" | "float" | "bool" | "str") {
                return fail(format!("'{name}' cannot be a module name: use letters, digits and '_'"));
            }
            // A bare name may be a crate `bt add` translated; that comes before a file beside us.
            let added = match &fence {
                None if folder.is_empty() && !spec.contains('/') => match crate::package::resolve(root, &spec) {
                    Ok(found) => found,
                    Err(why) => return fail(why),
                },
                _ => None,
            };
            let file = match &fence {
                _ if added.is_some() => added.unwrap_or_default(),
                Some((repo, dir)) => dir.join(format!("{}.bt", &spec[repo.len() + 1..])),
                None => root.join(format!("{spec}.bt")),
            };
            if let Some(other) = seen.get(&name) {
                // A module found as .ez the first time is the same file when it is named again.
                let here = std::fs::canonicalize(&file).ok().or_else(|| std::fs::canonicalize(file.with_extension("ez")).ok());
                if other.as_ref().and_then(|o| std::fs::canonicalize(o).ok()) != here {
                    return fail(format!("two different modules are called '{name}'"));
                }
                continue;
            }
            // A module written in EZwrap is used as the BackTape it becomes, when there is no .bt beside it.
            let mut file = file;
            let read = match std::fs::read_to_string(&file) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && fence.is_none() && file.with_extension("ez").is_file() => {
                    file = file.with_extension("ez");
                    std::fs::read_to_string(&file).map(|text| match crate::ezwrap::read_module(&file, &text) {
                        Some(done) => Ok(done),
                        None => Err(format!("{}: the brackets do not balance", file.display())),
                    })
                }
                other => other.map(Ok),
            };
            let module = match read {
                Ok(Ok(mut module)) => {
                    strip_mark(&mut module);
                    module
                }
                Ok(Err(why)) => return fail(why),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // A module from a repository has no folder of the user's to point at.
                    return fail(if fence.is_some() {
                        format!("cannot find the module '{spec}': that repository has no file {name}.bt there")
                    } else {
                        format!("cannot find the module '{spec}': there is no file {}\n  help: put {spec}.bt beside this file, or add it with 'bt add'", file.display())
                    });
                }
                Err(e) => return fail(format!("cannot read {}: {e}", file.display())),
            };
            if let Some((_, dir)) = &fence {
                let inside = std::fs::canonicalize(&file).ok().zip(std::fs::canonicalize(dir).ok()).is_some_and(|(f, d)| f.starts_with(d));
                if !inside {
                    return fail(format!("'{spec}' is outside its repository"));
                }
                if module.lines().any(|l| l.starts_with(MARK)) {
                    return fail(format!("'{spec}' holds a '//bt:module' line, which a fetched module cannot"));
                }
            }
            // A fetched module is someone else's: translating its blocks would read their headers
            // from this computer, so it carries BackTape only.
            // A tryout looks at the module's own text first: expanding a foreign block would ask for a translator.
            if crate::tryout::is_on() {
                crate::tryout::refuse(&module).map_err(|e| e.show(&file.display().to_string(), &module))?;
            }
            let module = if fence.is_none() { inline::expand(module, &file.display().to_string())? } else { module };
            seen.insert(name, Some(file.clone()));
            if !out.ends_with('\n') {
                out.push('\n');
            }
            let start = out.lines().count() as u32 + 2;
            out.push_str(&format!("{MARK}{spec}\n{module}"));
            let folder = spec.rsplit_once('/').map_or("", |s| s.0).to_string();
            queue.push_back(Pending { folder, label: file.display().to_string(), line: start, text: module, fence });
        }
    }
    Ok(out)
}
