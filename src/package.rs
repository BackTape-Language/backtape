//! `bt add`, `bt remove`, `bt update` and `bt translate`: foreign source becomes BackTape, by way of
//! the features. `bt add` asks the user's `cargo` which crates make up a dependency and where their
//! sources are; nothing of theirs is ever run.

use crate::json::{self, Value};
use crate::{feature, sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set by `--allow-edited`: build from `bt_modules` files that no longer match `bt.lock`.
pub static ALLOW_EDITED: AtomicBool = AtomicBool::new(false);

const MANIFEST: &str = "bt.toml";
const LOCK: &str = "bt.lock";
const MODULES: &str = "bt_modules";
/// The name of the throwaway project `cargo` resolves.
const SCRATCH: &str = "bt-scratch";

/// One `bt.toml` dependency.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Wanted {
    pub version: String,
    pub features: Vec<String>,
    pub no_default: bool,
    pub path: Option<String>,
}

type Manifest = BTreeMap<String, Wanted>;

// ---- bt.toml ----

fn quoted(s: &str) -> Result<String, String> {
    let s = s.trim();
    let inner = s.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
    inner.filter(|s| !s.contains(['"', '\\'])).map(str::to_string).ok_or_else(|| format!("expected a quoted value, found {s}"))
}

/// The fields of `{ a = "x", b = ["y"], c = false }`, splitting only at the outer commas.
fn fields(table: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let (mut depth, mut in_quotes, mut start) = (0, false, 0);
    for (i, c) in table.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            '[' if !in_quotes => depth += 1,
            ']' if !in_quotes => depth -= 1,
            ',' if !in_quotes && depth == 0 => {
                out.push(&table[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&table[start..]);
    out.iter().filter_map(|f| f.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect()
}

fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut out = Manifest::new();
    let mut inside = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            inside = line == "[dependencies]";
            continue;
        }
        if !inside {
            continue;
        }
        let fail = |why: String| format!("{MANIFEST}:{}: {why}", n + 1);
        let (name, value) = line.split_once('=').ok_or_else(|| fail("expected name = value".into()))?;
        let (name, value) = (name.trim(), value.trim());
        check_name(name).map_err(fail)?;
        let mut w = Wanted::default();
        match value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            None => w.version = quoted(value).map_err(fail)?,
            Some(table) => {
                for (key, value) in fields(table) {
                    match key {
                        "version" => w.version = quoted(value).map_err(fail)?,
                        "path" => w.path = Some(quoted(value).map_err(fail)?),
                        "default-features" => w.no_default = value == "false",
                        "features" => {
                            let list = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')).ok_or_else(|| fail("features is a list".into()))?;
                            for f in list.split(',').filter(|f| !f.trim().is_empty()) {
                                w.features.push(quoted(f).map_err(fail)?);
                            }
                        }
                        other => return Err(fail(format!("'{other}' is not something {MANIFEST} holds"))),
                    }
                }
            }
        }
        out.insert(name.to_string(), w);
    }
    Ok(out)
}

/// The `[dependencies]` of a manifest, also what the scratch project is given.
fn dependencies(m: &Manifest) -> String {
    let mut out = String::from("[dependencies]\n");
    for (name, w) in m {
        let mut parts = Vec::new();
        if !w.version.is_empty() {
            parts.push(format!("version = \"{}\"", w.version));
        }
        if let Some(p) = &w.path {
            parts.push(format!("path = \"{p}\""));
        }
        if !w.features.is_empty() {
            let list: Vec<String> = w.features.iter().map(|f| format!("\"{f}\"")).collect();
            parts.push(format!("features = [{}]", list.join(", ")));
        }
        if w.no_default {
            parts.push("default-features = false".into());
        }
        out.push_str(&format!("{name} = {{ {} }}\n", parts.join(", ")));
    }
    out
}

fn check_name(name: &str) -> Result<(), String> {
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(())
    } else {
        Err(format!("'{name}' is not a crate name"))
    }
}

fn read_manifest(project: &Path) -> Result<Manifest, String> {
    match std::fs::read_to_string(project.join(MANIFEST)) {
        Ok(text) => parse_manifest(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Manifest::new()),
        Err(e) => Err(format!("cannot read {MANIFEST}: {e}")),
    }
}

// ---- what `import` finds ----

