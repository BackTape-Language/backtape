//! `bt`: the BackTape command line.

mod arm64;
mod ast;
mod btb;
mod check;
mod clib;
mod compile;
mod decompile;
mod elf;
mod ezwrap;
mod feature;
mod fmt;
mod git;
mod hypo;
#[cfg(feature = "hypo")]
mod hypo_ahead;
#[cfg(feature = "hypo")]
mod hypo_known;
#[cfg(feature = "hypo")]
mod hypo_loops;
#[cfg(feature = "hypo")]
mod hypo_shape;
#[cfg(feature = "hypo")]
mod hypo_memo;
#[cfg(feature = "hypo")]
mod hypo_pairs;
#[cfg(feature = "hypo")]
mod hypo_pick;
#[cfg(feature = "hypo")]
mod hypo_simd;
#[cfg(feature = "hypo")]
mod hypo_threads;
mod image;
mod inline;
mod inspect;
mod ir;
#[allow(dead_code)]
#[path = "../features/common/json.rs"]
mod json;
mod lex;
// The Vulkan helper, built next, reads the kernel and the words; until then only `bt shader --spirv` and the tests do.
#[allow(dead_code)]
mod kernel;
mod lift;
mod lower;
mod lsp;
mod macho;
mod modules;
mod msl;
mod native;
mod opt;
mod opt3;
mod package;
mod parse;
mod pe;
mod polyglot;
mod qol;
mod python;
mod same;
mod setup;
mod sha256;
#[allow(dead_code)]
mod spirv;
mod testrun;
mod trips;
mod tryout;
mod unwasm;
mod verify;
mod vm;
mod wasm;
mod x64;

use std::io::{IsTerminal, Write};
use compile::Target;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug)]
pub struct Error {
    pub line: u32,
    pub col: u32,
    pub msg: String,
    /// Mistakes found after this one, in the order of the file.
    pub more: Vec<Error>,
    /// How many characters from `col` to underline: the whole word, not one spot.
    pub len: u32,
    /// What to try, on a line of its own under the mistake.
    pub help: Option<String>,
    /// A second place that explains this one: line, column and what is there.
    pub also: Option<(u32, u32, String)>,
}

/// The most mistakes reported at once.
const MOST_ERRORS: usize = 20;

impl Error {
    pub fn new(line: u32, col: u32, msg: String) -> Error {
        Error { line, col, msg, more: Vec::new(), len: 1, help: None, also: None }
    }

    /// Underline `len` characters from the column.
    pub fn len(mut self, len: usize) -> Error {
        self.len = len.max(1) as u32;
        self
    }

    /// Adds help unless the mistake already has some.
    pub fn help_if_none(self, text: impl Into<String>) -> Error {
        if self.help.is_some() { self } else { self.help(text) }
    }

    pub fn help(mut self, text: impl Into<String>) -> Error {
        self.help = Some(text.into());
        self
    }

    pub fn also(mut self, line: u32, col: u32, text: impl Into<String>) -> Error {
        self.also = Some((line, col, text.into()));
        self
    }

    /// Every mistake found, as one error: the first by position, then the rest.
    pub fn many(mut all: Vec<Error>) -> Error {
        all.sort_by_key(|e| (e.line, e.col));
        all.dedup_by(|a, b| (a.line, a.col, &a.msg) == (b.line, b.col, &b.msg));
        let mut first = all.remove(0);
        first.more = all;
        first
    }

    fn within(mut self, place: &str) -> Error {
        self.msg = format!("{} (in the {place})", self.msg);
        self.more = self.more.into_iter().map(|e| e.within(place)).collect();
        self
    }

    /// `file:line:col`, the message, and the line with a caret under the spot.
    fn show(&self, path: &str, source: &str) -> String {
        let mut out = self.show_one(path, source);
        for e in &self.more {
            out.push('\n');
            out.push_str(&e.show_one(path, source));
        }
        if !self.more.is_empty() {
            out.push_str(&format!("\n{} mistakes", self.more.len() + 1));
        }
        out
    }

    fn show_one(&self, path: &str, source: &str) -> String {
        let paint = Paint::new();
        let (file, line) = Self::place(path, source, self.line);
        // A mistake in an EZwrap file is shown against the text as it was written.
        // (the main file or an `.ez` module), when no inline block moved its lines
        let written = if line == modules::section_line(source, self.line) { ezwrap::as_written(&file, line, self.col, self.len) } else { None };
        let (text, col, len) = match &written {
            Some((text, col, len)) => (text.as_str(), *col, *len),
            None => (source, self.col, self.len),
        };
        // The written text is the one file, so its own line number; the whole text has the line of the whole.
        let at = if written.is_some() { line } else { self.line };
        // and in its spelling: no `!` on names, `=` and not `:=`.
        let say = |m: &str| if written.is_some() { ezwrap::in_ez(m) } else { m.to_string() };
        let mut out = format!("{file}:{line}:{col}: {}: {}", paint.bold_red("error"), say(&self.msg));
        out.push_str(&Self::snippet(&paint, text, at, col, len));
        if let Some(help) = &self.help {
            out.push_str(&format!("\n  {}: {}", paint.green("help"), say(help)));
        }
        if let Some((line, col, what)) = &self.also {
            let (file, shown) = Self::place(path, source, *line);
            let written = if shown == modules::section_line(source, *line) { ezwrap::as_written(&file, shown, *col, 1) } else { None };
            let (text, col, _) = match &written {
                Some((text, col, len)) => (text.as_str(), *col, *len),
                None => (source, *col, 1),
            };
            let at = if written.is_some() { shown } else { *line };
            out.push_str(&format!("\n{file}:{shown}:{col}: {}: {}", paint.cyan("note"), say(what)));
            out.push_str(&Self::snippet(&paint, text, at, col, 1));
        }
        out
    }

