//! `import "github.com/user/repo/path@version"`: the repository is fetched once with git into the
//! user's cache, and `bt.lock` beside the main file records which commit that was.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const HOST: &str = "github.com/";

/// Set by `bt lsp`: an import that is not already kept is an error, not a download.
pub static OFFLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A part of an address that can safely become a folder name and part of a URL.
fn part(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(['.', '-']) && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Splits `github.com/user/repo/path` into `user/repo` and the path inside it.
pub fn split(address: &str) -> Result<(String, &str), String> {
    let mut parts = address[HOST.len()..].splitn(3, '/');
    let (user, repo, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if path.is_empty() {
        return Err(format!("name a file in the repository: {HOST}user/repo/file@version"));
    }
    if !part(user) || !part(repo) || !path.split('/').all(part) {
        return Err(format!("'{address}' is a bad address"));
    }
    Ok((format!("{user}/{repo}"), path))
}

fn cache() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("BT_CACHE") {
        return Ok(dir);
    }
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    base.map(|b| b.join("backtape")).ok_or_else(|| "no cache folder: set BT_CACHE".into())
}

/// Runs git on the repository in `dir`: https only, no questions asked, no hooks, and links kept
/// as plain files.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    for setting in ["protocol.allow=never", "protocol.https.allow=always", "core.hooksPath=/dev/null", "core.symlinks=false", "core.autocrlf=false"] {
        command.args(["-c", setting]);
    }
    // Inside a git hook these point at the caller's repository.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"] {
        command.env_remove(name);
    }
    let out = command
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("cannot run git, which fetching needs: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(why.lines().find(|l| l.starts_with("fatal:") || l.starts_with("error:")).unwrap_or(why.trim()).to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The folder holding `repo` (`user/name`) at `version`: a tag, a branch or a full commit name.
/// The commit `lock` records wins over what the version means today.
pub fn checkout(lock: &Path, repo: &str, version: &str) -> Result<PathBuf, String> {
    let safe = !version.starts_with('-') && !version.contains("..") && version.chars().all(|c| c.is_ascii_alphanumeric() || "._-+/".contains(c));
    if version.is_empty() || !safe {
        return Err(format!("'{version}' is a bad version: use a tag, a branch or a commit"));
    }
    let wanted = format!("{HOST}{repo}@{version}");
    let recorded = std::fs::read_to_string(lock).unwrap_or_default();
    let commit = recorded
        .lines()
        .filter_map(|l| l.split_once(' '))
        .find(|(name, _)| *name == wanted)
        .map(|(_, c)| c.trim().to_string())
        .filter(|c| !c.is_empty() && c.chars().all(|d| d.is_ascii_hexdigit()));
    let home = cache()?.join("github.com").join(repo);
    if let Some(dir) = commit.as_ref().map(|c| home.join(c)).filter(|d| d.is_dir()) {
        return Ok(dir);
    }

    let fail = |why: String| format!("cannot fetch {wanted}: {why}");
    if OFFLINE.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(fail("not fetched while you type; run bt check to fetch it".into()));
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let part = home.join(format!("part-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&part).map_err(|e| fail(e.to_string()))?;
    let fetched = (|| {
        git(&part, &["init", "-q"])?;
        let url = format!("https://{HOST}{repo}");
        let what = commit.as_deref().unwrap_or(version);
        git(&part, &["fetch", "-q", "--depth", "1", "--no-tags", "--no-recurse-submodules", &url, what])?;
        git(&part, &["checkout", "-q", "--detach", "FETCH_HEAD"])?;
        git(&part, &["rev-parse", "HEAD"])
    })();
    let got = match fetched {
        Ok(got) => got,
        Err(why) => {
            let _ = std::fs::remove_dir_all(&part);
            // Usually a `url.insteadOf` setting that sends https://github.com/ somewhere else.
            let why = if why.contains("not allowed") {
                format!("{why} (your git settings rewrite https://{HOST}, and bt fetches over https only)")
            } else {
                why
            };
            return Err(fail(why));
        }
    };
    let _ = std::fs::remove_dir_all(part.join(".git"));
    let dir = home.join(&got);
    // Someone else may have put the same commit there meanwhile.
    if std::fs::rename(&part, &dir).is_err() {
        let _ = std::fs::remove_dir_all(&part);
        if !dir.is_dir() {
            return Err(fail(format!("cannot write {}", dir.display())));
        }
    }
    if commit.is_none() {
        let mut lines: Vec<String> = recorded.lines().filter(|l| l.split_once(' ').is_none_or(|(n, _)| n != wanted)).map(String::from).collect();
        lines.push(format!("{wanted} {got}"));
        std::fs::write(lock, lines.join("\n") + "\n").map_err(|e| fail(format!("cannot write {}: {e}", lock.display())))?;
    }
    Ok(dir)
}