/// The translated file `import "NAME"` means, when `bt.toml` in `project` lists such a crate.
/// `None` when it does not.
pub fn resolve(project: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    if !project.join(MANIFEST).is_file() {
        return Ok(None);
    }
    let lock = std::fs::read_to_string(project.join(LOCK)).unwrap_or_default();
    // `module NAME FILE SHA256`, one for each dependency with a library.
    let found = lock.lines().map(|l| l.split(' ').collect::<Vec<_>>()).find(|p| p.len() == 4 && p[0] == "module" && p[1] == name);
    let Some(entry) = found else {
        return match read_manifest(project)?.contains_key(name) {
            true => Err(format!("'{name}' is in {MANIFEST} but not in {LOCK}: run bt update")),
            false => Ok(None),
        };
    };
    let relative = Path::new(entry[2]);
    if !relative.components().all(|c| matches!(c, std::path::Component::Normal(_))) || !relative.starts_with(MODULES) {
        return Err(format!("{LOCK} names a file outside {MODULES}: {}", entry[2]));
    }
    let file = project.join(relative);
    let text = std::fs::read(&file).map_err(|e| format!("cannot read {}: {e} (run bt update)", file.display()))?;
    if hex(&sha256::sha256(&text)) != entry[3] && !ALLOW_EDITED.load(Ordering::Relaxed) {
        return Err(format!("{} has changed since bt add wrote it. Run bt update to restore it, or pass --allow-edited to build with the change", entry[2]));
    }
    Ok(Some(file))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- the report a feature prints ----

pub struct Report {
    pub written: Vec<String>,
    pub refused: Vec<Refused>,
}

pub struct Refused {
    pub file: String,
    pub line: u32,
    pub construct: String,
}

impl Refused {
    /// The construct, said to be unsupported unless it already says what is wrong.
    pub fn what(&self) -> String {
        let said = ["not supported", "not understood", "do not agree", "does not read"].iter().any(|w| self.construct.contains(w));
        if said { self.construct.clone() } else { format!("{} is not supported", self.construct) }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.what())
    }
}

/// Runs `FEATURE translate` and reads what it says.
pub fn feature_translate(name: &str, args: &[String]) -> Result<Report, String> {
    let out = feature::run(name, args)?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("the {name} feature failed: {}", why.trim()));
    }
    let report = json::parse(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("the {name} feature printed something else than a report: {e}"))?;
    Ok(Report {
        written: report.get("written").list().iter().map(|v| v.str().to_string()).collect(),
        refused: report
            .get("refused")
            .list()
            .iter()
            .map(|r| Refused { file: r.get("file").str().to_string(), line: r.get("line").num() as u32, construct: r.get("construct").str().to_string() })
            .collect(),
    })
}

// ---- resolving with cargo ----

struct Package {
    name: String,
    version: String,
    manifest: PathBuf,
    /// Its library's root file, or a program's `main.rs`.
    root: PathBuf,
    /// The name code calls it by, unless a dependency renames it.
    lib: String,
    is_lib: bool,
    /// Why it cannot be translated at all.
    barrier: Option<&'static str>,
    features: Vec<String>,
    /// Normal dependencies: the name used in code, and the package id.
    deps: Vec<(String, String)>,
}

struct Tree {
    packages: BTreeMap<String, Package>,
    /// The crate cargo was run on.
    root: String,
}

fn triple() -> String {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
    let os = if cfg!(target_os = "macos") { "apple-darwin" } else if cfg!(windows) { "pc-windows-msvc" } else { "unknown-linux-gnu" };
    format!("{arch}-{os}")
}

fn read_metadata(text: &str) -> Result<Tree, String> {
    let meta = json::parse(text).map_err(|e| format!("cargo metadata: {e}"))?;
    let mut packages = BTreeMap::new();
    for p in meta.get("packages").list() {
        let mut lib = None;
        let mut bin = None;
        let mut barrier = None;
        for t in p.get("targets").list() {
            let kinds: Vec<&str> = t.get("kind").list().iter().map(Value::str).collect();
            let entry = (t.get("name").str().replace('-', "_"), PathBuf::from(t.get("src_path").str()));
            if kinds.contains(&"proc-macro") {
                barrier = Some("it is a procedural macro");
                lib = Some(entry);
            } else if kinds.contains(&"custom-build") {
                barrier = Some("it has a build script (build.rs)");
            } else if kinds.iter().any(|k| matches!(*k, "lib" | "rlib" | "dylib" | "cdylib" | "staticlib")) {
                lib = Some(entry);
            } else if kinds.contains(&"bin") && bin.is_none() {
                bin = Some(entry);
            }
        }
        let is_lib = lib.is_some();
        let Some((lib, root)) = lib.or(bin) else { continue };
        packages.insert(
            p.get("id").str().to_string(),
            Package {
                name: p.get("name").str().to_string(),
                version: p.get("version").str().to_string(),
                manifest: p.get("manifest_path").str().into(),
                root,
                lib,
                is_lib,
                barrier,
                features: Vec::new(),
                deps: Vec::new(),
            },
        );
    }
    for node in meta.get("resolve").get("nodes").list() {
        let Some(package) = packages.get_mut(node.get("id").str()) else { continue };
        package.features = node.get("features").list().iter().map(|f| f.str().to_string()).collect();
        package.deps = node
            .get("deps")
            .list()
            .iter()
            // A normal dependency has a kind of null; dev and build ones are not part of it.
            .filter(|d| d.get("dep_kinds").list().iter().any(|k| matches!(k.get("kind"), Value::Null)))
            .map(|d| (d.get("name").str().to_string(), d.get("pkg").str().to_string()))
            .collect();
    }
    let root = meta.get("resolve").get("root").str().to_string();
    Ok(Tree { packages, root })
}

