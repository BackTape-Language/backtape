//! `bt tryout FILE`: a program that can read and print, and can change nothing.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../src/sha256.rs"]
#[allow(dead_code)]
mod sha256;

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-tryout-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tryout(dir: &Path, file: &str, text: &str) -> Output {
    std::fs::write(dir.join(file), text).unwrap();
    Command::new(BT).current_dir(dir).args(["tryout", file]).output().unwrap()
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    all.sort();
    all
}

#[test]
fn a_tryout_reads_a_file_and_prints_and_leaves_the_folder_as_it_was() {
    let dir = scratch("reads");
    std::fs::write(dir.join("data.txt"), "one\ntwo\n").unwrap();
    let before = names(&dir);
    let o = tryout(&dir, "main.bt", "with f := open!(\"data.txt\") {\n    for line in lines!(f) {\n        print!(upper(line))\n    }\n}\n");
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "ONE\nTWO\n");
    let mut expected = before;
    expected.push("main.bt".into());
    expected.sort();
    assert_eq!(names(&dir), expected, "a tryout writes no cache and no file");
}

#[test]
fn a_tryout_refuses_what_changes_a_file_and_names_the_word() {
    for word in ["write!(\"out.txt\", \"x\")", "create!(\"out.txt\")", "append!(\"out.txt\")"] {
        let dir = scratch("writes");
        let o = tryout(&dir, "main.bt", &format!("{word}\n"));
        assert!(!o.status.success(), "{word}");
        let said = said(&o);
        assert!(said.contains("main.bt:1:1") && said.contains("cannot change a file"), "{word}: {said}");
        assert!(!dir.join("out.txt").exists(), "{word} made a file");
    }
}

#[test]
fn a_tryout_refuses_code_from_an_address_and_foreign_blocks() {
    let dir = scratch("outside");
    let o = tryout(&dir, "main.bt", "import \"github.com/some/thing/lib@v1.0.0\"\nprint!(1)\n");
    assert!(!o.status.success());
    assert!(said(&o).contains("tryout") && said(&o).contains("address"), "{}", said(&o));
    let o = tryout(&dir, "main.bt", "c! {\n    int f(void) { return 1; }\n}\nprint!(1)\n");
    assert!(!o.status.success());
    assert!(said(&o).contains("tryout") && said(&o).contains("foreign"), "{}", said(&o));
}

#[test]
fn bt_run_is_not_changed_by_it() {
    let dir = scratch("run");
    std::fs::write(dir.join("main.bt"), "write!(\"out.txt\", \"x\")\n").unwrap();
    let o = Command::new(BT).current_dir(&dir).args(["run", "main.bt"]).output().unwrap();
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(std::fs::read_to_string(dir.join("out.txt")).unwrap(), "x");
}

#[test]
fn a_tryout_also_looks_into_what_it_imports_and_reads_ez_files() {
    let dir = scratch("imports");
    std::fs::write(dir.join("save.bt"), "fn save!() {\n    write!(\"out.txt\", \"x\")\n}\n").unwrap();
    let o = tryout(&dir, "main.bt", "import \"save\"\nsave.save!()\n");
    assert!(!o.status.success());
    assert!(said(&o).contains("save.bt:2:5") && said(&o).contains("cannot change a file"), "{}", said(&o));
    assert!(!dir.join("out.txt").exists());

    // The same in `.ez` spelling, and a harmless `.ez` program runs.
    let o = tryout(&dir, "main.ez", "write(\"out.txt\", \"x\")\n");
    assert!(!o.status.success() && said(&o).contains("cannot change a file"), "{}", said(&o));
    let o = tryout(&dir, "fine.ez", "total = 0\nfor n in [1, 2, 3] {\n    total += n\n}\nprint(total)\n");
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "6\n");
}

fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", "x86_64") => "macos-x64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("windows", "x86_64") => "windows-x64",
        ("windows", "aarch64") => "windows-arm64",
        other => panic!("no bt is built for {other:?}"),
    }
}

fn asset() -> String {
    format!("bt-{}.{}", target(), if target().starts_with("windows") { "zip" } else { "tar.gz" })
}

