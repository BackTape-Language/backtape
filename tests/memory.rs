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

/// Memory is counted on Linux only, by the system's own limit: 400,000 copies of a key do not fit in it.
#[test]
fn a_map_keeps_new_keys_and_copies_no_others() {
    for level in ["-O0", "-O1", "-O2", "-O3", "--interpret"] {
        assert_eq!(run("keys.bt", &[level]), "{\"key 0\": 133334, \"key 1\": 133333, \"key 2\": 133333}", "{level}");
    }
    #[cfg(target_os = "linux")]
    {
        let dir = std::env::temp_dir().join(format!("bt-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/memory/keys.bt");
        let built = Command::new(env!("CARGO_BIN_EXE_bt")).arg("build").arg(file).arg("-o").arg(dir.join("keys")).output().unwrap();
        assert!(built.status.success(), "{built:?}");
        let o = Command::new("sh").args(["-c", "ulimit -v 8000; ./keys"]).current_dir(&dir).output().unwrap();
        assert!(o.status.success(), "{o:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