/// The checksum `Cargo.lock` records for a registry package; empty for a folder.
fn checksum(lock: &str, name: &str, version: &str) -> String {
    lock.split("[[package]]")
        .find(|block| block.lines().any(|l| l == format!("name = \"{name}\"")) && block.lines().any(|l| l == format!("version = \"{version}\"")))
        .and_then(|block| block.lines().find_map(|l| l.strip_prefix("checksum = ")))
        .map_or_else(String::new, |c| c.trim_matches('"').to_string())
}

/// A folder that is removed when dropped.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Result<Scratch, String> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("bt-add-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Has `cargo` pick versions and fetch sources. It compiles nothing and runs none of their code.
fn resolve_tree(project: &Path, manifest: &Manifest, work: &Path, keep_versions: bool) -> Result<(Tree, String), String> {
    let crate_dir = work.join("scratch");
    // Folders are given to cargo in full, since the scratch project is elsewhere.
    let mut absolute = manifest.clone();
    for w in absolute.values_mut() {
        if let Some(p) = &w.path {
            let full = project.join(p).canonicalize().map_err(|e| format!("cannot find the crate folder {p}: {e}"))?;
            w.path = Some(full.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string());
        }
        if w.version.is_empty() && w.path.is_none() {
            w.version = "*".into();
        }
    }
    let toml = format!("[package]\nname = \"{SCRATCH}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n{}\n[workspace]\n", dependencies(&absolute));
    write(&crate_dir.join("Cargo.toml"), toml.as_bytes())?;
    write(&crate_dir.join("src/lib.rs"), b"")?;
    let kept = project.join(MODULES).join("Cargo.lock");
    if keep_versions && kept.is_file() {
        std::fs::copy(&kept, crate_dir.join("Cargo.lock")).map_err(|e| format!("cannot copy {}: {e}", kept.display()))?;
    }
    let offline = manifest.values().all(|w| w.path.is_some());
    if !offline {
        eprintln!("bt: asking cargo to resolve and download (this uses the network)");
    }
    metadata(&crate_dir, offline)
}

/// `cargo metadata` in `dir`, and the `Cargo.lock` it leaves there.
fn metadata(dir: &Path, offline: bool) -> Result<(Tree, String), String> {
    let mut cargo = Command::new("cargo");
    cargo.args(["metadata", "--format-version", "1", "--filter-platform", &triple()]).current_dir(dir);
    if offline {
        cargo.arg("--offline");
    }
    let out = cargo.output().map_err(|e| format!("cannot run cargo, which bt add needs on the PATH: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo could not resolve the dependencies:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    // In a workspace it is higher up, and then nothing here needs it.
    let lock = std::fs::read_to_string(dir.join("Cargo.lock")).unwrap_or_default();
    Ok((read_metadata(&String::from_utf8_lossy(&out.stdout))?, lock))
}

/// The version `Cargo.lock` picked.
fn locked_version(lock: &str, name: &str) -> Option<String> {
    lock.split("[[package]]")
        .find(|block| block.lines().any(|l| l == format!("name = \"{name}\"")))
        .and_then(|block| block.lines().find_map(|l| l.strip_prefix("version = ")))
        .map(|v| v.trim_matches('"').to_string())
}

/// Where cargo keeps the source of the crates it downloaded: `$CARGO_HOME/registry/src`.
fn registry_sources() -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| {
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        std::env::var_os(var).map(|h| PathBuf::from(h).join(".cargo"))
    });
    Some(home?.join("registry/src"))
}

/// A crate with no library: cargo will not list it as a dependency, so it is resolved by itself.
fn resolve_program(project: &Path, name: &str, wanted: &Wanted, lock: &str, work: &Path) -> Result<Tree, String> {
    let unknown = || format!("cargo did not resolve '{name}'");
    if let Some(p) = &wanted.path {
        // Where it is, so that the folders it depends on are still beside it.
        return metadata_in_place(&project.join(p), true);
    }
    // A downloaded one is copied out, so that nothing is written into cargo's registry.
    let version = locked_version(lock, name).ok_or_else(unknown)?;
    let registries = std::fs::read_dir(registry_sources().ok_or_else(unknown)?).map_err(|_| unknown())?;
    let source = registries.flatten().map(|r| r.path().join(format!("{name}-{version}"))).find(|d| d.is_dir()).ok_or_else(unknown)?;
    let copy = work.join(format!("program-{name}"));
    copy_dir(&source, &copy).map_err(|e| format!("cannot copy the source of {name}: {e}"))?;
    Ok(metadata(&copy, false)?.0)
}

/// The same for a folder of the user's, which is left as it was found.
fn metadata_in_place(dir: &Path, offline: bool) -> Result<Tree, String> {
    let lock = dir.join("Cargo.lock");
    let had = lock.exists();
    let done = metadata(dir, offline);
    if !had {
        let _ = std::fs::remove_file(lock);
    }
    Ok(done?.0)
}

