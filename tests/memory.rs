//! Memory: a list that grows gives its old block back, and nothing is lost by it.

use std::path::Path;
use std::process::Command;

/// 8 rounds, each the sum of 0..100000 plus one for each multiple of three.
const SUM: &str = "39999866672";

fn run(extra: &[&str]) -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/memory/growth.bt");
    let o = Command::new(env!("CARGO_BIN_EXE_bt")).arg("run").args(extra).arg(file).output().unwrap();
    assert!(o.status.success(), "{extra:?}: {o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn big_lists_grown_over_and_over_in_rewind_blocks_keep_every_value_at_every_level() {
    for level in ["-O0", "-O1", "-O2", "-O3"] {
        assert_eq!(run(&[level]), SUM, "{level}");
    }
    // The interpreter has no pages to give back, and must agree.
    assert_eq!(run(&["--interpret"]), SUM, "--interpret");
}
