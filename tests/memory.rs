//! Memory: a list that grows gives its old block back, and nothing is lost by it.

use std::path::Path;
use std::process::Command;

/// 8 rounds, each the sum of 0..100000 plus one for each multiple of three.
const SUM: &str = "39999866672";

fn run(name: &str, extra: &[&str]) -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/memory").join(name);
    let o = Command::new(env!("CARGO_BIN_EXE_bt")).arg("run").args(extra).arg(file).output().unwrap();
    assert!(o.status.success(), "{extra:?}: {o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn big_lists_grown_over_and_over_in_rewind_blocks_keep_every_value_at_every_level() {
    for level in ["-O0", "-O1", "-O2", "-O3"] {
        assert_eq!(run("growth.bt", &[level]), SUM, "{level}");
    }
    // The interpreter has no pages to give back, and must agree.
    assert_eq!(run("growth.bt", &["--interpret"]), SUM, "--interpret");
}

/// Memory is counted on Linux only, by the system's own limit in kilobytes.
fn fits(file: &str, limit: u32) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("bt-fits-{}-{}", file.replace('/', "-"), std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
    let built = Command::new(env!("CARGO_BIN_EXE_bt")).arg("build").arg(&file).arg("-o").arg(dir.join("p")).output().unwrap();
    assert!(built.status.success(), "{built:?}");
    let o = Command::new("sh").args(["-c", &format!("ulimit -v {limit}; ./p")]).current_dir(&dir).output().unwrap();
    assert!(o.status.success(), "{file:?}: {o:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_map_keeps_new_keys_and_copies_no_others() {
    for level in ["-O0", "-O1", "-O2", "-O3", "--interpret"] {
        assert_eq!(run("keys.bt", &[level]), "{\"key 0\": 133334, \"key 1\": 133333, \"key 2\": 133333}", "{level}");
    }
    // 400,000 copies of a key do not fit.
    fits("tests/memory/keys.bt", 8_000);
}

/// `ways.txt` is what a compiler prints that frees nothing between trips.
#[test]
fn nobody_can_tell_that_a_trip_frees_its_text() {
    let want = include_str!("memory/ways.txt").replace('\r', "");
    for level in ["-O0", "-O1", "-O2", "-O3", "--interpret"] {
        assert_eq!(run("ways.bt", &[level]).replace('\r', ""), want.trim(), "{level}");
    }
}

#[test]
fn each_trip_of_a_loop_frees_its_text() {
    for level in ["-O0", "-O3", "--interpret"] {
        assert_eq!(run("trips.bt", &[level]), "b10000 10 30088890", "{level}");
    }
    // They need 1.2 MB, and 56 and 27 MB if nothing is freed.
    fits("tests/memory/trips.bt", 8_000);
    fits("benches/compare/words.bt", 8_000);
}

/// A function of another library may have the name of a built-in one, with other arguments. Libraries differ, so
/// this builds the program for one system and does not run it.
#[test]
fn a_function_of_another_library_may_be_named_like_a_built_in_one() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/memory/extern.bt");
    let out = std::env::temp_dir().join(format!("bt-extern-{}", std::process::id()));
    let o = Command::new(env!("CARGO_BIN_EXE_bt")).args(["build", "--target", "macos-arm64"]).arg(file).arg("-o").arg(&out).output().unwrap();
    let _ = std::fs::remove_file(&out);
    assert!(o.status.success(), "{o:?}");
}