    /// The file a line of `source` came from (an imported module has its own) and its line there.
    fn place(path: &str, source: &str, line: u32) -> (String, u32) {
        match modules::locate(source, line) {
            (Some(spec), line) => {
                let bt = Path::new(path).with_file_name("").join(format!("{spec}.bt"));
                // A module that was written in EZwrap is named as its own file.
                let ez = bt.with_extension("ez");
                let file = if !bt.is_file() && ez.is_file() { ez } else { bt };
                (file.display().to_string(), line)
            }
            (None, line) => (path.to_string(), line),
        }
    }

    /// The line of text with `^` under `len` characters from `col`.
    fn snippet(paint: &Paint, source: &str, line: u32, col: u32, len: u32) -> String {
        // A mistake at the end of the file is shown under the last line.
        let last = source.lines().count();
        let Some(text) = source.lines().nth((line as usize).min(last).wrapping_sub(1)) else { return String::new() };
        let col = if line as usize > last { text.chars().count() as u32 + 1 } else { col };
        let before = (col as usize).saturating_sub(1);
        let shown: String = text.chars().map(|c| if c.is_control() && c != '\t' { '\u{FFFD}' } else { c }).collect();
        let pad: String = text.chars().take(before).map(|c| if c == '\t' { '\t' } else { ' ' }).collect();
        // Never past the end of the line, and at least one mark.
        let room = text.chars().count().saturating_sub(before).max(1);
        let marks = "^".repeat((len as usize).clamp(1, room));
        format!("\n  {shown}\n  {pad}{}", paint.red(&marks))
    }
}

/// Colour for errors, only when they go to a terminal and `NO_COLOR` is not set.
struct Paint(bool);

impl Paint {
    fn new() -> Paint {
        Paint(std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()))
    }

    fn wrap(&self, code: &str, text: &str) -> String {
        if self.0 { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() }
    }

    fn bold_red(&self, text: &str) -> String {
        self.wrap("1;31", text)
    }

    fn red(&self, text: &str) -> String {
        self.wrap("31", text)
    }

    fn green(&self, text: &str) -> String {
        self.wrap("32", text)
    }

    fn cyan(&self, text: &str) -> String {
        self.wrap("36", text)
    }
}

const HELP: &str = "BackTape

  bt run FILE [ARGS...]      run a .bt or .btb file (FILE alone works too)
  bt build FILE [options]    compile to a program for this computer
      -o NAME                where to write it
      --target T             macos-arm64, macos-x64, linux-x64, linux-arm64, windows-x64, wasm, and windows-arm64 once added
      --btb                  write portable BackTape Binary instead (also: -o NAME.btb)
      --polyglot             one script that runs on macOS, Linux and Windows
      --strip                leave the source out of the output
      --python               a Python module of the functions marked 'export fn'
      --lib [--mirror]       a C library of them, with its header; --mirror puts the source inside
  bt check FILE              report mistakes without building
  bt ezwrap FILE.ez [-o FILE.bt]   show the plain BackTape for an EZwrap file (bt run and bt build take .ez files too)
  bt fmt [--check] FILE|FOLDER...   put files in the standard layout (--check: list those that would change, exit 1); bt fmt - reads stdin
  bt test [PATH...]          run the test_ functions of files or folders, each in its own process (--filter NAME, --list)
  bt lsp                     language server for editors: shows mistakes while you type, formats on request (stdin and stdout)
  -O0 -O1 -O2 -O3            optimisation level for run, build and check (default -O2); none changes any result
      --hypo PARTS           (build only) Hyper-O: a slower build for a faster program; needs bt feature add hypo.
                             PARTS is all, or some of 1 deep, 2 simd, 3 threads, 4 memo, 5 ahead, 6 cpu, such as 1+2 or deep+simd
  bt decompile PROGRAM       turn an executable, .btb, bt library or bt .wasm back into BackTape
      -o NAME.bt             where to write it
  bt inspect FILE            say what a built file is: kind, target, version, -O level, mirrored or stripped
  bt verify FILE [SOURCE]    rebuild FILE from its source (or SOURCE) and say whether it is exactly what that builds
  bt same A B                say whether two programs are the same after normalising; never says they behave differently
  bt shader [--spirv] FILE   print the WGSL (or, with --spirv, the Vulkan SPIR-V listing) for each 'gpu each' loop
  bt add NAME[@VERSION]      translate a crates.io crate and what it uses into bt_modules/, for import \"NAME\"
      --features a,b  --no-default-features  --path DIR
  bt remove NAME, bt update [NAME]
      --allow-edited         (run, build, check) use bt_modules files that were changed by hand
  bt translate PATH...       turn .rs, .c, .cpp, .h files or a crate folder into BackTape
      -o DIR                 where to write them (default: here); -I DIR and -D NAME for C and C++
      --exe                  macOS arm64: compile C or C++ with clang or gcc, then decompile
  (rust!, c! and cpp! blocks in a .bt file are translated as it is built)
  bt feature add|remove NAME | list | path NAME
                             optional helpers (rust, cpp, vulkan, hypo, windows-arm64), downloaded for this version and checked
  bt setup toolchain         install the optional helpers in one go (--default, --only NAME,NAME, --list, --carry-over); asks when run by hand
  bt new NAME                make the folder NAME with a starter project: main.bt, a test, bt.toml, README.md
  bt completions zsh|bash|fish   print a tab-completion script (for example: bt completions zsh > ~/.zfunc/_bt)
  bt clean                   remove the inline-translation cache and old temporary folders, and say how much was freed
  bt tryout FILE [ARGS...]   run a program that can read and print and change nothing (no write!, no foreign blocks, no addresses)
      --beta | --nightly     run it with that channel's bt (install it first: bt setup tryout beta|nightly | list | remove beta|nightly)
  bt --version
";

/// The file name the compiler puts into stop messages.
fn base_name(path: &Path) -> String {
    path.file_name().map_or_else(|| "main.bt".into(), |n| n.to_string_lossy().into_owned())
}