/// `id` and everything it needs, each once.
fn closure(tree: &Tree, id: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut queue = vec![id.to_string()];
    let mut out = Vec::new();
    while let Some(next) = queue.pop() {
        if !seen.insert(next.clone()) {
            continue;
        }
        if let Some(p) = tree.packages.get(&next) {
            queue.extend(p.deps.iter().map(|d| d.1.clone()));
            out.push(next);
        }
    }
    out[1..].sort();
    out
}

fn label(p: &Package) -> String {
    format!("{}-{}", p.name, p.version)
}

/// Translates one dependency of the project, with all it uses inside the one file.
fn translate_dependency(tree: &Tree, id: &str, out: &Path) -> Result<PathBuf, Vec<String>> {
    let registry = registry_sources().unwrap_or_default();
    let all = closure(tree, id);
    let package = &tree.packages[id];
    let mut refused = Vec::new();
    for dep in &all {
        let p = &tree.packages[dep];
        if let Some(why) = p.barrier {
            refused.push(format!("{}: cannot be translated: {why} ({})\n  It runs code while it is built, which BackTape does not do.", label(p), inside_registry(&p.manifest.display().to_string(), &registry)));
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    let mut args = vec!["translate".to_string(), "--out".into(), out.display().to_string()];
    let ids: BTreeMap<&String, String> = all.iter().map(|d| (d, if d == id { String::new() } else { label(&tree.packages[d]) })).collect();
    for dep in &all {
        let p = &tree.packages[dep];
        let name = &ids[dep];
        if dep != id {
            args.extend(["--crate".into(), format!("{name}={}", p.root.display())]);
        }
        if !p.features.is_empty() {
            args.extend(["--feature".into(), format!("{name}={}", p.features.join(","))]);
        }
        for (used_as, target) in &p.deps {
            if let Some(to) = ids.get(target) {
                args.extend(["--link".into(), format!("{name}:{used_as}={to}")]);
            }
        }
    }
    args.push(package.root.display().to_string());
    let report = feature_translate("rust", &args).map_err(|e| vec![e])?;
    if !report.refused.is_empty() {
        return Err(grouped(&report.refused, &registry));
    }
    report.written.first().map(PathBuf::from).ok_or_else(|| vec![format!("{}: the rust feature wrote nothing", label(package))])
}

/// What a crate was refused for: one entry for each construct, with how many places use it, the
/// first of them, and a sentence on why, most used first.
fn grouped(refused: &[Refused], registry: &Path) -> Vec<String> {
    // A method that is refused gives its result the type `()`, and what is said about that
    // afterwards only repeats the first mistake. A `()` inside a type that is fine says nothing of the kind.
    let follows = |r: &Refused| {
        let c = r.construct.as_str();
        c.ends_with(" on ()") || c == "this cannot be looped over" || (c.starts_with("types do not agree") && c.rsplit(": ").next().is_some_and(|pair| pair.split(" and ").any(|t| t == "()")))
    };
    let own: Vec<&Refused> = refused.iter().filter(|r| !follows(r)).collect();
    let shown: Vec<&Refused> = if own.is_empty() { refused.iter().collect() } else { own };
    let mut groups: Vec<(String, usize, &Refused)> = Vec::new();
    for r in shown {
        let what = r.what();
        match groups.iter_mut().find(|g| g.0 == what) {
            Some(g) => g.1 += 1,
            None => groups.push((what, 1, r)),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.1));
    // A crate that is refused for twenty reasons needs its first few, not all of them.
    let (more, places) = (groups.len().saturating_sub(MOST_KINDS), groups.iter().skip(MOST_KINDS).map(|g| g.1).sum::<usize>());
    groups.truncate(MOST_KINDS);
    let rest = (more > 0).then(|| format!("and {more} more kinds of thing, in {places} places"));
    groups
        .into_iter()
        .map(|(what, count, first)| {
            let at = format!("{}:{}", inside_registry(&first.file, registry), first.line);
            let mut text = if count == 1 { format!("{what} ({at})") } else { format!("{what} ({count} places, first at {at})") };
            if let Some(why) = why_refused(&first.construct) {
                text.push_str(&format!("\n  {why}"));
            }
            text
        })
        .chain(rest)
        .collect()
}

/// How many different refusals of one crate are listed.
const MOST_KINDS: usize = 6;

/// A file of a downloaded crate without the long path to cargo's cache in front of it, written with
/// `/` whatever the system uses. `registry` is cargo's `registry/src`; a path that is not below it
/// is only given the same slashes.
fn inside_registry(file: &str, registry: &Path) -> String {
    let file = file.replace('\\', "/");
    let root = registry.to_string_lossy().replace('\\', "/");
    let root = root.trim_end_matches('/');
    // `registry/src/INDEX/crate-1.0.0/...`: below the root, the folder of the index comes first.
    match file.strip_prefix(root).and_then(|rest| rest.strip_prefix('/')).filter(|_| !root.is_empty()).and_then(|rest| rest.split_once('/')) {
        Some((_, crate_file)) => crate_file.to_string(),
        None => file,
    }
}

/// One sentence on why BackTape does not take a construct, where there is something to say.
fn why_refused(construct: &str) -> Option<&'static str> {
    let any = |words: &[&str]| words.iter().any(|w| construct.contains(w));
    Some(if any(&["std::mem"]) {
        "Functions such as mem::swap and mem::replace are not translated yet."
    } else if any(&["unsafe", "raw pointer", "std::ptr"]) {
        "BackTape has no raw memory, so code that reaches into memory itself cannot be translated."
    } else if any(&["u128", "i128"]) {
        "BackTape's whole numbers are 64 bits wide."
    } else if any(&["impl Trait"]) {
        "BackTape cannot hold or return a value that is only known by what it can do."
    } else if any(&["dyn Trait"]) {
        "BackTape has no value whose type is only decided while the program runs."
    } else if any(&["const generics"]) {
        "BackTape's generics are over types, not over numbers."
    } else if any(&["build script", "procedural macro"]) {
        "It runs code while it is built, which BackTape does not do."
    } else if any(&["std::io", "std::fs", "std::process", "std::thread", "std::net", "std::env"]) {
        "BackTape reaches the outside world with print!, read!, write!, open! and args!, not through this."
    } else if construct.starts_with("the method ") {
        "This method of Rust's library is not translated yet."
    } else {
        return None;
    })
}

/// A translated file that is no longer what was written.
fn edited(project: &Path) -> Option<String> {
    let lock = std::fs::read_to_string(project.join(LOCK)).unwrap_or_default();
    lock.lines().map(|l| l.split(' ').collect::<Vec<_>>()).filter(|p| p.len() == 4 && matches!(p[0], "module" | "program")).find_map(|p| {
        let text = std::fs::read(project.join(p[2])).ok()?;
        (hex(&sha256::sha256(&text)) != p[3]).then(|| p[2].to_string())
    })
}

/// Translates everything `manifest` asks for and only then replaces `bt_modules`, `bt.toml` and
/// `bt.lock`. Returns what to tell the user.
fn install(project: &Path, mut manifest: Manifest, keep_versions: bool) -> Result<String, String> {
    feature::path("rust")?;
    // `bt update` is how an edit is thrown away; nothing else may do it.
    if keep_versions && let Some(file) = edited(project) {
        return Err(format!("{file} has changed since bt add wrote it, and this would discard the edit: copy your change elsewhere, then run bt update"));
    }
    let work = Scratch::new()?;
    let new = work.0.join(MODULES);
    let mut lock_lines = Vec::new();
    let mut told = String::new();
    if !manifest.is_empty() {
        let (tree, cargo_lock) = resolve_tree(project, &manifest, &work.0, keep_versions)?;
        let direct = &tree.packages[&tree.root].deps;
        let mut refused = Vec::new();
        let mut locked = BTreeSet::new();
        for (name, wanted) in manifest.iter_mut() {
            let found = direct.iter().map(|d| &d.1).find(|id| tree.packages.get(*id).is_some_and(|p| p.name == *name));
            let alone;
            let (tree, id) = match found {
                Some(id) => (&tree, id.clone()),
                None => {
                    alone = resolve_program(project, name, wanted, &cargo_lock, &work.0)?;
                    let root = alone.root.clone();
                    (&alone, root)
                }
            };
            let id = id.as_str();
            let package = &tree.packages[id];
            let out = work.0.join("out").join(label(package));
            match translate_dependency(tree, id, &out) {
                Ok(written) => {
                    let stem = if package.is_lib { package.lib.as_str() } else { "main" };
                    let relative = format!("{MODULES}/{}/{stem}.bt", label(package));
                    let text = std::fs::read(&written).map_err(|e| format!("cannot read {}: {e}", written.display()))?;
                    write(&work.0.join(&relative), &text)?;
                    let sum = hex(&sha256::sha256(&text));
                    if package.is_lib {
                        lock_lines.push(format!("module {} {relative} {sum}", package.lib));
                        let nothing = String::from_utf8_lossy(&text).lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with("//"));
                        let empty = if nothing { " (nothing in it could be translated, so the module is empty)" } else { "" };
                        told.push_str(&format!("added {} {}: import \"{}\"{empty}\n", package.name, package.version, package.lib));
                    } else {
                        lock_lines.push(format!("program {} {relative} {sum}", package.name));
                        told.push_str(&format!("added the program {} {}: bt build {relative}\n", package.name, package.version));
                    }
                }
                Err(why) => refused.push(format!("{}\n  (needed by {name})", why.join("\n"))),
            }
            for dep in closure(tree, id) {
                let p = &tree.packages[&dep];
                if locked.insert(dep.clone()) {
                    let sum = checksum(&cargo_lock, &p.name, &p.version);
                    let sum = if sum.is_empty() { "path".into() } else { sum };
                    lock_lines.push(format!("crate {} {} {sum} {}", p.name, p.version, env!("CARGO_PKG_VERSION")));
                }
            }
            if wanted.version.is_empty() && wanted.path.is_none() {
                wanted.version = package.version.clone();
            }
        }
        if !refused.is_empty() {
            refused.push("Nothing was written.".into());
            return Err(refused.join("\n"));
        }
        write(&new.join("Cargo.lock"), cargo_lock.as_bytes())?;
    }
    replace_modules(project, &new)?;
    // Lines of `bt.lock` that record GitHub imports are kept.
    let lock_path = project.join(LOCK);
    let old = std::fs::read_to_string(&lock_path).unwrap_or_default();
    let ours = |l: &str| ["module ", "program ", "crate "].iter().any(|k| l.starts_with(k));
    let mut lines: Vec<String> = old.lines().filter(|l| !ours(l)).map(String::from).collect();
    lines.extend(lock_lines);
    write(&lock_path, lines.iter().map(|l| format!("{l}\n")).collect::<String>().as_bytes())?;
    write(&project.join(MANIFEST), dependencies(&manifest).as_bytes())?;
    Ok(told)
}

