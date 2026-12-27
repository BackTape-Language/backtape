//! `bt tryout FILE`: a program that can read and print and can change nothing outside its own memory.
//!
//! Once `on` is called, three places refuse: the interpreter opening a file for writing, fetching code
//! from an address, and starting a translator for a foreign block. `refuse` reports the first and last
//! with a line and a column before anything runs. The sandbox is in the language, not in the operating system: the
//! interpreter has no operation that writes, deletes, starts a program or reaches the network, but a
//! tryout can still read any file the person running it can read.

use crate::Error;
use crate::lex::{Tok, lex};
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

pub fn on() {
    ON.store(true, Ordering::SeqCst);
}

pub fn is_on() -> bool {
    ON.load(Ordering::SeqCst)
}

/// The first thing in `source` that a tryout may not do. A text that does not lex is left to the compiler,
/// which stops at the same places the three guards do.
pub fn refuse(source: &str) -> Result<(), Error> {
    let Ok(tokens) = lex(source, 1, 1) else { return Ok(()) };
    for t in &tokens {
        let Tok::Ident(word) = &t.tok else { continue };
        let (msg, help) = match word.as_str() {
            "write!" | "create!" | "append!" => (
                "a tryout cannot change a file",
                "a tryout can read and print; 'bt run' lets the program write",
            ),
            "rust!" | "c!" | "cpp!" => (
                "a tryout cannot run foreign code",
                "the foreign block is translated by another program; 'bt run' allows it",
            ),
            "extern" | "syscall!" => (
                "a tryout cannot call C or the system",
                "'extern' and 'syscall!' are for compiled programs; 'bt run' allows them",
            ),
            _ => continue,
        };
        return Err(Error::new(t.line, t.col, msg.into()).len(word.chars().count()).help(help));
    }
    Ok(())
}

// What follows installs the tryouts of the beta and nightly channels: that channel's own `bt`, kept apart
// from this one, which `bt tryout --beta FILE` starts in its tryout mode. Stable has none: this `bt` is it.

use crate::compile::Target;
use crate::feature;
use crate::sha256::sha256;
use std::path::PathBuf;
use std::process::Command;

pub const CHANNELS: [&str; 2] = ["beta", "nightly"];
const API: &str = "https://api.github.com/repos/BackTape-Language/backtape/releases?per_page=50";
const RELEASES: &str = "https://github.com/BackTape-Language/backtape/releases/download";

fn exe() -> String {
    format!("bt{}", std::env::consts::EXE_SUFFIX)
}

fn check(channel: &str) -> Result<(), String> {
    if CHANNELS.contains(&channel) { Ok(()) } else { Err(format!("there is no tryout '{channel}'; the tryouts are {}", CHANNELS.join(" and "))) }
}

fn folder(channel: &str) -> Result<PathBuf, String> {
    Ok(feature::home()?.join("tryouts").join(channel))
}

/// The installed program of a channel and the release it came from.
fn installed(channel: &str) -> Result<Option<(PathBuf, String)>, String> {
    let dir = folder(channel)?;
    let program = dir.join(exe());
    let tag = std::fs::read_to_string(dir.join("release")).unwrap_or_default().trim().to_string();
    Ok((program.is_file() && !tag.is_empty()).then_some((program, tag)))
}

/// The newest release of the channel, from the list GitHub gives newest first.
fn newest(channel: &str) -> Result<String, String> {
    let url = std::env::var("BT_TRYOUT_RELEASES").unwrap_or_else(|_| API.into());
    let body = String::from_utf8_lossy(&feature::fetch(&url)?).into_owned();
    let word = format!("-{channel}.");
    body.split("\"tag_name\"")
        .skip(1)
        .find_map(|rest| rest.split('"').nth(1).filter(|tag| tag.contains(&word)).map(str::to_string))
        .ok_or_else(|| format!("there is no {channel} release yet"))
}