/// A fake release folder holding this build's own `bt` as the channel's download, its checksums, and a list
/// of releases with a newer nightly than beta.
fn release(dir: &Path) -> PathBuf {
    let release = dir.join("release");
    let pack = dir.join("pack");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::create_dir_all(&pack).unwrap();
    let bt = format!("bt{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(BT, pack.join(&bt)).unwrap();
    let file = asset();
    let made = Command::new("tar").args(["-czf"]).arg(release.join(&file)).arg("-C").arg(&pack).arg(&bt).status().unwrap();
    assert!(made.success());
    let hash: String = sha256::sha256(&std::fs::read(release.join(&file)).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(release.join("SHA256SUMS"), format!("{hash}  {file}\n")).unwrap();
    std::fs::write(
        release.join("releases.json"),
        r#"[{"tag_name": "v9.9.9-nightly.2"}, {"tag_name": "v9.9.9-beta.1"}, {"tag_name": "v9.9.8"}]"#,
    )
    .unwrap();
    release
}

fn with_release(dir: &Path, args: &[&str]) -> Output {
    let release = release(dir);
    let url = |name: &str| format!("file://{}", release.join(name).display());
    Command::new(BT)
        .current_dir(dir)
        .env("BT_HOME", dir.join("home"))
        .env("BT_RELEASE_URL", url("").trim_end_matches('/'))
        .env("BT_TRYOUT_RELEASES", url("releases.json"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_channel_tryout_is_installed_checked_and_used() {
    let dir = scratch("install");
    let o = with_release(&dir, &["setup", "tryout", "nightly"]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("v9.9.9-nightly.2"), "{}", String::from_utf8_lossy(&o.stdout));

    let listed = with_release(&dir, &["setup", "tryout", "list"]);
    let text = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(text.contains("nightly") && text.contains("v9.9.9-nightly.2") && text.contains("beta") && text.contains("not installed"), "{text}");

    // Run through it: it reads and prints, and it still refuses to write.
    std::fs::write(dir.join("ok.bt"), "print!(6 * 7)\n").unwrap();
    let o = with_release(&dir, &["tryout", "--nightly", "ok.bt"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "42\n");
    std::fs::write(dir.join("bad.bt"), "write!(\"out.txt\", \"x\")\n").unwrap();
    let o = with_release(&dir, &["tryout", "--nightly", "bad.bt"]);
    assert!(!o.status.success() && said(&o).contains("cannot change a file"), "{}", said(&o));
    assert!(!dir.join("out.txt").exists());

    // Not installed: it says how to install, and does not fall back to something else.
    let o = with_release(&dir, &["tryout", "--beta", "ok.bt"]);
    assert!(!o.status.success() && said(&o).contains("bt setup tryout beta"), "{}", said(&o));

    let o = with_release(&dir, &["setup", "tryout", "remove", "nightly"]);
    assert!(o.status.success(), "{}", said(&o));
    let o = with_release(&dir, &["tryout", "--nightly", "ok.bt"]);
    assert!(!o.status.success());
}

#[test]
fn a_tryout_download_that_does_not_match_its_checksum_is_not_installed() {
    let dir = scratch("checksum");
    let release = release(&dir);
    std::fs::write(release.join("SHA256SUMS"), format!("{}  {}\n", "0".repeat(64), asset())).unwrap();
    let url = |name: &str| format!("file://{}", release.join(name).display());
    let o = Command::new(BT)
        .env("BT_HOME", dir.join("home"))
        .env("BT_RELEASE_URL", url("").trim_end_matches('/'))
        .env("BT_TRYOUT_RELEASES", url("releases.json"))
        .args(["setup", "tryout", "beta"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(said(&o).contains("does not match"), "{}", said(&o));
    assert!(!dir.join("home/tryouts/beta").exists());
}

#[test]
fn a_tryout_cannot_call_c_or_the_system() {
    let dir = scratch("system");
    let o = tryout(&dir, "main.bt", "extern \"libc\" \"getpid\" fn pid() -> int\nprint! pid()\n");
    assert!(!o.status.success());
    assert!(said(&o).contains("main.bt:1:1") && said(&o).contains("a tryout cannot call C or the system"), "{}", said(&o));
    let o = tryout(&dir, "main.bt", "r := syscall!(39)\nprint! r\n");
    assert!(!o.status.success());
    assert!(said(&o).contains("main.bt:1:6") && said(&o).contains("a tryout cannot call C or the system"), "{}", said(&o));
}

#[test]
fn a_tryout_refuses_a_foreign_block_in_an_imported_module_before_asking_for_a_translator() {
    let dir = scratch("foreign-import");
    std::fs::write(dir.join("foreign.bt"), "c! {\n    int f(void) { return 1; }\n}\n").unwrap();
    let o = tryout(&dir, "main.bt", "import \"foreign\"\nprint! 104\n");
    assert!(!o.status.success());
    let err = said(&o);
    assert!(err.contains("foreign.bt:1:1") && err.contains("a tryout cannot run foreign code") && !err.contains("needs the cpp feature"), "{err}");
}
