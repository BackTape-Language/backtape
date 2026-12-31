//! Optional features: prebuilt helpers that translate other languages into BackTape. They are
//! downloaded from this version's release, checked against its `SHA256SUMS`, and kept per version
//! under the bt home, so a feature built for another version is never run.

use crate::compile::Target;
use crate::sha256::sha256;
use std::path::PathBuf;
use std::process::{Command, Output};

pub const NAMES: [&str; 5] = ["rust", "cpp", "vulkan", HYPO, WINDOWS_ARM];
/// Not a translator: a whole `bt` with this target switched on, which `bt` hands the build to.
pub const WINDOWS_ARM: &str = "windows-arm64";
/// The same for Hyper-O. That copy can build for Windows on arm64 too, so one is enough for both.
pub const HYPO: &str = "hypo";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/BackTape-Language/backtape/releases/download";

pub fn check_name(name: &str) -> Result<(), String> {
    if NAMES.contains(&name) { Ok(()) } else { Err(format!("there is no feature '{name}'; the features are {}", NAMES.join(", "))) }
}

/// Whether this `bt` can build for Windows on arm64 by itself.
pub fn windows_arm_built_in() -> bool {
    cfg!(any(feature = "windows-arm64", all(windows, target_arch = "aarch64")))
}

/// Whether this `bt` has the feature inside, so that there is nothing to install.
pub fn built_in(name: &str) -> bool {
    match name {
        WINDOWS_ARM => windows_arm_built_in(),
        HYPO => cfg!(feature = "hypo"),
        _ => false,
    }
}

/// Why this `bt` cannot be given a feature at all. Nightlies have Hyper-O, for testing.
pub fn withheld(name: &str) -> Option<&'static str> {
    withheld_from(VERSION, name)
}

fn withheld_from(version: &str, name: &str) -> Option<&'static str> {
    (name == HYPO && version.contains("-beta.")).then_some("Hyper-O is not in the beta; it comes with the stable release")
}

/// Hyper-O answers to both of its names.
pub fn canonical(name: &str) -> &str {
    if name == "hypero" { HYPO } else { name }
}

/// `~/.bt`, or `%USERPROFILE%\.bt`, or whatever `BT_HOME` says.
pub fn home() -> Result<PathBuf, String> {
    if let Some(h) = std::env::var_os("BT_HOME") {
        return Ok(h.into());
    }
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(|h| PathBuf::from(h).join(".bt")).ok_or_else(|| format!("cannot find a home folder: {var} is not set (BT_HOME can name one)"))
}

/// Where the features of one version live.
pub fn dir(version: &str) -> Result<PathBuf, String> {
    Ok(home()?.join("features").join(version))
}

/// The download for a feature on a target: `bt-feature-NAME-TARGET.tar.gz`, `.zip` on Windows.
pub fn asset(name: &str, target: &str) -> String {
    format!("bt-feature-{name}-{target}.{}", if target.starts_with("windows") { "zip" } else { "tar.gz" })
}

fn exe(name: &str) -> String {
    format!("bt-feature-{name}{}", std::env::consts::EXE_SUFFIX)
}

fn install_hint(name: &str) -> String {
    format!("run `bt feature add {name}` to install it, or `bt setup toolchain` to choose several")
}

/// The feature's program for this version, if it is installed.
pub fn installed(name: &str) -> Result<Option<PathBuf>, String> {
    let path = dir(VERSION)?.join(name).join(exe(name));
    Ok(path.is_file().then_some(path).or_else(|| from_cargo(name)))
}

/// `cargo install backtape` puts the features beside `bt`: those count, if they are this version's.
/// Only in cargo's folder, since a build folder holds features nobody asked for.
fn from_cargo(name: &str) -> Option<PathBuf> {
    let bin = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let cargo = std::env::var_os("CARGO_HOME").map(|h| PathBuf::from(h).join("bin"));
    if !bin.ends_with(".cargo/bin") && cargo.as_deref() != Some(&bin) {
        return None;
    }
    let path = bin.join(exe(name));
    let said = Command::new(&path).arg("--version").output().ok()?;
    (String::from_utf8_lossy(&said.stdout).trim() == format!("bt-feature-{name} {VERSION}")).then_some(path)
}

