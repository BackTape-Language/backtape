//! `bt feature`: optional helpers downloaded from a release, checked against its SHA256SUMS.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../src/sha256.rs"]
#[allow(dead_code)]
mod sha256;

const BT: &str = env!("CARGO_BIN_EXE_bt");
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-feature-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", "x86_64") => "macos-x64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("windows", "x86_64") => "windows-x64",
        ("windows", "aarch64") => "windows-arm64",
        other => panic!("no feature is built for {other:?}"),
    }
}

fn exe(name: &str) -> String {
    format!("bt-feature-{name}{}", std::env::consts::EXE_SUFFIX)
}

fn hex(bytes: [u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A release folder holding the real `rust` feature built by this test run, with its checksums.
fn release(dir: &Path, name: &str) -> PathBuf {
    let release = dir.join("release");
    let pack = dir.join("pack");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::create_dir_all(&pack).unwrap();
    let built = match name {
        "rust" => env!("CARGO_BIN_EXE_bt-feature-rust"),
        _ => env!("CARGO_BIN_EXE_bt-feature-cpp"),
    };
    std::fs::copy(built, pack.join(exe(name))).unwrap();
    let archive = format!("bt-feature-{name}-{}.{}", target(), if cfg!(windows) { "zip" } else { "tar.gz" });
    let made = Command::new("tar")
        .args([if cfg!(windows) { "-acf" } else { "-czf" }, release.join(&archive).to_str().unwrap(), "-C", pack.to_str().unwrap(), &exe(name)])
        .status()
        .unwrap();
    assert!(made.success());
    sums(&release);
    release
}

/// Writes SHA256SUMS for every archive in the folder.
fn sums(release: &Path) {
    let mut text = String::new();
    let mut names: Vec<_> = std::fs::read_dir(release).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    for file in names.into_iter().filter(|f| f.starts_with("bt-feature-")) {
        text.push_str(&format!("{}  {file}\n", hex(sha256::sha256(&std::fs::read(release.join(&file)).unwrap()))));
    }
    std::fs::write(release.join("SHA256SUMS"), text).unwrap();
}

fn url(path: &Path) -> String {
    format!("file://{}", path.to_str().unwrap().replace('\\', "/"))
}

fn bt(home: &Path, release: Option<&Path>, args: &[&str]) -> Output {
    let mut command = Command::new(BT);
    command.args(args).env("BT_HOME", home).env_remove("BT_RELEASE_URL");
    if let Some(r) = release {
        command.env("BT_RELEASE_URL", url(r));
    }
    command.output().unwrap()
}

fn text(o: &Output) -> (String, String) {
    (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn a_feature_is_downloaded_checked_and_listed() {
    let dir = scratch("add");
    let release = release(&dir, "rust");
    let home = dir.join("home");
    let added = bt(&home, Some(&release), &["feature", "add", "rust"]);
    let (out, err) = text(&added);
    assert!(added.status.success(), "{out}{err}");
    let listed = text(&bt(&home, None, &["feature", "list"])).0;
    assert!(listed.contains("rust") && listed.contains(VERSION) && !listed.lines().any(|l| l.starts_with("rust") && l.contains("not installed")), "{listed}");
    assert!(listed.lines().any(|l| l.starts_with("cpp") && l.contains("not installed")), "{listed}");
    let path = text(&bt(&home, None, &["feature", "path", "rust"])).0;
    assert!(Path::new(path.trim()).is_file(), "{path}");
    assert!(path.contains(VERSION), "{path}");
    // The feature answers for itself, with this version.
    let said = Command::new(path.trim()).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), format!("bt-feature-rust {VERSION}"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_download_that_does_not_match_its_checksum_is_refused_and_removed() {
    let dir = scratch("tamper");
    let release = release(&dir, "rust");
    let archive = release.join(format!("bt-feature-rust-{}.{}", target(), if cfg!(windows) { "zip" } else { "tar.gz" }));
    let mut bytes = std::fs::read(&archive).unwrap();
    // The checksums stay as they were; the archive changes after they were written.
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&archive, bytes).unwrap();
    let home = dir.join("home");
    let added = bt(&home, Some(&release), &["feature", "add", "rust"]);
    let (_, err) = text(&added);
    assert!(!added.status.success());
    assert!(err.contains("does not match") && err.contains("SHA256SUMS"), "{err}");
    let left: Vec<_> = walk(&home);
    assert!(left.iter().all(|p| !p.to_string_lossy().contains("bt-feature-rust")), "left behind: {left:?}");
    assert!(!text(&bt(&home, None, &["feature", "list"])).0.lines().any(|l| l.starts_with("rust") && !l.contains("not installed")));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            all.push(e.path());
            if e.path().is_dir() {
                all.extend(walk(&e.path()));
            }
        }
    }
    all
}

#[test]
fn a_feature_installed_for_another_version_is_not_used_and_the_message_names_both() {
    let dir = scratch("version");
    let home = dir.join("home");
    let other = home.join("features").join("0.0.1").join("rust");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(exe("rust")), b"old").unwrap();
    let listed = text(&bt(&home, None, &["feature", "list"])).0;
    assert!(listed.lines().any(|l| l.starts_with("rust") && l.contains("0.0.1") && l.contains(VERSION)), "{listed}");
    let path = bt(&home, None, &["feature", "path", "rust"]);
    let (_, err) = text(&path);
    assert!(!path.status.success());
    assert!(err.contains("0.0.1") && err.contains(VERSION) && err.contains("bt feature add rust"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_feature_can_be_removed() {
    let dir = scratch("remove");
    let release = release(&dir, "cpp");
    let home = dir.join("home");
    assert!(bt(&home, Some(&release), &["feature", "add", "cpp"]).status.success());
    assert!(bt(&home, None, &["feature", "path", "cpp"]).status.success());
    let removed = bt(&home, None, &["feature", "remove", "cpp"]);
    assert!(removed.status.success(), "{:?}", text(&removed));
    assert!(!bt(&home, None, &["feature", "path", "cpp"]).status.success());
    // Removing what is not there says so, and is not a failure to start with.
    let again = bt(&home, None, &["feature", "remove", "cpp"]);
    assert!(again.status.success() && text(&again).0.contains("not installed"), "{:?}", text(&again));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unknown_features_and_missing_downloads_are_named() {
    let dir = scratch("unknown");
    let home = dir.join("home");
    let o = bt(&home, None, &["feature", "add", "fortran"]);
    assert!(!o.status.success() && text(&o).1.contains("rust") && text(&o).1.contains("cpp"), "{:?}", text(&o));
    // A release that has no archive for the feature.
    let release = dir.join("empty");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::write(release.join("SHA256SUMS"), "").unwrap();
    let o = bt(&home, Some(&release), &["feature", "add", "rust"]);
    assert!(!o.status.success() && text(&o).1.contains("not in"), "{:?}", text(&o));
    std::fs::remove_dir_all(&dir).unwrap();
}

// Not on Windows: it finds curl.exe in System32 whatever PATH says.
#[cfg(unix)]
#[test]
fn without_curl_it_says_what_is_missing() {
    let dir = scratch("nocurl");
    let empty = dir.join("nothing");
    std::fs::create_dir_all(&empty).unwrap();
    let o = Command::new(BT)
        .args(["feature", "add", "rust"])
        .env("BT_HOME", dir.join("home"))
        .env("PATH", &empty)
        .output()
        .unwrap();
    assert!(!o.status.success() && text(&o).1.contains("curl"), "{:?}", text(&o));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn features_cargo_installed_beside_bt_count() {
    let dir = scratch("cargo");
    let bin = dir.join(".cargo/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let copy = bin.join(format!("bt{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(BT, &copy).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_bt-feature-rust"), bin.join(exe("rust"))).unwrap();
    let o = Command::new(&copy).args(["feature", "list"]).env("BT_HOME", dir.join("home")).env_remove("CARGO_HOME").output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains(&format!("rust          {VERSION}")) && out.contains("cpp           not installed"), "{out}");
    let o = Command::new(&copy).args(["feature", "remove", "rust"]).env("BT_HOME", dir.join("home")).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("came with cargo install"));
    std::fs::remove_dir_all(&dir).unwrap();
}