/// Downloads the channel's newest `bt`, checks it against that release's `SHA256SUMS` and keeps it.
pub fn install(channel: &str) -> Result<String, String> {
    check(channel)?;
    let tag = newest(channel)?;
    let target = Target::host().ok_or("tryouts are built for macOS, Linux and Windows on x86-64 and arm64")?.name();
    let base = std::env::var("BT_RELEASE_URL").unwrap_or_else(|_| format!("{RELEASES}/{tag}"));
    let base = base.trim_end_matches('/');
    let file = format!("bt-{target}.{}", if target.starts_with("windows") { "zip" } else { "tar.gz" });
    let sums = String::from_utf8_lossy(&feature::fetch(&format!("{base}/SHA256SUMS"))?).into_owned();
    let want = sums
        .lines()
        .find_map(|l| {
            let (hash, f) = l.split_once(char::is_whitespace)?;
            (f.trim().trim_start_matches('*') == file).then(|| hash.to_string())
        })
        .ok_or(format!("{file} is not in the SHA256SUMS of {tag}, so it cannot be checked and is not installed"))?;
    let bytes = feature::fetch(&format!("{base}/{file}"))?;
    let got = feature::hex(sha256(&bytes));
    if got != want {
        return Err(format!("{file} does not match its SHA256SUMS entry (wanted {want}, got {got}); nothing was installed"));
    }
    let dir = folder(channel)?;
    let stage = dir.with_extension("part");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| format!("cannot create {}: {e}", stage.display()))?;
    let done = unpack(&bytes, &file, &stage).and_then(|()| {
        std::fs::write(stage.join("release"), &tag).map_err(|e| format!("cannot write the release name: {e}"))?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&stage, &dir).map_err(|e| format!("cannot install into {}: {e}", dir.display()))
    });
    if done.is_err() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    done.map(|()| tag)
}

fn unpack(bytes: &[u8], file: &str, stage: &std::path::Path) -> Result<(), String> {
    let archive = stage.join(file);
    std::fs::write(&archive, bytes).map_err(|e| format!("cannot write {}: {e}", archive.display()))?;
    let mut c = Command::new("tar");
    c.arg("-xf").arg(&archive).arg("-C").arg(stage);
    let o = feature::spawn(c, "tar", "unpack a tryout")?;
    let _ = std::fs::remove_file(&archive);
    if !o.status.success() {
        return Err(format!("cannot unpack {file}: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let program = stage.join(exe());
    let said = Command::new(&program).arg("--version").output().map_err(|e| format!("cannot run the download: {e}"))?;
    if !String::from_utf8_lossy(&said.stdout).starts_with("bt ") {
        return Err(format!("{file} does not hold a bt"));
    }
    Ok(())
}

pub fn remove(channel: &str) -> Result<String, String> {
    check(channel)?;
    let dir = folder(channel)?;
    if !dir.exists() {
        return Ok(format!("the {channel} tryout is not installed"));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove {}: {e}", dir.display()))?;
    Ok(format!("removed the {channel} tryout"))
}

pub fn list() -> Result<String, String> {
    let mut out = String::new();
    for channel in CHANNELS {
        match installed(channel)? {
            Some((_, tag)) => out.push_str(&format!("{channel:<8} {tag}\n")),
            None => out.push_str(&format!("{channel:<8} not installed; bt setup tryout {channel}\n")),
        }
    }
    Ok(out)
}

/// Runs the program with the channel's `bt` in its tryout mode: its sandbox, its newer language.
pub fn run_with(channel: &str, file: &str, args: &[String]) -> Result<i32, String> {
    check(channel)?;
    let Some((program, _)) = installed(channel)? else {
        return Err(format!("the {channel} tryout is not installed: run bt setup tryout {channel}"));
    };
    let status = Command::new(&program).arg("tryout").arg(file).args(args).status().map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    Ok(status.code().unwrap_or(1))
}