fn replace_modules(project: &Path, new: &Path) -> Result<(), String> {
    let target = project.join(MODULES);
    let old = project.join(format!("{MODULES}.old-{}", std::process::id()));
    let fail = |e: std::io::Error| format!("cannot replace {}: {e}", target.display());
    if target.exists() {
        std::fs::rename(&target, &old).map_err(fail)?;
    }
    let moved = if new.exists() { copy_dir(new, &target) } else { Ok(()) };
    match moved {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&old);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&target);
            let _ = std::fs::rename(&old, &target);
            Err(fail(e))
        }
    }
}

/// The temporary folder may be on another disk, where a rename cannot reach.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

// ---- commands ----

const ADD: &str = "usage: bt add NAME[@VERSION] [--features a,b] [--no-default-features] [--path DIR]";

/// Held while a command reads `bt.toml` and writes it back, so two `bt add` at once cannot
/// each save a manifest without the other's crate. The OS frees it if `bt` dies.
pub(crate) fn lock(project: &Path) -> Result<std::fs::File, String> {
    use std::fs::TryLockError;
    let path = project.join(".bt-lock");
    // Read and write access, not append: Windows refuses to lock a file opened only for appending.
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            eprintln!("waiting for another bt command in this folder");
            file.lock().map_err(|e| format!("cannot lock {}: {e}", path.display()))?;
        }
        Err(TryLockError::Error(e)) => return Err(format!("cannot lock {}: {e}", path.display())),
    }
    Ok(file)
}

