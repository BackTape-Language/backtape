//! `bt add`, `bt remove`, `bt update` and `bt translate`, with crates in folders so that nothing
//! is downloaded. Skipped without `cargo`, unless `BT_REQUIRE_RUSTC` is set.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");
const RUST: &str = env!("CARGO_BIN_EXE_bt-feature-rust");

struct Project(PathBuf);

impl Project {
    /// A folder with the rust feature installed in its own `BT_HOME`, and some crates.
    fn new(name: &str, crates: &[(&str, &str, &str)]) -> Option<Project> {
        if Command::new("cargo").arg("--version").output().is_err() {
            assert!(std::env::var_os("BT_REQUIRE_RUSTC").is_none(), "cargo is required and missing");
            eprintln!("skipped: no cargo");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("bt-package-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let feature = dir.join("home/features").join(env!("CARGO_PKG_VERSION")).join("rust");
        std::fs::create_dir_all(&feature).unwrap();
        std::fs::copy(RUST, feature.join(Path::new(RUST).file_name().unwrap())).unwrap();
        std::fs::create_dir_all(dir.join("app")).unwrap();
        let project = Project(dir);
        for (folder, manifest, source) in crates {
            project.write(&format!("{folder}/Cargo.toml"), &format!("{manifest}\n"));
            let file = if source.contains("fn main()") { "main.rs" } else { "lib.rs" };
            project.write(&format!("{folder}/src/{file}"), source);
        }
        Some(project)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join("app").join(path)).unwrap_or_default()
    }

    fn bt(&self, args: &[&str]) -> Output {
        Command::new(BT).args(args).current_dir(self.0.join("app")).env("BT_HOME", self.0.join("home")).output().unwrap()
    }

    /// Runs `bt` and expects success; returns what it printed.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.bt(args);
        assert!(o.status.success(), "bt {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn fails(&self, args: &[&str]) -> String {
        let o = self.bt(args);
        assert!(!o.status.success(), "bt {args:?} succeeded: {}", String::from_utf8_lossy(&o.stdout));
        String::from_utf8_lossy(&o.stderr).into_owned()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn manifest(name: &str, version: &str, deps: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n[dependencies]\n{deps}")
}

#[test]
fn a_crate_and_what_it_uses_are_added_and_imported() {
    let shapes = manifest("my-shapes", "1.0.0", "helper = { path = \"../util\", package = \"util\", features = [\"extra\"] }");
    let util = manifest("util", "0.2.0", "[features]\nextra = []");
    let tool = manifest("tool", "0.1.0", "");
    let Some(p) = Project::new(
        "add",
        &[
            ("shapes", &shapes, "pub fn area(side: i64) -> i64 { helper::twice(side * side) / 2 + helper::extra() }\npub fn report(side: i64) { println!(\"area {}\", area(side)); }\n"),
            ("util", &util, "pub fn twice(x: i64) -> i64 { x * 2 }\n#[cfg(feature = \"extra\")]\npub fn extra() -> i64 { 1 }\n"),
            ("tool", &tool, "fn main() { println!(\"tool ran\"); }\n"),
        ],
    ) else {
        return;
    };
    assert!(p.ok(&["add", "my-shapes", "--path", "../shapes"]).contains("import \"my_shapes\""));
    p.write("app/main.bt", "import \"my_shapes\"\nprint!(str(my_shapes.area(3)))\nmy_shapes.report!(4)\n");
    assert_eq!(p.ok(&["run", "main.bt"]), "10\narea 17\n");
    let lock = p.read("bt.lock");
    for line in ["module my_shapes bt_modules/my-shapes-1.0.0/my_shapes.bt ", "crate my-shapes 1.0.0 path ", "crate util 0.2.0 path "] {
        assert!(lock.contains(line), "{line} missing from\n{lock}");
    }

    // A program has no library: it is added as something to build.
    assert!(p.ok(&["add", "tool", "--path", "../tool"]).contains("bt build bt_modules/tool-0.1.0/main.bt"));
    assert_eq!(p.ok(&["run", "bt_modules/tool-0.1.0/main.bt"]), "tool ran\n");
    p.ok(&["remove", "tool"]);
    assert!(!p.read("bt.toml").contains("tool"));
    assert!(!p.0.join("app/bt_modules/tool-0.1.0").exists());

    // A file changed by hand is noticed.
    let file = "bt_modules/my-shapes-1.0.0/my_shapes.bt";
    p.write(&format!("app/{file}"), &(p.read(file) + "// mine\n"));
    assert!(p.fails(&["run", "main.bt"]).contains("has changed since bt add wrote it"));
    assert_eq!(p.ok(&["run", "--allow-edited", "main.bt"]), "10\narea 17\n");
    // Adding or removing translates everything again, which would lose the edit.
    assert!(p.fails(&["add", "tool", "--path", "../tool"]).contains("would discard the edit"));
    assert!(p.fails(&["remove", "my-shapes"]).contains("would discard the edit"));
    assert!(p.read(file).ends_with("// mine\n"));
    p.ok(&["update"]);
    assert_eq!(p.ok(&["run", "main.bt"]), "10\narea 17\n");
}

#[test]
fn two_versions_of_one_crate_live_side_by_side() {
    let (one, two) = (manifest("num", "1.0.0", ""), manifest("num", "2.0.0", ""));
    let old = manifest("old", "0.1.0", "num = { path = \"../num1\" }");
    let new = manifest("new", "0.1.0", "num = { path = \"../num2\" }");
    let Some(p) = Project::new(
        "versions",
        &[
            ("num1", &one, "pub fn value() -> i64 { 1 }\n"),
            ("num2", &two, "pub fn value() -> i64 { 2 }\n"),
            ("old", &old, "pub fn old_value() -> i64 { num::value() }\n"),
            ("new", &new, "pub fn new_value() -> i64 { num::value() }\n"),
        ],
    ) else {
        return;
    };
    p.ok(&["add", "old", "--path", "../old"]);
    p.ok(&["add", "new", "--path", "../new"]);
    p.write("app/main.bt", "import \"old\"\nimport \"new\"\nprint!(str(old.old_value()) + str(new.new_value()))\n");
    assert_eq!(p.ok(&["run", "main.bt"]), "12\n");
}

#[test]
fn what_cannot_be_translated_writes_nothing_and_says_who_needed_it() {
    let good = manifest("good", "1.0.0", "");
    let outer = manifest("outer", "1.0.0", "inner = { path = \"../inner\" }");
    let inner = manifest("inner", "1.0.0", "");
    let Some(p) = Project::new(
        "refused",
        &[
            ("good", &good, "pub fn one() -> i64 { 1 }\n"),
            ("outer", &outer, "pub fn go() -> i64 { inner::peek() }\n"),
            ("inner", &inner, "pub fn peek() -> i64 {\n    unsafe { 1 }\n}\n"),
        ],
    ) else {
        return;
    };
    p.ok(&["add", "good", "--path", "../good"]);
    let before = (p.read("bt.toml"), p.read("bt.lock"));
    let why = p.fails(&["add", "outer", "--path", "../outer"]);
    for part in ["inner", "unsafe is not supported (", "lib.rs:2)", "no raw memory", "needed by outer", "Nothing was written"] {
        assert!(why.contains(part), "{part} missing from\n{why}");
    }
    assert_eq!((p.read("bt.toml"), p.read("bt.lock")), before);
    assert!(p.0.join("app/bt_modules/good-1.0.0/good.bt").is_file());
}

#[test]
fn translate_writes_a_file_or_a_crate_folder() {
    let dep = manifest("dep", "1.0.0", "");
    let top = manifest("top", "1.0.0", "dep = { path = \"../dep\" }");
    let Some(p) = Project::new("translate", &[("dep", &dep, "pub fn five() -> i64 { 5 }\n"), ("top", &top, "fn main() { println!(\"{}\", dep::five()); }\n")]) else {
        return;
    };
    p.write("app/one.rs", "fn main() {\n    println!(\"one\");\n}\n");
    p.ok(&["translate", "one.rs", "-o", "out"]);
    assert_eq!(p.ok(&["run", "out/one.bt"]), "one\n");
    p.ok(&["translate", "../top", "-o", "out"]);
    assert_eq!(p.ok(&["run", "out/top.bt"]), "5\n");
    p.write("app/bad.rs", "fn main() {\n    unsafe {}\n}\n");
    assert!(p.fails(&["translate", "bad.rs"]).contains("bad.rs:2: unsafe is not supported"));
}

#[test]
fn two_adds_at_once_both_stay() {
    let (one, two) = (manifest("one", "0.1.0", ""), manifest("two", "0.1.0", ""));
    let Some(p) = Project::new("race", &[("one", &one, "pub fn a() -> i64 { 1 }\n"), ("two", &two, "pub fn b() -> i64 { 2 }\n")]) else {
        return;
    };
    // Both start before either finishes, which is what lost one of them before.
    let start = |path: &str| Command::new(BT).args(["add", path, "--path", &format!("../{path}")]).current_dir(p.0.join("app")).env("BT_HOME", p.0.join("home")).output();
    std::thread::scope(|s| {
        let (a, b) = (s.spawn(|| start("one")), s.spawn(|| start("two")));
        for o in [a.join().unwrap().unwrap(), b.join().unwrap().unwrap()] {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    });
    let (toml, lock) = (p.read("bt.toml"), p.read("bt.lock"));
    assert!(toml.contains("one") && toml.contains("two"), "bt.toml lost one:\n{toml}");
    assert!(lock.contains("one") && lock.contains("two"), "bt.lock lost one:\n{lock}");
}

#[test]
fn a_command_waits_for_the_folder_and_says_so() {
    let Some(p) = Project::new("wait", &[]) else { return };
    let held = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(p.0.join("app/.bt-lock")).unwrap();
    held.lock().unwrap();
    let child = Command::new(BT).args(["remove", "nothing"]).current_dir(p.0.join("app")).env("BT_HOME", p.0.join("home")).stderr(std::process::Stdio::piped()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    held.unlock().unwrap();
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("waiting for another bt command in this folder"), "{said}");
    assert!(said.contains("'nothing' is not in bt.toml"), "ran after the lock was freed: {said}");
}

#[test]
fn a_crate_that_translates_to_nothing_says_so_when_it_is_added() {
    let quiet = manifest("quiet", "1.0.0", "");
    let loud = manifest("loud", "1.0.0", "");
    let Some(p) = Project::new(
        "empty-module",
        &[("quiet", &quiet, "pub trait Greet {\n    fn hi(&self) -> i64;\n}\n"), ("loud", &loud, "pub fn one() -> i64 { 1 }\n")],
    ) else {
        return;
    };
    let said = p.ok(&["add", "quiet", "--path", "../quiet"]);
    assert!(said.contains("added quiet 1.0.0") && said.contains("nothing in it could be translated"), "{said}");
    let said = p.ok(&["add", "loud", "--path", "../loud"]);
    assert!(said.contains("added loud 1.0.0") && !said.contains("nothing in it"), "{said}");
}
