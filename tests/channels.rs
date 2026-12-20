//! `dist/channel.sh`, which decides the version each release channel publishes.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"];
    let out = Command::new("git").current_dir(dir).args(who).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn plan(dir: &Path, env: &[(&str, &str)]) -> String {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/channel.sh");
    let out = Command::new("sh").arg(script).current_dir(dir).env_remove("GITHUB_RUN_NUMBER").envs(env.iter().copied()).output().unwrap();
    assert!(out.status.success(), "{env:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn version(dir: &Path, env: &[(&str, &str)]) -> String {
    let out = plan(dir, env);
    out.lines().find_map(|l| l.strip_prefix("version=")).unwrap_or_else(|| panic!("{env:?}: {out}")).to_string()
}

#[test]
fn channels_number_their_releases() {
    let dir = std::env::temp_dir().join(format!("bt-channels-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    let commit = |name: &str| git(&dir, &["commit", "-q", "--allow-empty", "-m", name]);
    let branch = |name: &str| git(&dir, &["update-ref", &format!("refs/remotes/origin/{name}"), "HEAD"]);

    commit("1.x");
    git(&dir, &["tag", "v1.8.1"]);
    branch("stable");
    assert_eq!(plan(&dir, &[("CHANNEL", "beta")]), "go=false\n", "no branch");
    assert_eq!(plan(&dir, &[("CHANNEL", "stable")]), "go=false\n", "already released");

    commit("2.0");
    branch("stable");
    branch("beta");
    assert_eq!(version(&dir, &[("CHANNEL", "stable")]), "2.0.0");
    // A beta needs its newlog in the commit it is built from.
    assert_eq!(plan(&dir, &[("CHANNEL", "beta")]), "go=false\n", "no NEWLOG.md");
    std::fs::write(dir.join("NEWLOG.md"), "what is new\n").unwrap();
    git(&dir, &["add", "NEWLOG.md"]);
    commit("newlog");
    branch("stable");
    branch("beta");
    assert_eq!(version(&dir, &[("CHANNEL", "beta")]), "2.0.0-beta.1");

    git(&dir, &["tag", "v2.0.0"]);
    assert_eq!(plan(&dir, &[("CHANNEL", "stable")]), "go=false\n");
    commit("fix");
    branch("stable");
    branch("beta");
    assert_eq!(version(&dir, &[("CHANNEL", "stable"), ("PATCH", "true")]), "2.0.1");
    assert_eq!(version(&dir, &[("CHANNEL", "stable")]), "2.1.0");
    assert_eq!(plan(&dir, &[("CHANNEL", "beta"), ("BETA_AGE_DAYS", "26")]), "go=false\n");
    assert_eq!(version(&dir, &[("CHANNEL", "beta"), ("BETA_AGE_DAYS", "27")]), "2.1.0-beta.1");
    git(&dir, &["tag", "v2.1.0-beta.9"]);
    commit("more");
    branch("beta");
    assert_eq!(version(&dir, &[("CHANNEL", "beta")]), "2.1.0-beta.10");

    // The tenth month of fixes sorts as numbers, not letters.
    git(&dir, &["tag", "v2.9.0"]);
    git(&dir, &["tag", "v2.10.0"]);
    commit("later");
    branch("stable");
    assert_eq!(version(&dir, &[("CHANNEL", "stable")]), "2.11.0");
    let nightly = version(&dir, &[("CHANNEL", "nightly"), ("PUSHED", "HEAD"), ("GITHUB_RUN_NUMBER", "7")]);
    assert!(nightly.starts_with("2.11.0-nightly.") && nightly.ends_with(".7"), "{nightly}");
    std::fs::remove_dir_all(&dir).unwrap();
}