pub fn add(args: &[String]) -> Result<i32, String> {
    let project = Path::new(".");
    let _lock = lock(project)?;
    let mut manifest = read_manifest(project)?;
    let mut name = None;
    let mut wanted = Wanted::default();
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--features" => wanted.features = rest.next().ok_or(ADD)?.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
            "--no-default-features" => wanted.no_default = true,
            "--path" => wanted.path = Some(rest.next().ok_or(ADD)?.clone()),
            a if !a.starts_with('-') && name.is_none() => {
                let (n, v) = a.split_once('@').unwrap_or((a, ""));
                name = Some(n.to_string());
                wanted.version = v.to_string();
            }
            _ => return Err(ADD.into()),
        }
    }
    let name = name.ok_or(ADD)?;
    check_name(&name)?;
    let odd = |s: &str| s.contains(['"', '\\', '\n']);
    if odd(&wanted.version) || wanted.features.iter().any(|f| odd(f)) || wanted.path.as_deref().is_some_and(|p| p.contains(['"', '\n'])) {
        return Err(ADD.into());
    }
    manifest.insert(name.clone(), wanted);
    let told = install(project, manifest, true)?;
    // Only what was asked for: the rest were reported when they were added.
    let new = [format!("added {name} "), format!("added the program {name} ")];
    told.lines().filter(|l| new.iter().any(|n| l.starts_with(n))).for_each(|l| println!("{l}"));
    Ok(0)
}

pub fn remove(args: &[String]) -> Result<i32, String> {
    let [name] = args else { return Err("usage: bt remove NAME".into()) };
    let project = Path::new(".");
    let _lock = lock(project)?;
    let mut manifest = read_manifest(project)?;
    if manifest.remove(name).is_none() {
        return Err(format!("'{name}' is not in {MANIFEST}"));
    }
    install(project, manifest, true)?;
    println!("removed {name}");
    Ok(0)
}

