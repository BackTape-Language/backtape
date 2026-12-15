//! Builds for WebAssembly, runs the result under Node, and decompiles it again.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn tests() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-wasm-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("{program}: {e}"))
}

fn ok(output: Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr);
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{} {out}{err}", output.status);
    out
}

fn node() -> bool {
    let found = Command::new("node").arg("--version").output().is_ok_and(|o| o.status.success());
    assert!(found || std::env::var_os("BT_REQUIRE_NODE").is_none(), "no Node");
    found
}

fn script(dir: &Path, name: &str, module: &str) -> Output {
    let script = tests().join("wasm").join(name).display().to_string();
    run(dir, "node", &["--no-warnings", &script, module])
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The ids of a module's sections.
fn sections(module: &[u8]) -> Vec<u8> {
    let (mut at, mut ids) = (8, Vec::new());
    while at < module.len() {
        ids.push(module[at]);
        at += 1;
        let (mut size, mut shift) = (0, 0);
        loop {
            let b = module[at];
            at += 1;
            size |= usize::from(b & 0x7F) << shift;
            shift += 7;
            if b < 0x80 {
                break;
            }
        }
        at += size;
    }
    ids
}

#[test]
fn programs_print_the_same_and_come_back() {
    if !node() {
        return;
    }
    let dir = scratch("programs");
    let programs = tests().join("programs");
    // Read where they are: some of them read files beside them.
    for name in ["hello", "tour", "features", "stress", "maps", "generics", "escape", "consts", "types", "closures", "options", "enums", "tuples", "more", "missing"] {
        let file = programs.join(format!("{name}.bt")).display().to_string();
        let expected = read(programs.join(format!("{name}.out")));
        let module = dir.join("p.wasm").display().to_string();
        let back = dir.join("back.bt").display().to_string();
        let again = dir.join("again.wasm").display().to_string();

        ok(run(&programs, BT, &["build", &file, "--target", "wasm", "-o", &module]));
        // Only libraries need exception handling: a program declares no tag (section 13).
        assert!(!sections(&std::fs::read(&module).unwrap()).contains(&13), "{name}");
        assert_eq!(ok(script(&programs, "run.mjs", &module)), expected, "{name}");
        assert_eq!(ok(run(&dir, BT, &["decompile", &module])), read(programs.join(format!("{name}.bt"))), "{name}");

        ok(run(&programs, BT, &["build", &file, "--target", "wasm", "--strip", "-o", &module]));
        ok(run(&dir, BT, &["decompile", &module, "-o", &back]));
        ok(run(&dir, BT, &["build", &back, "--target", "wasm", "-o", &again]));
        assert_eq!(ok(script(&programs, "run.mjs", &again)), expected, "{name}: translated back");
    }

    let crash = programs.join("crash.bt").display().to_string();
    let module = dir.join("p.wasm").display().to_string();
    ok(run(&dir, BT, &["build", &crash, "--target", "wasm", "-o", &module]));
    let out = script(&dir, "run.mjs", &module);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("crash.bt:4: index 3 is out of bounds (length 3)"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_library_answers_a_javascript_host_and_comes_back() {
    if !node() {
        return;
    }
    let dir = scratch("library");
    std::fs::copy(tests().join("library/demo.bt"), dir.join("demo.bt")).unwrap();
    let call = |module: &str| assert_eq!(ok(script(&dir, "call.mjs", module)).lines().last(), Some("ok"), "{module}");

    ok(run(&dir, BT, &["build", "demo.bt", "--lib", "--target", "wasm"]));
    call("demo.wasm");
    assert!(read(dir.join("demo.h")).contains("void *demo_alloc(int64_t bytes);"));
    assert!(!std::fs::read(dir.join("demo.wasm")).unwrap().windows(14).any(|w| w == b"SECRET-COMMENT"));

    std::fs::create_dir(dir.join("back")).unwrap();
    ok(run(&dir, BT, &["decompile", "demo.wasm", "-o", "back/demo.bt"]));
    ok(run(&dir, BT, &["build", "back/demo.bt", "--lib", "--target", "wasm"]));
    call("back/demo.wasm");
    // The translation's header promises not to write the same arrays.
    assert_eq!(read(dir.join("back/demo.h")).matches("const ").count(), read(dir.join("demo.h")).matches("const ").count());

    ok(run(&dir, BT, &["build", "demo.bt", "--lib", "--mirror", "--target", "wasm", "-o", "exact.wasm"]));
    assert_eq!(ok(run(&dir, BT, &["decompile", "exact.wasm"])), read(dir.join("demo.bt")));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_webassembly_cannot_do_is_said() {
    let dir = scratch("refusals");
    std::fs::write(dir.join("c.bt"), "extern \"libc\" \"puts\" fn puts(s: int) -> int\nputs(0)\n").unwrap();
    std::fs::write(dir.join("memory.bt"), "export fn memory() -> int { 1 }\n").unwrap();
    std::fs::write(dir.join("other.wasm"), b"\0asm\x01\0\0\0").unwrap();
    for (args, message) in [
        (&["build", "c.bt", "--target", "wasm"][..], "WebAssembly has no C libraries"),
        (&["build", "memory.bt", "--lib", "--target", "wasm"], "WebAssembly already uses"),
        (&["build", "memory.bt", "--python", "--target", "wasm"], "Python modules are not built for wasm"),
        (&["decompile", "other.wasm"], "only WebAssembly that bt built"),
    ] {
        let out = run(&dir, BT, args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(message), "{args:?}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