/// The versions other than this one that have the feature.
pub fn elsewhere(name: &str) -> Vec<String> {
    let Ok(root) = home().map(|h| h.join("features")) else { return Vec::new() };
    let mut found: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|v| v.file_name() != VERSION && v.path().join(name).join(exe(name)).is_file())
        .map(|v| v.file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}

/// Why a feature cannot be used: not installed, or installed for another version.
fn missing(name: &str) -> String {
    if let Some(why) = withheld(name) {
        return why.into();
    }
    match elsewhere(name).as_slice() {
        [] => format!("the {name} feature is not installed; {}", install_hint(name)),
        old => format!(
            "the {name} feature is installed for bt {}, but this is bt {VERSION}, which needs its own copy; {}",
            old.join(" and "),
            install_hint(name)
        ),
    }
}

pub fn path(name: &str) -> Result<PathBuf, String> {
    check_name(name)?;
    installed(name)?.ok_or_else(|| missing(name))
}

/// Runs the feature with arguments and waits for it. The translators call this from `bt translate`.
pub fn run(name: &str, args: &[String]) -> Result<Output, String> {
    if crate::tryout::is_on() {
        return Err("a tryout cannot run foreign code".into());
    }
    let program = path(name)?;
    Command::new(&program).args(args).output().map_err(|e| format!("cannot run {}: {e}", program.display()))
}

pub(crate) fn spawn(mut command: Command, program: &str, why: &str) -> Result<Output, String> {
    command.output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{program} is needed to {why}, and it is not on PATH"),
        _ => format!("cannot run {program}: {e}"),
    })
}

pub(crate) fn fetch(url: &str) -> Result<Vec<u8>, String> {
    fetch_with(&[], url)
}

pub(crate) fn fetch_with(flags: &[&str], url: &str) -> Result<Vec<u8>, String> {
    let mut c = Command::new("curl");
    c.args(["-fsSL"]).args(flags).arg(url);
    let o = spawn(c, "curl", "download features")?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr);
        return Err(format!("cannot download {url}: {}", why.trim()));
    }
    Ok(o.stdout)
}

pub(crate) fn hex(bytes: [u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Where this version's downloads are: the release, or `BT_RELEASE_URL` (a folder with `file://` works too).
fn release_base() -> String {
    let base = std::env::var("BT_RELEASE_URL").unwrap_or_else(|_| format!("{RELEASES}/v{VERSION}"));
    base.trim_end_matches('/').to_string()
}

/// How many bytes the download of a feature is, from the release's own headers; `None` when it
/// cannot be told (offline, or no such file).
pub fn size(name: &str) -> Option<u64> {
    let url = format!("{}/{}", release_base(), asset(name, Target::host()?.name()));
    let said = Command::new("curl").args(["-fsIL", &url]).output().ok().filter(|o| o.status.success())?;
    // After a redirect the last block of headers is the file's.
    String::from_utf8_lossy(&said.stdout).lines().rev().find_map(|l| {
        let (key, value) = l.split_once(':')?;
        key.trim().eq_ignore_ascii_case("content-length").then(|| value.trim().parse().ok()).flatten()
    })
}

pub fn add(name: &str) -> Result<(), String> {
    check_name(name)?;
    if let Some(why) = withheld(name) {
        return Err(why.into());
    }
    let target = Target::host().ok_or("features are built for macOS, Linux and Windows on x86-64 and arm64")?.name();
    let base = release_base();
    let file = asset(name, target);
    let sums = String::from_utf8_lossy(&fetch(&format!("{base}/SHA256SUMS"))?).into_owned();
    let want = sums
        .lines()
        .find_map(|l| {
            let (hash, f) = l.split_once(char::is_whitespace)?;
            (f.trim().trim_start_matches('*') == file).then(|| hash.to_string())
        })
        .ok_or(format!("{file} is not in the SHA256SUMS of this release, so it cannot be checked and is not installed"))?;
    let bytes = fetch(&format!("{base}/{file}"))?;
    let got = hex(sha256(&bytes));
    if got != want {
        return Err(format!("{file} does not match its SHA256SUMS entry (wanted {want}, got {got}); nothing was installed"));
    }
    let root = dir(VERSION)?;
    let stage = root.join(format!("{name}.part"));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| format!("cannot create {}: {e}", stage.display()))?;
    let done = unpack(&bytes, &file, name, &stage).and_then(|()| {
        let target = root.join(name);
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&stage, &target).map_err(|e| format!("cannot install into {}: {e}", target.display()))
    });
    if done.is_err() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    done
}