fn allow_edited() {
    package::ALLOW_EDITED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// `-O0` to `-O3`.
fn level_flag(arg: &str) -> Option<u8> {
    match arg.strip_prefix("-O")?.as_bytes() {
        [d @ b'0'..=b'3'] => Some(d - b'0'),
        _ => None,
    }
}

const ONLY_BUILD: &str = "--hypo goes with bt build: it takes longer, for a program you keep";

fn is_hypo(flag: &str) -> bool {
    flag == "--hypo" || flag == "--hypero"
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// A one-file script stands for the programs inside it: this computer's, or the first. Gives the
/// targets it carries too. Any other file is itself.
fn program_in(bytes: Vec<u8>) -> (Vec<Target>, Vec<u8>) {
    let Some(mut programs) = polyglot::read(&bytes) else { return (Vec::new(), bytes) };
    let targets: Vec<Target> = programs.iter().map(|p| p.0).collect();
    let here = targets.iter().position(|&t| Some(t) == Target::host()).unwrap_or(0);
    (targets, programs.swap_remove(here).1)
}

fn text(path: &Path, bytes: Vec<u8>) -> Result<String, String> {
    let mut source = String::from_utf8(bytes).map_err(|_| format!("{} is not a text file", path.display()))?;
    modules::strip_mark(&mut source);
    modules::bundle(path, ezwrap::read(path, source))
}

/// The program at `path` with everything it imports.
fn read_source(path: &Path) -> Result<String, String> {
    text(path, read(path)?)
}

fn build_module(source: &str, path: &Path, target: Target) -> Result<ir::Module, String> {
    compile::compile(source, path, target).map_err(|e| e.show(&path.display().to_string(), source))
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

/// Puts into a program's constants what it says about itself: how it was built, and maybe its source.
fn label(module: &mut ir::Module, source: Option<&str>, path: &Path) {
    module.data.extend(hypo::record(opt::hypo()));
    module.data.extend(btb::embed(source, opt::level(), &base_name(path)));
}

/// A Python extension module for `target`. `keep_source` tucks the source inside.
fn python_module(source: &str, path: &Path, target: Target, name: &str, keep_source: bool) -> Result<Vec<u8>, String> {
    allowed(target)?;
    if target == Target::Wasm {
        return Err("Python modules are not built for wasm".into());
    }
    let mut module = compile::compile_module(source, path, target, name)
        .map_err(|e| e.show(&path.display().to_string(), source))?;
    label(&mut module, keep_source.then_some(source), path);
    let arm = target.arm();
    let mut code = if arm { arm64::generate(&module, target) } else { x64::generate(&module, target) };
    let fixup = if arm { arm64::relocate } else { x64::relocate };
    match target {
        Target::MacArm | Target::MacX64 => Ok(macho::write_library(&mut code, &module, arm, fixup)),
        Target::LinuxX64 | Target::LinuxArm => Ok(elf::write_library(&mut code, &module, arm, fixup)),
        Target::WindowsX64 | Target::WindowsArm => Ok(pe::write_library(&mut code, &module, arm, fixup)),
        other => Err(format!("Python modules are not built for {} yet", other.name())),
    }
}

/// A C library for `target` and its header. `mirror` tucks the source inside.
fn c_library(source: &str, path: &Path, target: Target, name: &str, file: &str, mirror: bool) -> Result<(Vec<u8>, String), String> {
    allowed(target)?;
    let (mut module, header, signatures) = compile::compile_clib(source, path, target, name)
        .map_err(|e| e.show(&path.display().to_string(), source))?;
    label(&mut module, mirror.then_some(source), path);
    if target == Target::Wasm {
        // Where a function starts is its number; the table travels beside the code.
        let numbers: Vec<usize> = (0..module.funcs.len()).collect();
        let table = clib::table(&module.exports, &signatures, &numbers, name);
        let shapes: Vec<wasm::Signature> = signatures
            .iter()
            .map(|s| {
                let mut words = s.split(' ');
                let ret = words.next().and_then(|w| w.chars().next()).unwrap_or('v');
                wasm::Signature::of(ret, words.next().unwrap_or("-"))
            })
            .collect();
        let bytes = wasm::write(&module, wasm::Kind::Library(&shapes, &table))
            .map_err(|why| format!("{}: {why}", path.display()))?;
        return Ok((bytes, header));
    }
    let arm = target.arm();
    let mut code = if arm { arm64::generate(&module, target) } else { x64::generate(&module, target) };
    let fixup = if arm { arm64::relocate } else { x64::relocate };
    module.data.extend(clib::table(&module.exports, &signatures, &code.starts, name));
    let bytes = match target {
        Target::MacArm | Target::MacX64 => macho::write_dylib(&mut code, &module, arm, fixup, file),
        Target::LinuxX64 | Target::LinuxArm => elf::write_shared(&mut code, &module, arm, fixup, file),
        Target::WindowsX64 | Target::WindowsArm => pe::write_dll(&mut code, &module, arm, fixup, file),
        other => return Err(format!("libraries are not built for {} yet", other.name())),
    };
    Ok((bytes, header))
}

/// `bt build --lib`: the library, `NAME.h` beside it, and for Windows `NAME.def`.
fn build_library(source: &str, input: &Path, out: Option<PathBuf>, target: Target, mirror: bool) -> Result<i32, String> {
    let extension = match target {
        Target::WindowsX64 | Target::WindowsArm => "dll",
        Target::MacArm | Target::MacX64 => "dylib",
        Target::Wasm => "wasm",
        _ => "so",
    };
    let prefix = if target.windows() || target == Target::Wasm { "" } else { "lib" };
    // `-o dir/demo`, `-o dir/libdemo` and `-o dir/libdemo.so` all make the library called demo.
    let base = out.clone().unwrap_or_else(|| input.to_path_buf());
    let stem = base.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let spelled = out.as_ref().filter(|o| o.extension().is_some());
    let bare = out.as_ref().and_then(|_| stem.strip_prefix(prefix)).filter(|s| !s.is_empty());
    let name = bare.unwrap_or(&stem).to_string();
    clib::check_name(&name)?;
    let file = spelled.cloned().unwrap_or_else(|| base.with_file_name(format!("{prefix}{name}.{extension}")));
    let file_name = file.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (bytes, header) = c_library(source, input, target, &name, &file_name, mirror)?;
    let beside = |extension: &str| file.with_file_name(format!("{name}.{extension}"));
    let names = clib::names(&header);
    let mut files = vec![(file.clone(), bytes), (beside("h"), header.into_bytes())];
    if target.windows() {
        // For Microsoft's linker: 'lib /def:NAME.def /machine:x64' (or arm64) makes the import library.
        files.push((beside("def"), format!("LIBRARY {name}\nEXPORTS\n{names}").into_bytes()));
    }
    if files.iter().any(|(f, _)| f == input) {
        return Err("the output would overwrite the source".into());
    }
    for (path, bytes) in &files {
        write_executable(path, bytes)?;
    }
    Ok(0)
}

/// A native program. `keep_source` tucks the source inside, for exact decompilation.
fn executable(source: &str, path: &Path, target: Target, keep_source: bool) -> Result<Vec<u8>, String> {
    allowed(target)?;
    let mut module = build_module(source, path, target)?;
    #[cfg(feature = "hypo")]
    if opt::hypo().0 & hypo::Parts::AHEAD != 0
        && target != Target::Wasm
        && let Some(finished) = hypo_ahead::run(source, path, target, &module)
    {
        module = finished;
    }
    label(&mut module, keep_source.then_some(source), path);
    if target == Target::Wasm {
        return wasm::write(&module, wasm::Kind::Program).map_err(|why| format!("{}: {why}", path.display()));
    }
    #[cfg(feature = "hypo")]
    if opt::hypo().0 & hypo::Parts::MEMO != 0 {
        hypo_memo::run(&mut module, target);
    }
    let arm = target.arm();
    let mut code = if arm { arm64::generate(&module, target) } else { x64::generate(&module, target) };
    let fixup = if arm { arm64::relocate } else { x64::relocate };
    Ok(match target {
        Target::MacArm | Target::MacX64 => macho::write(&mut code, &module, arm, fixup),
        Target::LinuxX64 | Target::LinuxArm => {
            if let Some(i) = module.imports.first() {
                return Err(format!(
                    "'extern' does not work for Linux programs, which are built static (found {})",
                    i.symbol
                ));
            }
            elf::write(&mut code, &module, arm, fixup)
        }
        Target::WindowsX64 | Target::WindowsArm => pe::write(&mut code, &module, arm, fixup),
        Target::Vm | Target::Wasm => return Err("not a native target".into()),
    })
}

fn interpret(module: &ir::Module, args: &[String], dir: &Path) -> Result<i32, String> {
    let mut machine = vm::Vm::new(module, args);
    // Files are relative to where the program is run, as for a compiled one.
    machine.dir = dir.to_path_buf();
    match machine.run() {
        Ok(_) => Ok(0),
        Err(vm::Stop::Exit(code)) => Ok(code),
        Err(vm::Stop::Fault(why)) => Err(format!("bt: {why}")),
    }
}

const SIGPIPE: i32 = 13;

#[cfg(unix)]
fn broken_pipe(status: std::process::ExitStatus) -> bool {
    std::os::unix::process::ExitStatusExt::signal(&status) == Some(SIGPIPE)
}

#[cfg(not(unix))]
fn broken_pipe(_: std::process::ExitStatus) -> bool {
    false
}

/// The lock file that goes with a folder made by `held_dir`: the folder's name and `.lock`, beside it.
fn lock_path(dir: &Path) -> PathBuf {
    let mut name = dir.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// Ctrl+C stops `bt` along with the program, before it can clean up, so a later run does. Not at
/// once: the hour keeps clear of folders whose program is running or starting (macOS kills one whose
/// file goes while it starts). The name carries the time it was made. A folder whose lock file
/// (`lock_path`) another process holds is in use whatever its age, and stays; the sweep takes that lock
/// itself and keeps it until the folder is gone. A lock file with no folder is left alone: the run that
/// made it may be between making the file and making the folder, and taking the file from under it would
/// leave its folder without a lock. shortcut: a crash in that moment leaves one empty file in the temp folder.
fn sweep(temp: &Path, now: u128) -> (usize, u64) {
    let (mut folders, mut bytes) = (0, 0);
    const HOUR: u128 = 3_600_000_000_000;
    let number = |s: &str| s.parse::<u128>().ok();
    for entry in std::fs::read_dir(temp).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let made = name.strip_prefix("bt-").and_then(|n| n.split_once('-')).and_then(|(pid, at)| number(pid).and(number(at)));
        if !made.is_some_and(|at| now.saturating_sub(at) > HOUR) {
            continue;
        }
        let dir = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let lock = std::fs::File::open(lock_path(&dir)).ok();
        // Held, or a lock that cannot be tried at all (some network file systems): either way the run may be alive.
        if lock.as_ref().is_some_and(|f| f.try_lock().is_err()) {
            continue;
        }
        let size = qol::dir_size(&dir);
        if std::fs::remove_dir_all(&dir).is_ok() {
            folders += 1;
            bytes += size;
        }
        drop(lock);
        let _ = std::fs::remove_file(lock_path(&dir));
    }
    (folders, bytes)
}

/// A new folder `bt-PID-TIME` in the temp folder, that only this user can enter.
fn make_dir(temp: &Path, stamp: u128) -> Result<PathBuf, String> {
    let dir = temp.join(format!("bt-{}-{stamp}", std::process::id()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// A new folder in the temp folder that only this user can enter.
fn private_dir() -> Result<PathBuf, String> {
    let (stamp, temp) = (now_nanos(), std::env::temp_dir());
    sweep(&temp, stamp);
    make_dir(&temp, stamp)
}

/// A private folder that the sweep leaves alone for as long as the returned file is kept. Its lock file
/// (`lock_path`) is made and locked first and the folder after it, so a folder that can be seen is already
/// held and there is no moment in which the sweep could take it. The lock is the owner: it goes when the
/// process ends, so a crashed run does not keep its folder for ever. Give both back with `release_dir`.
fn held_dir() -> Result<(PathBuf, std::fs::File), String> {
    let (stamp, temp) = (now_nanos(), std::env::temp_dir());
    sweep(&temp, stamp);
    let lock = temp.join(format!("bt-{}-{stamp}.lock", std::process::id()));
    let file = std::fs::File::create(&lock).map_err(|e| format!("cannot create {}: {e}", lock.display()))?;
    if let Err(e) = file.try_lock() {
        drop(file);
        let _ = std::fs::remove_file(&lock);
        return Err(format!("cannot lock {}: {e}", lock.display()));
    }
    match make_dir(&temp, stamp) {
        Ok(dir) => Ok((dir, file)),
        Err(e) => {
            drop(file);
            let _ = std::fs::remove_file(&lock);
            Err(e)
        }
    }
}

/// Ends a `held_dir`: the folder goes, then the lock.
fn release_dir(dir: &Path, held: std::fs::File) {
    let _ = std::fs::remove_dir_all(dir);
    drop(held);
    let _ = std::fs::remove_file(lock_path(dir));
}

/// Builds into a private directory, runs, and cleans up.
fn run_native(program: &[u8], name: &str, args: &[String]) -> Result<i32, String> {
    let dir = private_dir()?;
    let file = dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
    let result = write_executable(&file, program).and_then(|()| {
        std::process::Command::new(&file)
            .args(args)
            .status()
            .map_err(|e| format!("cannot start the program: {e}"))
    });
    let _ = std::fs::remove_dir_all(&dir);
    let status = result?;
    match status.code() {
        Some(code) => Ok(code),
        // Stopped because whoever read its output stopped reading (`| head`).
        None if broken_pipe(status) => Ok(128 + SIGPIPE),
        None => Err("bt: the program crashed".into()),
    }
}

fn run(path: &str, args: &[String], interpreted: bool) -> Result<i32, String> {
    let path = Path::new(path);
    let bytes = read(path)?;
    let host = Target::host().filter(|_| !interpreted);
    let name = path.file_stem().map_or_else(|| "program".into(), |n| n.to_string_lossy().into_owned());
    // The program sees its own name as the first argument, as a compiled one would.
    let mut argv = vec![name.clone()];
    argv.extend_from_slice(args);

    let source = if btb::is_btb(&bytes) {
        let file = btb::decode(&bytes).ok_or_else(|| format!("{} is damaged", path.display()))?;
        match (file.source, host) {
            (Some(source), Some(_)) => source,
            _ => return interpret(&file.module, &argv, Path::new("")),
        }
    } else {
        text(path, bytes)?
    };
    match host {
        Some(target) => run_native(&executable(&source, path, target, false)?, &name, args),
        None => interpret(&build_module(&source, path, Target::Vm)?, &argv, Path::new("")),
    }
}

/// Runs the program in the interpreter with nothing it can change: see `tryout.rs`.
fn tryout(path: &str, args: &[String]) -> Result<i32, String> {
    tryout::on();
    let path = Path::new(path);
    let shown = path.display().to_string();
    let mut own = String::from_utf8(read(path)?).map_err(|_| format!("{shown} is not a text file"))?;
    modules::strip_mark(&mut own);
    // The file itself first: a foreign block or a write is said before anything is read or translated.
    let own = ezwrap::read(path, own);
    tryout::refuse(&own).map_err(|e| e.show(&shown, &own))?;
    let source = modules::bundle(path, own)?;
    tryout::refuse(&source).map_err(|e| e.show(&shown, &source))?;
    let name = path.file_stem().map_or_else(|| "program".into(), |n| n.to_string_lossy().into_owned());
    let mut argv = vec![name];
    argv.extend_from_slice(args);
    interpret(&build_module(&source, path, Target::Vm)?, &argv, Path::new(""))
}

fn build(args: &[String]) -> Result<i32, String> {
    let usage = "usage: bt build FILE [-o NAME] [--target T] [--btb] [--polyglot] [--strip] [--python] [--lib [--mirror]] [-O0..-O3 | --hypo PARTS]";
    let (mut input, mut out, mut target) = (None, None, None);
    let (mut portable, mut polyglot_file, mut keep, mut python_file) = (false, false, true, false);
    let (mut library, mut mirror) = (false, false);
    let (mut level, mut parts) = (None, None);
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "-o" => out = Some(PathBuf::from(rest.next().ok_or("-o needs a file name")?)),
            "--target" => {
                let name = rest.next().ok_or("--target needs a name")?;
                target = Some(Target::parse(name).ok_or_else(|| format!("unknown target {name}"))?);
            }
            "--allow-edited" => allow_edited(),
            "--btb" => portable = true,
            "--polyglot" => polyglot_file = true,
            "--python" => python_file = true,
            "--lib" => library = true,
            "--mirror" => mirror = true,
            "--strip" => keep = false,
            flag if is_hypo(flag) => parts = Some(hypo::parse_any(rest.next().ok_or(hypo::NEEDS_CHOICE)?)?),
            flag if level_flag(flag).is_some() => level = Some(flag),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}\n{usage}")),
            file if input.is_none() => input = Some(PathBuf::from(file)),
            _ => return Err(usage.into()),
        }
    }
    if let (Some(_), Some(level)) = (parts, level) {
        return Err(format!("--hypo starts from -O3 and cannot be combined with {level}"));
    }
    if parts.is_some() && input.is_none() {
        // Without quotes the shell ends the command at the '&'.
        return Err(format!("no file to build (if you wrote 1&2, put quotes around \"1&2\", or write 1+2)\n{usage}"));
    }
    let input = input.ok_or(usage)?;
    if let Some(n) = level.and_then(|l| level_flag(l)) {
        opt::set_level(n);
    }
    if let Some(parts) = parts {
        if !cfg!(feature = "hypo") {
            return Err(hypo::not_installed().into());
        }
        opt::set_level(3);
        opt::set_hypo(hypo::ready(parts)?);
    }
    let source = read_source(&input)?;
    portable |= out.as_ref().is_some_and(|o| o.extension().is_some_and(|e| e == "btb"));
    if mirror && !library {
        return Err("--mirror goes with --lib: programs carry their source unless you --strip it".into());
    }
    if library {
        if portable || polyglot_file || python_file {
            return Err("--lib cannot be combined with --btb, --polyglot or --python".into());
        }
        let target = target.or_else(Target::host).ok_or("no code generator for this computer: give --target")?;
        return build_library(&source, &input, out, target, mirror);
    }
    let default = |extension: &str| {
        let p = input.with_extension(extension);
        // Never write over the source.
        if p == input { input.with_extension("out") } else { p }
    };

    let (out, bytes) = if python_file {
        if portable || polyglot_file {
            return Err("--python cannot be combined with --btb or --polyglot".into());
        }
        let name = python::module_name(&input)?;
        let target = target.or_else(Target::host).ok_or("no code generator for this computer: give --target")?;
        let out = out.unwrap_or_else(|| input.with_file_name(python::file_name(&name, target)));
        (out, python_module(&source, &input, target, &name, keep)?)
    } else if polyglot_file {
        if portable {
            return Err("--polyglot cannot be combined with --btb".into());
        }
        let mut programs = Vec::new();
        for t in compile::NATIVE.into_iter().filter(|&t| allowed(t).is_ok()) {
            match executable(&source, &input, t, keep) {
                Ok(p) => programs.push((t, p)),
                Err(why) if t == Target::host().unwrap_or(t) => return Err(why),
                Err(why) => eprintln!("bt: left out {}: {why}", t.name()),
            }
        }
        (out.unwrap_or_else(|| default("cmd")), polyglot::script(&programs).into_bytes())
    } else if portable {
        let mut module = build_module(&source, &input, Target::Vm)?;
        module.data.extend(hypo::record(opt::hypo()));
        (out.unwrap_or_else(|| default("btb")), btb::encode(&module, keep.then_some(source.as_str()), opt::level(), &base_name(&input)))
    } else {
        let target = target.or_else(Target::host).ok_or("this computer has no native target; use --btb, or --target to build for another one")?;
        let extension = match target {
            Target::WindowsX64 | Target::WindowsArm => "exe",
            Target::Wasm => "wasm",
            _ => "",
        };
        (out.unwrap_or_else(|| default(extension)), executable(&source, &input, target, keep)?)
    };
    if out == input {
        return Err("the output would overwrite the source".into());
    }
    write_executable(&out, &bytes)?;
    #[cfg(feature = "hypo")]
    if let Some(why) = hypo_ahead::limit() {
        eprintln!("bt: Hyper-O did not run this program ahead, because {why}; it is built normally");
    }
    Ok(0)
}

fn shader(path: &str, kind: compile::ShaderKind) -> Result<i32, String> {
    let source = read_source(Path::new(path))?;
    let shaders = compile::shaders(&source, kind).map_err(|e| e.show(path, &source))?;
    if shaders.is_empty() {
        return Err(format!("{path} has no 'gpu each' loops"));
    }
    for (line, code) in shaders {
        let (path, line) = match modules::locate(&source, line) {
            (Some(spec), line) => (format!("{spec}.bt"), line),
            (None, line) => (path.to_string(), line),
        };
        match code {
            Ok(code) => println!("// {path}:{line}\n{code}"),
            Err(why) => println!("// {path}:{line}: this loop runs on the CPU, because {why}\n"),
        }
    }
    Ok(0)
}

/// The copies of `bt` that `bt feature add` installs, each with something this one lacks.
const COPIES: [&str; 2] = ["bt-feature-hypo", "bt-feature-windows-arm64"];

/// What this program is called: `bt`, or the name of a copy.
fn own_name() -> &'static str {
    let stem = std::env::current_exe().ok().and_then(|p| Some(p.file_stem()?.to_str()?.to_string()));
    COPIES.into_iter().find(|c| stem.as_deref() == Some(c)).unwrap_or("bt")
}

/// The feature a command needs that this `bt` does not have inside.
fn hands_over_to(command: &str, rest: &[String]) -> Option<&'static str> {
    let is = |a: &String, what: &dyn Fn(&[u8]) -> bool| std::fs::read(a).is_ok_and(|b| what(&b));
    let hypo = match command {
        "build" => rest.iter().any(|a| is_hypo(a)),
        "verify" => rest.iter().any(|a| is(a, &|b| hypo::recorded(b) != hypo::Parts::NONE)),
        _ => false,
    };
    // First, because the copy with Hyper-O can build for Windows on arm64 as well.
    if hypo && !feature::built_in(feature::HYPO) {
        return Some(feature::HYPO);
    }
    let for_arm = |b: &[u8]| inspect::detect(b).is_some_and(|k| k.target == Target::WindowsArm);
    let arm = matches!(command, "build" | "verify" | "same")
        && rest.iter().any(|a| a == feature::WINDOWS_ARM || a == "--polyglot" || command != "build" && is(a, &for_arm));
    (arm && !feature::windows_arm_built_in()).then_some(feature::WINDOWS_ARM)
}

/// Refuses a target this `bt` has not been given.
fn allowed(target: Target) -> Result<(), String> {
    if target == Target::WindowsArm && !feature::windows_arm_built_in() {
        return Err("windows-arm64 has to be added first: run `bt feature add windows-arm64`".into());
    }
    Ok(())
}

const COMMANDS: [&str; 24] = [
    "run", "tryout", "build", "check", "decompile", "same", "verify", "inspect", "ezwrap", "fmt", "test", "lsp", "feature", "setup", "new",
    "completions", "clean", "add", "remove", "update", "translate", "shader", "help", "version",
];

fn cli(args: Vec<String>) -> Result<i32, String> {
    let Some(command) = args.first() else {
        print!("{HELP}");
        return Ok(0);
    };
    let rest = &args[1..];
    // Only right after the command: what follows a file belongs to the program.
    if matches!(rest.first().map(String::as_str), Some("--help" | "-h")) && !Path::new(command).is_file() {
        print!("{HELP}");
        return Ok(0);
    }
    if own_name() == "bt"
        && let Some(name) = hands_over_to(command, rest)
        && let Some(copy) = feature::installed(name)?
    {
        let status = std::process::Command::new(&copy).args(&args).status().map_err(|e| format!("cannot run {}: {e}", copy.display()))?;
        return Ok(status.code().unwrap_or(1));
    }
    match command.as_str() {
        "run" => {
            let mut interpreted = false;
            let mut rest = rest;
            // Flags come before the file.
            while let Some(flag) = rest.first() {
                if flag == "--interpret" {
                    interpreted = true;
                } else if flag == "--allow-edited" {
                    allow_edited();
                } else if let Some(n) = level_flag(flag) {
                    opt::set_level(n);
                } else if is_hypo(flag) {
                    return Err(ONLY_BUILD.into());
                } else {
                    break;
                }
                rest = &rest[1..];
            }
            let path = rest.first().ok_or("usage: bt run FILE [ARGS...]")?;
            run(path, &rest[1..], interpreted)
        }
        "tryout" => {
            let usage = "usage: bt tryout [--beta | --nightly] FILE [ARGS...]";
            match rest {
                [flag, file, args @ ..] if flag == "--beta" || flag == "--nightly" => tryout::run_with(&flag[2..], file, args),
                [file, args @ ..] if !file.starts_with('-') => tryout(file, args),
                _ => Err(usage.into()),
            }
        }
        "build" => build(rest),
        "check" => {
            let mut rest = rest;
            while let Some(flag) = rest.first().filter(|a| a.starts_with('-')) {
                match level_flag(flag) {
                    Some(n) => opt::set_level(n),
                    None if flag == "--allow-edited" => allow_edited(),
                    None if is_hypo(flag) => return Err(ONLY_BUILD.into()),
                    None => break,
                }
                rest = &rest[1..];
            }
            let [path] = rest else { return Err("usage: bt check [-O0..-O3] FILE".into()) };
            let source = read_source(Path::new(path))?;
            build_module(&source, Path::new(path), Target::Vm)?;
            Ok(0)
        }
        "decompile" => {
            let usage = "usage: bt decompile PROGRAM [-o NAME.bt]";
            let (path, out) = match rest {
                [p] => (p, None),
                [p, flag, o] if flag == "-o" => (p, Some(o)),
                _ => return Err(usage.into()),
            };
            let name = Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            let text = decompile::decompile(&program_in(read(Path::new(path))?).1, &name).map_err(|why| format!("bt: {path}: {why}"))?;
            let translation = text.starts_with("// Translated from ") || text.starts_with("// Decompiled from ");
            match out {
                Some(o) if o == path => return Err("the output would overwrite the input".into()),
                Some(o) => std::fs::write(o, text).map_err(|e| format!("cannot write {o}: {e}"))?,
                // Thousands of lines of translation do not belong on a screen.
                None if translation && std::io::stdout().is_terminal() => {
                    let file = write_new(&name, &text)?;
                    println!("wrote {file}");
                }
                None => print!("{text}"),
            }
            Ok(0)
        }
        "same" => {
            let (Some(a), Some(b), None) = (rest.first(), rest.get(1), rest.get(2)) else {
                return Err("usage: bt same A B".into());
            };
            let input = |path: &String| -> Result<same::Input, String> {
                let bytes = read(Path::new(path))?;
                // Anything that is not a built file but is text is source, with its imports.
                let built = inspect::detect(&bytes).is_some() || btb::marker(&bytes).is_some();
                if !built && std::str::from_utf8(&bytes).is_ok() {
                    return Ok(same::Input::Source(read_source(Path::new(path))?));
                }
                Ok(same::Input::File(bytes, base_name(Path::new(path))))
            };
            let (x, y) = match input(a).and_then(|x| input(b).map(|y| (x, y))) {
                Ok(pair) => pair,
                Err(why) => {
                    eprintln!("bt: {why}");
                    return Ok(2);
                }
            };
            match same::same(&x, &y) {
                Ok(same::Outcome::Identical) => {
                    println!("identical");
                    Ok(0)
                }
                Ok(same::Outcome::CannotTell(why)) => {
                    println!("cannot tell: {why}");
                    Ok(1)
                }
                Err(why) => {
                    eprintln!("bt: {why}");
                    Ok(2)
                }
            }
        }
        "verify" => {
            let usage = "usage: bt verify FILE [SOURCE]";
            let path = rest.first().ok_or(usage)?;
            let bytes = read(Path::new(path))?;
            let given = match rest.get(1) {
                Some(s) => Some(read_source(Path::new(s))?),
                None => None,
            };
            if rest.len() > 2 {
                return Err(usage.into());
            }
            let name = base_name(Path::new(path));
            Ok(match verify::verify(&bytes, &name, given.as_deref()) {
                verify::Verdict::Verified => {
                    println!("verified: {path} is exactly what the source builds");
                    0
                }
                verify::Verdict::Mismatch => {
                    println!("mismatch: {path} is not what the source builds");
                    1
                }
                verify::Verdict::CannotVerify(why) => {
                    println!("cannot verify: {why}");
                    3
                }
            })
        }
        "inspect" => {
            let path = rest.first().ok_or("usage: bt inspect FILE")?;
            let bytes = match read(Path::new(path)) {
                Ok(b) => b,
                Err(why) => {
                    eprintln!("bt: {why}");
                    return Ok(2);
                }
            };
            let (targets, bytes) = program_in(bytes);
            match inspect::inspect(&bytes) {
                Ok(report) => {
                    if !targets.is_empty() {
                        let names: Vec<&str> = targets.iter().map(|t| t.name()).collect();
                        println!("one-file script, carrying programs for {}; the first that fits this computer:", names.join(", "));
                    }
                    print!("{report}");
                    Ok(0)
                }
                Err(why) => {
                    eprintln!("bt: {path}: {why}");
                    Ok(2)
                }
            }
        }
        "ezwrap" => ezwrap::cli(rest),
        "fmt" => fmt::cli(rest),
        "test" => testrun::cli(rest),
        "lsp" => lsp::cli(rest),
        "feature" => feature::cli(rest),
        "setup" => setup::cli(rest),
        "new" | "completions" | "clean" => qol::cli(command, rest),
        "add" => package::add(rest),
        "remove" => package::remove(rest),
        "update" => package::update(rest),
        "translate" => package::translate(rest),
        "shader" => match rest {
            [flag, file] if flag == "--spirv" => shader(file, compile::ShaderKind::Spirv),
            [file] if !file.starts_with('-') => shader(file, compile::ShaderKind::Wgsl),
            _ => Err("usage: bt shader [--spirv] FILE".into()),
        },
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            // The copy says what it is: `bt feature add` checks.
            println!("{} {}", own_name(), env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        file if Path::new(file).is_file() => run(file, rest, false),
        _ => {
            let near = check::closest(command, COMMANDS).map_or(String::new(), |n| format!("did you mean '{n}'? "));
            Err(format!("unknown command or file '{command}'\n{near}'bt help' lists the commands"))
        }
    }
}

fn main() -> ExitCode {
    // `bt help | head`: the reader has gone. That is not a failure, and not a reason to panic.
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let gone = if cfg!(windows) { "(os error 232)" } else { "(os error 32)" };
        match info.payload().downcast_ref::<String>() {
            Some(text) if text.starts_with("failed printing to stdout") && text.ends_with(gone) => std::process::exit(0),
            _ => usual(info),
        }
    }));
    match cli(std::env::args().skip(1).collect()) {
        Ok(code) => ExitCode::from(code as u8),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// Writes `NAME.bt` here, or a numbered one beside it. Nothing is ever written over.
fn write_new(name: &str, text: &str) -> Result<String, String> {
    let stem = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".btb")).unwrap_or(name);
    for n in 1..1000 {
        let file = if n == 1 { format!("{stem}.bt") } else { format!("{stem}-{n}.bt") };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&file) {
            Ok(mut out) => {
                return out.write_all(text.as_bytes()).map(|()| file.clone()).map_err(|e| format!("cannot write {file}: {e}"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot write {file}: {e}")),
        }
    }
    Err(format!("too many files called {stem}.bt here; name one with -o"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sweep_leaves_a_held_folder_and_clears_the_rest() {
        let temp = std::env::temp_dir().join(format!("bt-sweep-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let (held, free, bare) = (temp.join("bt-1-1"), temp.join("bt-2-1"), temp.join("bt-3-1"));
        for dir in [&held, &free, &bare] {
            std::fs::create_dir(dir).unwrap();
        }
        let lock = std::fs::File::create(lock_path(&held)).unwrap();
        lock.try_lock().unwrap();
        std::fs::File::create(lock_path(&free)).unwrap(); // a lock nobody holds: its run is gone
        std::fs::File::create(temp.join("bt-4-1.lock")).unwrap(); // a lock with no folder: its run may be starting
        sweep(&temp, 10_000_000_000_000_000); // every name is very old
        assert!(held.exists() && lock_path(&held).exists(), "a folder whose lock is held must stay");
        assert!(!free.exists() && !lock_path(&free).exists(), "a folder nobody holds must go with its lock");
        assert!(!bare.exists(), "a folder from `bt run` has no lock and goes");
        assert!(temp.join("bt-4-1.lock").exists(), "a lock without a folder is left alone, its run may be about to make the folder");
        // The sweep holds the lock while it deletes, so a run cannot take it then.
        let sweeper = std::fs::File::open(lock_path(&held)).unwrap();
        assert!(sweeper.try_lock().is_err(), "the owner holds it");
        drop(lock);
        // A lock goes when the last copy of its file handle closes, and a process another test starts at this very
        // moment briefly holds a copy. So the sweep may have to run again, as the next `bt` run would.
        for _ in 0..200 {
            sweep(&temp, 10_000_000_000_000_000);
            if !held.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(!held.exists(), "once the lock is released the folder goes");
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn a_held_folder_is_locked_before_it_can_be_seen() {
        let (dir, held) = held_dir().unwrap();
        let other = std::fs::File::open(lock_path(&dir)).unwrap();
        assert!(other.try_lock().is_err(), "the folder exists, so its lock must already be held");
        drop(other);
        release_dir(&dir, held);
        assert!(!dir.exists() && !lock_path(&dir).exists());
    }

    #[test]
    fn an_error_shows_its_word_underlined_with_help_and_the_first_place() {
        let source = "x := 5\nx := 6\n";
        let e = Error::new(2, 1, "'x' already exists here".into()).len(1).help("write x = ...").also(1, 1, "first made here");
        let text = e.show_one("a.bt", source);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "a.bt:2:1: error: 'x' already exists here");
        assert_eq!((lines[1], lines[2]), ("  x := 6", "  ^"));
        assert_eq!(lines[3], "  help: write x = ...");
        assert_eq!(lines[4], "a.bt:1:1: note: first made here");
        // Under the whole word, but never past the end of the line.
        let wide = Error::new(1, 6, "m".into()).len(40).show_one("a.bt", source);
        assert!(wide.ends_with("       ^"), "{wide:?}");
        let long = Error::new(1, 1, "m".into()).len(3).show_one("a.bt", "abcdef\n");
        assert!(long.ends_with("  ^^^"), "{long:?}");
    }

    #[test]
    fn colour_is_only_added_when_asked_for() {
        assert_eq!(Paint(false).bold_red("error"), "error");
        assert_eq!(Paint(true).green("help"), "\x1b[32mhelp\x1b[0m");
    }

    #[test]
    fn a_mistake_past_the_last_line_is_shown_under_the_last_line() {
        let text = Error::new(5, 1, "expected ')'".into()).show_one("a.bt", "print!((1 + 2)\n");
        assert!(text.contains("print!((1 + 2)\n                ^"), "{text:?}");
    }
}
