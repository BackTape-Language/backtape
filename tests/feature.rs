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
        "vulkan" => env!("CARGO_BIN_EXE_bt-feature-vulkan"),
        // A `bt` under another name; it says the name it was given.
        "hypo" => BT,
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
fn hyper_o_answers_to_both_of_its_names() {
    let dir = scratch("hypo-names");
    let release = release(&dir, "hypo");
    for name in ["hypo", "hypero"] {
        let home = dir.join(name);
        let (out, err) = text(&bt(&home, Some(&release), &["feature", "add", name]));
        assert!(out.contains("installed the hypo feature"), "{out}{err}");
        assert!(has(&home, "hypo"));
        let listed = text(&bt(&home, None, &["feature", "list"])).0;
        assert_eq!(listed.lines().filter(|l| l.starts_with("hyp")).count(), 1, "{listed}");
        assert!(text(&bt(&home, None, &["feature", "remove", name])).0.contains("removed the hypo feature"));
        assert!(!has(&home, "hypo"));
    }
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

/// Runs `bt setup toolchain` with the given answers on its input (`None`: no input at all, so not a terminal).
fn setup(home: &Path, release: Option<&Path>, args: &[&str], input: Option<&str>, ask: bool) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut command = Command::new(BT);
    command.arg("setup").arg("toolchain").args(args).env("BT_HOME", home).env_remove("BT_RELEASE_URL").env_remove("BT_SETUP_ASK");
    if let Some(r) = release {
        command.env("BT_RELEASE_URL", url(r));
    }
    if ask {
        command.env("BT_SETUP_ASK", "1");
    }
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(text) = input {
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn has(home: &Path, name: &str) -> bool {
    home.join("features").join(VERSION).join(name).join(exe(name)).is_file()
}

/// A release with the rust, cpp, vulkan and hypo features in it. The windows-arm64 download is not made, so asking for it fails.
fn two(dir: &Path) -> PathBuf {
    release(dir, "rust");
    release(dir, "cpp");
    release(dir, "hypo");
    release(dir, "vulkan")
}

const ARM_BUILT_IN: bool = cfg!(all(windows, target_arch = "aarch64"));

#[test]
fn setup_installs_what_is_named_and_a_second_run_changes_nothing() {
    let dir = scratch("setup-only");
    let (release, home) = (two(&dir), dir.join("home"));
    let first = setup(&home, Some(&release), &["--only", "rust,cpp"], None, false);
    let (out, err) = text(&first);
    assert!(first.status.success(), "{out}{err}");
    assert!(has(&home, "rust") && has(&home, "cpp"), "{out}{err}");
    assert!(out.contains("rust: installed and checked") && out.contains("done: 2 installed"), "{out}");
    let again = setup(&home, Some(&release), &["--only", "rust,cpp"], None, false);
    let (out, _) = text(&again);
    assert!(again.status.success() && out.contains("nothing to do"), "{out}");
}

#[test]
fn setup_without_a_flag_and_without_a_terminal_says_how_and_does_not_wait() {
    let dir = scratch("setup-script");
    let refused = setup(&dir.join("home"), None, &[], None, false);
    let (out, err) = text(&refused);
    assert_eq!(refused.status.code(), Some(1), "{out}{err}");
    assert!(err.contains("--default") && err.contains("--only") && err.contains("--list"), "{err}");
    assert!(!dir.join("home").join("features").exists());
}

#[test]
fn setup_asks_a_or_b_and_b_asks_for_each_one() {
    let dir = scratch("setup-ask");
    let (release, home) = (two(&dir), dir.join("home"));
    // b: yes to rust, no to cpp, vulkan and hypo (and no to windows-arm64 where it is asked).
    let custom = setup(&home, Some(&release), &[], Some("b\ny\nn\nn\nn\nn\n"), true);
    let (out, err) = text(&custom);
    assert!(custom.status.success(), "{out}{err}");
    assert!(out.contains("[a] Default") && out.contains("[b] Custom"), "{out}");
    assert!(has(&home, "rust") && !has(&home, "cpp"), "{out}{err}");
    // a: everything that is offered. Windows on arm64 has no download in this release, so it fails there.
    let all = setup(&home, Some(&release), &[], Some("a\n"), true);
    let (out, err) = text(&all);
    assert!(has(&home, "rust") && has(&home, "cpp"), "{out}{err}");
    assert!(out.contains("rust: already installed"), "{out}");
    assert_eq!(all.status.success(), ARM_BUILT_IN, "{out}{err}");
    // An input that ends is an answer, not a reason to hang.
    let ended = setup(&dir.join("other"), Some(&release), &[], Some(""), true);
    assert_eq!(ended.status.code(), Some(1));
    assert!(text(&ended).1.contains("input ended"));
}

#[test]
fn setup_lists_states_and_download_sizes() {
    let dir = scratch("setup-list");
    let (release, home) = (two(&dir), dir.join("home"));
    let before = text(&setup(&home, Some(&release), &["--list"], None, false)).0;
    assert!(before.lines().any(|l| l.starts_with("rust") && l.contains("not installed") && (l.contains(" KB") || l.contains(" MB"))), "{before}");
    setup(&home, Some(&release), &["--only", "rust"], None, false);
    let after = text(&setup(&home, Some(&release), &["--list"], None, false)).0;
    assert!(after.lines().any(|l| l.starts_with("rust") && l.contains("installed") && !l.contains("not installed")), "{after}");
    assert!(after.lines().any(|l| l.starts_with("cpp") && l.contains("not installed")), "{after}");
}

#[test]
fn setup_carries_over_the_features_of_the_version_before() {
    let dir = scratch("setup-carry");
    let (release, home) = (two(&dir), dir.join("home"));
    let nothing = setup(&home, Some(&release), &["--carry-over"], None, false);
    assert!(text(&nothing).0.contains("nothing to carry over") && !has(&home, "rust"));
    let old = home.join("features").join("1.0.0").join("rust");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(exe("rust")), "an old one").unwrap();
    let carried = setup(&home, Some(&release), &["--carry-over"], None, false);
    let (out, err) = text(&carried);
    assert!(carried.status.success() && has(&home, "rust") && !has(&home, "cpp"), "{out}{err}");
}

#[test]
fn setup_refuses_an_unknown_feature_and_reports_one_that_fails_but_goes_on() {
    let dir = scratch("setup-bad");
    let (release, home) = (two(&dir), dir.join("home"));
    let unknown = setup(&home, Some(&release), &["--only", "rust,nonsense"], None, false);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(text(&unknown).1.contains("there is no feature 'nonsense'") && !has(&home, "rust"));
    if !ARM_BUILT_IN {
        let mixed = setup(&home, Some(&release), &["--only", "windows-arm64,rust"], None, false);
        let (out, err) = text(&mixed);
        assert_eq!(mixed.status.code(), Some(1), "{out}{err}");
        assert!(err.contains("windows-arm64:") && err.contains("1 failed, 1 installed") && has(&home, "rust"), "{out}{err}");
    }
}
