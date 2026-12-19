//! `bt test`: finds `test_` functions, runs each in its own process, and says which failed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn bt(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bt")).arg("test").args(args).current_dir(root()).env("NO_COLOR", "1").output().unwrap()
}

/// The output with the times cut off, and `/` for the path separator, so it can be compared.
fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).replace('\\', "/");
    text.lines().map(|l| if l.ends_with(" ms)") || l.ends_with(" s)") { l.rsplit_once(" (").map_or(l, |x| x.0).trim_end() } else { l }).collect::<Vec<_>>().join("\n")
}

#[test]
fn three_pass_two_fail_and_the_failures_name_their_line() {
    let o = bt(&["tests/testrun/sample.bt"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        plain(&o.stdout),
        "tests/testrun/sample.bt\n  ok      test_add\n  ok      test_text\n  ok      test_prints!\n  FAILED  test_wrong_sum\n          sample.bt:21: two plus two\n  FAILED  test_crash\n          sample.bt:25: division by zero\n5 tests: 3 passed, 2 failed"
    );
}

#[test]
fn a_filter_and_a_list_pick_tests_and_a_folder_is_searched() {
    let o = bt(&["tests/testrun/sample.bt", "--filter", "wrong"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(plain(&o.stdout).ends_with("1 test: 0 passed, 1 failed"), "{}", plain(&o.stdout));
    let o = bt(&["--list", "tests/testrun/sample.bt"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(plain(&o.stdout).lines().count(), 5);
    // Two files in different folders; the file with no test, which prints, is never run.
    let o = bt(&["tests/testrun/folder"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        plain(&o.stdout),
        "tests/testrun/folder/inner/two.bt\n  ok      test_two\n  ok      test_three\ntests/testrun/folder/one_test.bt\n  ok      test_one\n3 tests: 3 passed, 0 failed"
    );
}

#[test]
fn a_file_with_tests_still_runs_as_a_program() {
    let o = Command::new(env!("CARGO_BIN_EXE_bt")).args(["run", "tests/testrun/sample.bt"]).current_dir(root()).output().unwrap();
    assert!(o.status.success() && o.stdout.is_empty() && o.stderr.is_empty());
}

#[test]
fn nothing_to_run_and_a_wrong_test_are_failures() {
    let dir = std::env::temp_dir().join(format!("bt-testrun-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (none, takes, mistake) = (dir.join("none.bt"), dir.join("takes.bt"), dir.join("mistake.bt"));
    std::fs::write(&none, "x := 1\n").unwrap();
    std::fs::write(&takes, "fn test_a(n: int) {\n    assert(n == 1)\n}\n").unwrap();
    std::fs::write(&mistake, "fn test_a() {\n    assert(1 + )\n}\n").unwrap();
    let o = bt(&[none.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no tests found"));
    let o = bt(&[takes.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("the test 'test_a' must take no arguments and return nothing"), "{}", String::from_utf8_lossy(&o.stderr));
    // A file that does not compile is reported, and the other files still run.
    let o = bt(&[mistake.to_str().unwrap(), "tests/testrun/folder/one_test.bt"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(plain(&o.stdout).contains("ok      test_one") && plain(&o.stdout).contains("1 file(s) did not compile"));
    assert!(String::from_utf8_lossy(&o.stderr).contains("error"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_repository_suite_passes() {
    let o = bt(&["tests/suite"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(plain(&o.stdout).ends_with("4 tests: 4 passed, 0 failed"));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-testrun-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_test_counts_only_when_it_ran_to_its_end() {
    let dir = scratch("end");
    let (top, inside, user) = (dir.join("top.bt"), dir.join("inside.bt"), dir.join("user.bt"));
    // `exit! 0` before the tests, and inside one: both stop the program with code 0, which is not a pass.
    std::fs::write(&top, "fn test_a() {\n    assert(true)\n}\nexit! 0\n").unwrap();
    std::fs::write(&inside, "fn test_a!() {\n    exit! 0\n}\n").unwrap();
    // The same with 42, the number a test would most likely use, and another that is not 0.
    let (top42, inside42) = (dir.join("top42.bt"), dir.join("inside42.bt"));
    std::fs::write(&top42, "fn test_a() {\n    assert(true)\n}\nexit! 42\n").unwrap();
    std::fs::write(&inside42, "fn test_a!() {\n    exit! 42\n}\n").unwrap();
    // The file's own variable may have the name bt test would pick.
    std::fs::write(&user, "bt_test_name := \"mine\"\nfn test_a() {\n    assert(true)\n}\n").unwrap();
    for file in [&top, &inside, &top42, &inside42] {
        let o = bt(&[file.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(1), "{}", plain(&o.stdout));
        assert!(plain(&o.stdout).contains("the program ended with exit! before the test finished"), "{}", plain(&o.stdout));
    }
    let o = bt(&[user.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}{}", plain(&o.stdout), String::from_utf8_lossy(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_finds_every_way_to_write_a_test_and_does_not_go_round() {
    let dir = scratch("find");
    // Two spaces after `fn`, which the language allows; and a word in a comment, which is not a test.
    std::fs::write(dir.join("wide.bt"), "fn  test_wide() {\n    assert(false, \"wide\")\n}\n").unwrap();
    std::fs::write(dir.join("comment.bt"), "// fn test_nothing is only a comment\nx := 1\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&dir, dir.join("again")).unwrap();
    let o = bt(&[dir.to_str().unwrap()]);
    let said = plain(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{said}");
    assert_eq!(said.matches("FAILED  test_wide").count(), 1, "{said}");
    assert!(!said.contains("comment.bt"), "{said}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn listing_a_file_that_cannot_be_read_is_a_failure() {
    let o = bt(&["--list", "tests/testrun/missing.bt"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("cannot read"));
}

#[test]
fn a_folder_runs_what_is_in_it_and_says_what_it_could_not_read() {
    let (dir, outside) = (scratch("inside"), scratch("outside"));
    std::fs::write(dir.join("fine.bt"), "fn test_fine() {\n    assert(true)\n}\n").unwrap();
    // A test that is somewhere else and only linked to, and a file that is not text.
    std::fs::write(outside.join("elsewhere.bt"), "fn test_elsewhere() {\n    assert(true)\n}\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("elsewhere.bt"), dir.join("linked.bt")).unwrap();
    std::fs::write(dir.join("binary.bt"), [0xff, 0xfe, 0x00]).unwrap();
    let o = bt(&[dir.to_str().unwrap()]);
    let said = plain(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{said}");
    assert!(said.contains("ok      test_fine") && !said.contains("test_elsewhere"), "{said}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("binary.bt"), "{}", String::from_utf8_lossy(&o.stderr));
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&outside).unwrap();
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_is_reported_and_the_rest_still_runs() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("locked");
    std::fs::write(dir.join("fine.bt"), "fn test_fine() {\n    assert(true)\n}\n").unwrap();
    let locked = dir.join("sub");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let o = bt(&[dir.to_str().unwrap()]);
    let listable = std::fs::read_dir(&locked).is_ok(); // true when the tests run as root
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let said = plain(&o.stdout);
    assert!(said.contains("ok      test_fine"), "{said}");
    if !listable {
        assert_eq!(o.status.code(), Some(1), "{said}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("sub"), "{}", String::from_utf8_lossy(&o.stderr));
    }
}