/// Picks versions again: of everything, or with a name, only after checking it is listed.
pub fn update(args: &[String]) -> Result<i32, String> {
    let project = Path::new(".");
    let _lock = lock(project)?;
    let manifest = read_manifest(project)?;
    match args {
        [] => {}
        [name] if manifest.contains_key(name) => {}
        [name] => return Err(format!("'{name}' is not in {MANIFEST}")),
        _ => return Err("usage: bt update [NAME]".into()),
    }
    if manifest.is_empty() {
        return Err(format!("{MANIFEST} lists no dependencies"));
    }
    print!("{}", install(project, manifest, false)?);
    Ok(0)
}

const TRANSLATE: &str = "usage: bt translate PATH... [-o DIR] [-I DIR] [-D NAME[=V]] [--exe]   (.rs, .c, .cpp, .h, .hpp, or a crate folder)";

/// Which feature reads a file.
fn reader(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "rs" => Some("rust"),
        "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" => Some("cpp"),
        _ => None,
    }
}

pub fn translate(args: &[String]) -> Result<i32, String> {
    let mut out = PathBuf::from(".");
    let mut paths = Vec::new();
    // What C and C++ need to be read, and nothing else takes.
    let mut flags = Vec::new();
    let mut executable = false;
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "-o" => out = rest.next().ok_or(TRANSLATE)?.into(),
            "--exe" => executable = true,
            "-I" | "-D" => flags.extend([a.clone(), rest.next().ok_or(TRANSLATE)?.clone()]),
            a if a.starts_with("-I") || a.starts_with("-D") || a.starts_with("-std=") => flags.push(a.to_string()),
            a if a.starts_with('-') => return Err(TRANSLATE.into()),
            a => paths.push(PathBuf::from(a)),
        }
    }
    if paths.is_empty() {
        return Err(TRANSLATE.into());
    }
    let mut refused = Vec::new();
    for path in &paths {
        if executable {
            println!("wrote {}", through_executable(path, &out, &flags)?.display());
            continue;
        }
        if path.join("Cargo.toml").is_file() {
            match translate_folder(path, &out) {
                Ok(written) => println!("wrote {}", written.display()),
                Err(why) => refused.extend(why),
            }
            continue;
        }
        let feature = reader(path).ok_or(TRANSLATE)?;
        let mut args = vec!["translate".to_string(), "--out".into(), out.display().to_string()];
        if feature == "cpp" {
            args.extend(flags.iter().cloned());
        }
        args.push(path.display().to_string());
        let report = feature_translate(feature, &args)?;
        report.written.iter().for_each(|w| println!("wrote {w}"));
        refused.extend(report.refused.iter().map(Refused::to_string));
    }
    refused.iter().for_each(|r| eprintln!("{r}"));
    Ok(if refused.is_empty() { 0 } else { 1 })
}

/// The way without the cpp feature: build the program with the C or C++ compiler there is, and
/// decompile what it made. The program is never run.
fn through_executable(path: &Path, out: &Path, flags: &[String]) -> Result<PathBuf, String> {
    let c = path.extension().is_some_and(|e| e == "c");
    if reader(path) != Some("cpp") {
        return Err("--exe takes a C or C++ program".into());
    }
    // What the decompiler can follow from another compiler. Elsewhere it would write a file that
    // stops within its first few instructions.
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("--exe works only on macOS on arm64: the decompiler cannot follow other systems' compiled programs; with Clang, run `bt feature add cpp` and leave --exe out".into());
    }
    let source = path.canonicalize().map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let found = if c { ["clang", "gcc"] } else { ["clang++", "g++"] };
    let compiler = found
        .into_iter()
        .find(|name| Command::new(name).arg("--version").output().is_ok())
        .ok_or("no C or C++ compiler found: install clang or gcc")?;
    let work = Scratch::new()?;
    let program = work.0.join("program");
    let built = Command::new(compiler)
        .current_dir(&work.0)
        .arg("-O1")
        .args(flags)
        .arg("-o")
        .arg(&program)
        .arg(&source)
        .output()
        .map_err(|e| format!("cannot run {compiler}: {e}"))?;
    if !built.status.success() {
        return Err(format!("{compiler} could not build {}:\n{}", path.display(), String::from_utf8_lossy(&built.stderr).trim()));
    }
    eprintln!("bt: built with {compiler} and decompiling the result (the fallback: it is not a translation of the source)");
    let bytes = std::fs::read(&program).map_err(|e| format!("cannot read what {compiler} built: {e}"))?;
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let text = crate::decompile::decompile(&bytes, &name)?;
    let to = out.join(path.file_stem().unwrap_or_default()).with_extension("bt");
    write(&to, text.as_bytes())?;
    Ok(to)
}

