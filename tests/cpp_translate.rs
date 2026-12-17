//! The C and C++ translator: what it refuses, and what it translates compared with what `clang`
//! builds from the same source. Skipped without `clang`, unless `BT_REQUIRE_CLANG` is set.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FEATURE: &str = env!("CARGO_BIN_EXE_bt-feature-cpp");

fn clang() -> bool {
    let there = Command::new("clang").arg("--version").output().is_ok();
    assert!(there || std::env::var_os("BT_REQUIRE_CLANG").is_none(), "clang is required and missing");
    if !there {
        eprintln!("skipped: no clang");
    }
    there
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bt-cpp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn translate(dir: &Path, file: &Path) -> Output {
    Command::new(FEATURE).args(["translate", "--out"]).arg(dir.join("out")).arg(file).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn translations_print_what_clang_builds_print() {
    if !clang() {
        return;
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cpp_programs");
    let mut programs: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "c" || e == "cpp"))
        .collect();
    let compare = Path::new(env!("CARGO_MANIFEST_DIR")).join("benches/compare");
    // Windows has no `getline`, and its `long` is too narrow for what the benchmarks count.
    if cfg!(windows) {
        programs.retain(|p| p.file_stem().is_none_or(|s| s != "reading"));
    } else {
        programs.extend(["fib", "mandel", "collatz", "sieve", "strings", "words", "lines"].map(|n| compare.join(format!("{n}.c"))));
    }
    programs.sort();
    let mut wrong = Vec::new();
    for file in &programs {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let dir = scratch(&format!("run-{name}"));
        // What the programs that read files read: a carriage return, an empty line, no last newline.
        let data = "alpha\r\nbeta\n\ngamma data\nthe last one";
        std::fs::write(dir.join("data.txt"), data).unwrap();
        std::fs::write(dir.join("big.txt"), data.repeat(3)).unwrap();
        let o = translate(&dir, file);
        if !o.status.success() {
            wrong.push(format!("{name}: {}{}", text(&o.stdout), text(&o.stderr)));
            continue;
        }
        let exe = dir.join(format!("native{}", std::env::consts::EXE_SUFFIX));
        let c = file.extension().is_some_and(|e| e == "c");
        // `-ftrapv`: signed overflow stops here as it does in the translation.
        let mut build = Command::new(if c { "clang" } else { "clang++" });
        build.args([if c { "-std=c17" } else { "-std=c++17" }, "-D_DEFAULT_SOURCE", "-O1", "-ftrapv", "-w", "-o"]).arg(&exe).arg(file);
        if cfg!(windows) {
            build.arg("-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH");
        }
        if cfg!(target_os = "linux") {
            build.arg("-lm");
        }
        let built = build.output().unwrap();
        assert!(built.status.success(), "{name}: {}", text(&built.stderr));
        let want = Command::new(&exe).current_dir(&dir).output().unwrap();
        let got = Command::new(env!("CARGO_BIN_EXE_bt")).arg("run").arg(dir.join("out").join(format!("{name}.bt"))).current_dir(&dir).output().unwrap();
        // Windows programs write `\r\n` for `\n`.
        if text(&want.stdout).replace("\r\n", "\n") != text(&got.stdout) || want.status.success() != got.status.success() {
            wrong.push(format!(
                "{name}: clang's ({}) printed\n{}\nthe translation ({}) printed\n{}\n{}",
                want.status,
                text(&want.stdout),
                got.status,
                text(&got.stdout),
                text(&got.stderr)
            ));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(wrong.is_empty(), "{} of {} differ:\n{}", wrong.len(), programs.len(), wrong.join("\n\n"));
}

/// Each source, the words the refusal must hold, and the line it is on.
const REFUSED: [(&str, &str, &str, u32); 17] = [
    ("cpp", "int main() {\n    try { return 1; } catch (...) { return 2; }\n}\n", "exceptions", 2),
    ("cpp", "struct A {\n    virtual void f() {}\n};\nint main() { return 0; }\n", "virtual", 2),
    ("cpp", "struct A {};\nstruct B : A {};\nint main() { return 0; }\n", "inherits", 2),
    ("c", "union U { int a; float b; };\nint main(void) { return 0; }\n", "union", 1),
    ("c", "int main(void) {\nagain:\n    goto again;\n}\n", "goto", 2),
    ("cpp", "int main() {\n    int *p = new int(3);\n    return *p;\n}\n", "new and delete", 2),
    ("cpp", "#include <thread>\nint main() {\n    std::thread t([] {});\n    t.join();\n}\n", "thread", 3),
    ("c", "#include <stdlib.h>\nstruct N { int a; };\nint main(void) {\n    struct N *p = malloc(sizeof(struct N));\n    return 0;\n}\n", "memory managed by hand", 4),
    ("c", "int main(void) {\n    int a = 1;\n    int *p = &a;\n    return *p;\n}\n", "address", 3),
    ("c", "int main(void) {\n    int a[3] = {0};\n    int *p = a + 1;\n    return *p;\n}\n", "pointers", 3),
    ("c", "int main(void) {\n    float f = 1.5f;\n    return (int)f;\n}\n", "float", 2),
    // Where a copy, or starting the file again, would print something else than C does.
    ("c", "#include <stdio.h>\nint main(void) {\n    FILE *f = fopen(\"a\", \"r\");\n    char *line = NULL;\n    size_t cap = 0;\n    while (getline(&line, &cap, f) > 0) break;\n    while (getline(&line, &cap, f) > 0) {}\n    return 0;\n}\n", "a second time", 7),
    ("c", "#include <stdio.h>\nint main(void) {\n    FILE *f = fopen(\"a\", \"r\");\n    char *line = NULL;\n    size_t cap = 0;\n    for (int i = 0; i < 2; i++)\n        while (getline(&line, &cap, f) > 0) {}\n    return 0;\n}\n", "a second time", 7),
    ("c", "#include <string.h>\nint main(void) {\n    char w[8];\n    strcpy(w, \"ab\");\n    const char *p = w;\n    strcpy(w, \"cd\");\n    return p[0];\n}\n", "pointer into a char array", 5),
    ("c", "#include <string.h>\nint main(void) {\n    char w[8];\n    strcpy(w, \"ab\");\n    const char *p = \"\";\n    p = w;\n    strcpy(w, \"cd\");\n    return p[0];\n}\n", "pointer into a char array", 6),
    ("c", "#include <string.h>\nstatic char w[8];\nstatic const char *get(void) {\n    strcpy(w, \"ab\");\n    return w;\n}\nint main(void) { return get()[0]; }\n", "pointer into a char array", 5),
    ("c", "#include <string.h>\nint main(void) {\n    char w[8];\n    strcpy(w, \"ab\");\n    for (const char *p = w; *p; p++)\n        w[1] = 0;\n    return 0;\n}\n", "the loop changes", 5),
];

#[test]
fn what_is_outside_the_subset_is_refused_by_name_with_its_line() {
    if !clang() {
        return;
    }
    let mut wrong = Vec::new();
    for (i, (extension, source, words, line)) in REFUSED.iter().enumerate() {
        // MSVC's C library has no `getline`.
        if cfg!(windows) && source.contains("getline") {
            continue;
        }
        let dir = scratch(&format!("refused-{i}"));
        let file = dir.join(format!("a.{extension}"));
        std::fs::write(&file, source).unwrap();
        let o = translate(&dir, &file);
        let out = text(&o.stdout);
        let found = out.contains(words) && out.contains(&format!("\"line\":{line},"));
        if o.status.code() != Some(1) || !found || dir.join("out/a.bt").exists() {
            wrong.push(format!("{source}wanted '{words}' on line {line}, got {} {out}{}", o.status, text(&o.stderr)));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_header_is_translated_for_what_it_defines() {
    if !clang() {
        return;
    }
    let dir = scratch("header");
    std::fs::write(dir.join("m.h"), "#pragma once\ninline int twice(int x) { return x * 2; }\n").unwrap();
    let o = translate(&dir, &dir.join("m.h"));
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    std::fs::write(dir.join("out/use.bt"), "import \"m\"\nprint! m.twice(21)\n").unwrap();
    let got = Command::new(env!("CARGO_BIN_EXE_bt")).arg("run").arg(dir.join("out/use.bt")).output().unwrap();
    assert_eq!(text(&got.stdout), "42\n", "{}", text(&got.stderr));

    std::fs::write(dir.join("n.h"), "int missing(int);\n").unwrap();
    let o = translate(&dir, &dir.join("n.h"));
    assert!(text(&o.stdout).contains("translate the matching .c or .cpp"), "{}", text(&o.stdout));
    std::fs::remove_dir_all(&dir).unwrap();
}