fn unpack(bytes: &[u8], file: &str, name: &str, stage: &std::path::Path) -> Result<(), String> {
    let archive = stage.join(file);
    std::fs::write(&archive, bytes).map_err(|e| format!("cannot write {}: {e}", archive.display()))?;
    let mut c = Command::new("tar");
    c.arg("-xf").arg(&archive).arg("-C").arg(stage);
    let o = spawn(c, "tar", "unpack features")?;
    let _ = std::fs::remove_file(&archive);
    if !o.status.success() {
        return Err(format!("cannot unpack {file}: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let program = stage.join(exe(name));
    if !program.is_file() {
        return Err(format!("{file} does not contain {}", exe(name)));
    }
    // A download for another version, however it got here, says so itself.
    let said = Command::new(&program).arg("--version").output().map_err(|e| format!("cannot run {}: {e}", exe(name)))?;
    let said = String::from_utf8_lossy(&said.stdout).trim().to_string();
    let want = format!("bt-feature-{name} {VERSION}");
    if said != want {
        return Err(format!("{file} reports '{said}', but this is bt {VERSION} and needs '{want}'"));
    }
    Ok(())
}

pub fn remove(name: &str) -> Result<String, String> {
    check_name(name)?;
    let folder = dir(VERSION)?.join(name);
    if !folder.exists() {
        if from_cargo(name).is_some() {
            return Ok(format!("the {name} feature came with cargo install; `cargo uninstall backtape` removes it"));
        }
        return Ok(format!("the {name} feature is not installed"));
    }
    std::fs::remove_dir_all(&folder).map_err(|e| format!("cannot remove {}: {e}", folder.display()))?;
    Ok(format!("removed the {name} feature"))
}

pub fn list() -> Result<String, String> {
    let mut out = String::new();
    for name in NAMES {
        if built_in(name) {
            out.push_str(&format!("{name:<13} built in\n"));
            continue;
        }
        if let Some(why) = withheld(name) {
            out.push_str(&format!("{name:<13} {why}\n"));
            continue;
        }
        match installed(name)? {
            Some(path) => out.push_str(&format!("{name:<13} {VERSION}  {}\n", path.display())),
            None => match elsewhere(name).as_slice() {
                [] => out.push_str(&format!("{name:<13} not installed; {}\n", install_hint(name))),
                old => out.push_str(&format!("{name:<13} installed for bt {} only, not for {VERSION}; {}\n", old.join(" and "), install_hint(name))),
            },
        }
    }
    Ok(out)
}

pub fn cli(args: &[String]) -> Result<i32, String> {
    let usage = "usage: bt feature add NAME | remove NAME | list | path NAME   (NAME is rust, cpp, vulkan, hypo or windows-arm64)";
    let args: Vec<&str> = args.iter().map(|a| canonical(a)).collect();
    match args[..] {
        [c, name] if c != "list" && built_in(name) => println!("{name} is built into this bt"),
        [c, name] if c == "add" => {
            add(name)?;
            println!("installed the {name} feature for bt {VERSION}");
        }
        [c, name] if c == "remove" => println!("{}", remove(name)?),
        [c] if c == "list" => print!("{}", list()?),
        [c, name] if c == "path" => println!("{}", path(name)?.display()),
        _ => return Err(usage.into()),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_beta_goes_without_hyper_o() {
        assert!(withheld_from("2.2.0-beta.1", HYPO).is_some());
        for version in ["2.2.0", "2.2.0-nightly.20270110.42"] {
            assert_eq!(withheld_from(version, HYPO), None, "{version}");
        }
        assert_eq!(withheld_from("2.2.0-beta.1", "rust"), None);
    }
}