/// A crate on disk, with what it depends on.
fn translate_folder(dir: &Path, out: &Path) -> Result<PathBuf, Vec<String>> {
    let one = |e: String| vec![e];
    feature::path("rust").map_err(one)?;
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).map_err(|e| one(format!("cannot read Cargo.toml: {e}")))?;
    let name = toml
        .lines()
        .skip_while(|l| l.trim() != "[package]")
        .find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "name"))
        .and_then(|(_, v)| quoted(v).ok())
        .ok_or_else(|| one(format!("{}: Cargo.toml names no package", dir.display())))?;
    let tree = metadata_in_place(dir, false).map_err(one)?;
    let work = Scratch::new().map_err(one)?;
    let id = tree.packages.iter().find(|p| p.1.name == name).map(|p| p.0.clone()).ok_or_else(|| one(format!("cargo did not resolve '{name}'")))?;
    let package = &tree.packages[&id];
    let written = translate_dependency(&tree, &id, &work.0.join("out"))?;
    let stem = if package.is_lib { package.lib.as_str() } else { package.name.as_str() };
    let to = out.join(format!("{stem}.bt"));
    write(&to, &std::fs::read(&written).map_err(|e| one(e.to_string()))?).map_err(one)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_reads_back_as_written() {
        let text = "[dependencies]\nitoa = \"1.0\"\nx = { version = \"2\", features = [\"a\", \"b\"], default-features = false }\ny = { path = \"../y, z\" }\n";
        let m = parse_manifest(text).unwrap();
        assert_eq!(m["x"].features, ["a", "b"]);
        assert!(m["x"].no_default);
        assert_eq!(m["y"].path.as_deref(), Some("../y, z"));
        assert_eq!(parse_manifest(&dependencies(&m)).unwrap(), m);
        assert!(parse_manifest("[dependencies]\n\"a b\" = \"1\"\n").is_err());
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::*;

    fn refused(file: &str, line: u32, construct: &str) -> Refused {
        Refused { file: file.into(), line, construct: construct.into() }
    }

    #[test]
    fn refusals_are_counted_by_what_they_are_and_what_follows_from_one_is_left_out() {
        let found = [
            refused("/h/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/a-1.0.0/src/lib.rs", 9, "unsafe"),
            refused("/h/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/a-1.0.0/src/lib.rs", 4, "u128"),
            refused("/h/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/a-1.0.0/src/x.rs", 20, "unsafe"),
            refused("x.rs", 5, "the method chunks_exact on Vec<u8>"),
            refused("x.rs", 6, "the method remainder on ()"),
            refused("x.rs", 7, "this cannot be looped over"),
        ];
        let text = grouped(&found, Path::new("/h/.cargo/registry/src"));
        assert_eq!(text.len(), 3, "{text:?}");
        assert!(grouped(&(0..9).map(|i| refused("x.rs", 1, &format!("thing{i}"))).collect::<Vec<_>>(), Path::new("")).last().unwrap().starts_with("and 3 more kinds"));
        assert!(text[0].starts_with("unsafe is not supported (2 places, first at a-1.0.0/src/lib.rs:9)"), "{}", text[0]);
        assert!(text[0].contains("no raw memory"));
        assert!(text[1].starts_with("u128 is not supported (a-1.0.0/src/lib.rs:4)"), "{}", text[1]);
        assert!(text[2].starts_with("the method chunks_exact on Vec<u8> is not supported (x.rs:5)"), "{}", text[2]);
        assert!(!text.join("\n").contains("on ()"));
        assert!(!text.join("\n").contains("/h/"), "the path to the cargo cache is not shown");
        // A `()` inside a type that is fine is its own refusal.
        let own = [refused("x.rs", 1, "the method reserve_exact on Vec<()>"), refused("x.rs", 2, "the method to_le_bytes on u64")];
        assert_eq!(grouped(&own, Path::new("")).len(), 2);
        let pair = [refused("x.rs", 1, "the method chunks_exact on Vec<u8>"), refused("x.rs", 2, "types do not agree in an argument: () and Vec<u8>")];
        assert_eq!(grouped(&pair, Path::new("")).len(), 1);
    }
}

#[cfg(test)]
mod registry_path_tests {
    use super::inside_registry;
    use std::path::Path;

    #[test]
    fn only_cargos_own_registry_is_cut_and_both_slashes_work() {
        let root = Path::new("/h/.cargo/registry/src");
        assert_eq!(inside_registry("/h/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/a-1.0.0/src/lib.rs", root), "a-1.0.0/src/lib.rs");
        // A custom CARGO_HOME, and a system that writes `\\`.
        let custom = Path::new("D:\\cargo\\registry\\src");
        assert_eq!(inside_registry("D:\\cargo\\registry\\src\\index-1\\a-1.0.0\\src\\lib.rs", custom), "a-1.0.0/src/lib.rs");
        // A crate of the user's in a folder that only looks like a registry, even with a 16-digit hex name.
        for local in ["/work/registry/src/local/src/lib.rs", "/work/registry/src/local-0123456789abcdef/src/lib.rs"] {
            assert_eq!(inside_registry(local, root), local);
        }
        // Without a known registry nothing is cut.
        assert_eq!(inside_registry("/h/.cargo/registry/src/i/a-1/src/lib.rs", Path::new("")), "/h/.cargo/registry/src/i/a-1/src/lib.rs");
    }
}
