//! `bt shader --spirv`: the SPIR-V a Vulkan helper would run, as a listing. With the SPIRV-Tools programs
//! on the PATH the listing is also assembled and checked by `spirv-val`; without them those parts are skipped.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

#[path = "../src/kernel.rs"]
#[allow(dead_code)]
mod kernel;
use kernel::{Bin, Kernel, Op};

const BT: &str = env!("CARGO_BIN_EXE_bt");

fn scratch(name: &str) -> PathBuf {
    // `create_dir` fails when the path already exists, so the test only ever writes into a folder it made.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("bt-vulkan-{}-{nanos}-{name}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

fn shader(dir: &std::path::Path, text: &str) -> Output {
    std::fs::write(dir.join("g.bt"), text).unwrap();
    Command::new(BT).current_dir(dir).args(["shader", "--spirv", "g.bt"]).output().unwrap()
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok()
}

/// One loop for every kind of thing a kernel can do.
const EVERY_KIND: &str = "\
xs := [3, -1, 7, 100]
k := 4
m := 9
a := gpu each x in xs -> x + k - m * 2
b := gpu each x in xs -> x / 3 + x % 5
c := gpu each x in xs -> (x & k) | (x ^ m)
d := gpu each x in xs -> (x << 2) + (x >> 1)
e := gpu each x in xs -> if x > 1 and x < 50 or x == -1 { x } else { -x }
f := gpu each x in xs -> if not (x != 3) { ~x } else { abs(x) }
g := gpu each x in xs -> min(x, k) + max(x, m)
h := gpu each i in 0..16 -> i * i + k
j := gpu each x in xs -> if x >= 3 { x } else { if x <= 0 { 0 } else { 1 } }
";

#[test]
fn the_listing_has_the_shape_of_a_compute_shader() {
    let dir = scratch("shape");
    let o = shader(&dir, "xs := [1, 2, 3]\nk := 4\ny := gpu each x in xs -> x * k + 1\nprint! y\n");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = String::from_utf8_lossy(&o.stdout);
    for want in ["// g.bt:3", "OpCapability Int64", "OpEntryPoint GLCompute", "OpExecutionMode", "LocalSize 64 1 1", "OpArrayLength", "OpIMul", "OpIAdd", "OpStore", "OpReturn"] {
        assert!(text.contains(want), "no '{want}' in:\n{text}");
    }
}

#[test]
fn a_loop_the_gpu_cannot_do_says_why_and_the_rest_are_listed() {
    let dir = scratch("refused");
    let o = shader(&dir, "xs := [1, 2, 3]\nfs := [1.5]\na := gpu each x in xs -> x + 1\nb := gpu each f in fs -> f * 2.0\nc := gpu each x in xs -> x / x\n");
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("// g.bt:3\nOpCapability"), "{text}");
    assert!(text.contains("g.bt:4: this loop runs on the CPU, because"), "{text}");
    assert!(text.contains("g.bt:5: this loop runs on the CPU, because a division by anything but a constant"), "{text}");
}

#[test]
fn every_kind_of_kernel_assembles_and_passes_the_validator() {
    if !have("spirv-as") || !have("spirv-val") {
        eprintln!("spirv-as and spirv-val are not installed: skipped");
        return;
    }
    let dir = scratch("valid");
    let o = shader(&dir, EVERY_KIND);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    let mut checked = 0;
    for (i, part) in text.split("// ").filter(|p| !p.trim().is_empty()).enumerate() {
        let (head, body) = part.split_once('\n').unwrap();
        assert!(!head.contains("CPU"), "{head}");
        let (asm, bin) = (dir.join(format!("k{i}.spvasm")), dir.join(format!("k{i}.spv")));
        std::fs::write(&asm, body).unwrap();
        let made = Command::new("spirv-as").args(["--target-env", "vulkan1.1"]).arg(&asm).arg("-o").arg(&bin).output().unwrap();
        assert!(made.status.success(), "{head}: {}\n{body}", String::from_utf8_lossy(&made.stderr));
        let valid = Command::new("spirv-val").args(["--target-env", "vulkan1.1"]).arg(&bin).output().unwrap();
        assert!(valid.status.success(), "{head}: {}\n{body}", String::from_utf8_lossy(&valid.stderr));
        checked += 1;
    }
    assert_eq!(checked, 9);
}

// The helper, `bt-feature-vulkan`: the same kernel run on a GPU and by a plain evaluator must agree.

const HELPER: &str = env!("CARGO_BIN_EXE_bt-feature-vulkan");

/// True when a GPU with 64-bit integers can be used here. A machine without one skips these tests, unless
/// `BT_REQUIRE_VULKAN` is set (the CI job that installs a software Vulkan driver sets it).
fn gpu() -> bool {
    let up = Command::new(HELPER).arg("probe").output().is_ok_and(|o| o.status.success());
    if !up {
        assert!(std::env::var_os("BT_REQUIRE_VULKAN").is_none_or(|v| v.is_empty()), "BT_REQUIRE_VULKAN is set, but there is no usable Vulkan");
        eprintln!("no Vulkan with 64-bit integers here: skipped");
    }
    up
}

#[derive(Clone, Copy)]
enum V {
    I(i64),
    B(bool),
}

/// What a kernel means, one item at a time and without a GPU: the numbers wrap, as they do on both.
fn evaluate(k: &Kernel, item: i64, captured: &[i64]) -> i64 {
    let mut s: Vec<V> = Vec::new();
    let int = |v: Option<V>| match v {
        Some(V::I(i)) => i,
        _ => panic!("a number was needed"),
    };
    let truth = |v: Option<V>| match v {
        Some(V::B(b)) => b,
        _ => panic!("a truth value was needed"),
    };
    for op in &k.ops {
        match *op {
            Op::Item => s.push(V::I(item)),
            Op::Captured(i) => s.push(V::I(captured[i as usize])),
            Op::Const(c) => s.push(V::I(c)),
            Op::Neg => {
                let x = int(s.pop());
                s.push(V::I(x.wrapping_neg()))
            }
            Op::BitNot => {
                let x = int(s.pop());
                s.push(V::I(!x))
            }
            Op::Abs => {
                let x = int(s.pop());
                s.push(V::I(x.wrapping_abs()))
            }
            Op::Not => {
                let x = truth(s.pop());
                s.push(V::B(!x))
            }
            Op::Select => {
                let (no, yes, cond) = (int(s.pop()), int(s.pop()), truth(s.pop()));
                s.push(V::I(if cond { yes } else { no }))
            }
            Op::Min | Op::Max => {
                let (b, a) = (int(s.pop()), int(s.pop()));
                s.push(V::I(if *op == Op::Min { a.min(b) } else { a.max(b) }))
            }
            Op::Bin(op) => {
                let (y, x) = (s.pop().unwrap(), s.pop().unwrap());
                s.push(match (op, x, y) {
                    (Bin::And, V::B(a), V::B(b)) => V::B(a && b),
                    (Bin::Or, V::B(a), V::B(b)) => V::B(a || b),
                    (op, V::I(a), V::I(b)) => match op {
                        Bin::Add => V::I(a.wrapping_add(b)),
                        Bin::Sub => V::I(a.wrapping_sub(b)),
                        Bin::Mul => V::I(a.wrapping_mul(b)),
                        Bin::Div => V::I(a.wrapping_div(b)),
                        Bin::Rem => V::I(a.wrapping_rem(b)),
                        Bin::BitAnd => V::I(a & b),
                        Bin::BitOr => V::I(a | b),
                        Bin::BitXor => V::I(a ^ b),
                        Bin::Shl => V::I(a << b),
                        Bin::Shr => V::I(a >> b),
                        Bin::Eq => V::B(a == b),
                        Bin::Ne => V::B(a != b),
                        Bin::Lt => V::B(a < b),
                        Bin::Le => V::B(a <= b),
                        Bin::Gt => V::B(a > b),
                        Bin::Ge => V::B(a >= b),
                        Bin::And | Bin::Or => panic!("and/or need truth values"),
                    },
                    _ => panic!("mixed values"),
                });
            }
        }
    }
    int(s.pop())
}

/// Runs `kernel` on the GPU for `n` items and returns what it sent back.
fn on_gpu(k: &Kernel, n: u64, input: &[i64], captured: &[i64]) -> Vec<i64> {
    let bytes = k.encode();
    let mut request = (bytes.len() as u32).to_le_bytes().to_vec();
    request.extend(&bytes);
    request.extend(n.to_le_bytes());
    request.extend((input.len() as u64).to_le_bytes());
    request.extend(captured.iter().chain(input).flat_map(|v| v.to_le_bytes()));
    let mut child = Command::new(HELPER).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&request).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.stdout.first(), Some(&0), "status {:?}: {}", out.stdout.first(), String::from_utf8_lossy(&out.stderr));
    out.stdout[1..].chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap())).collect()
}

#[test]
fn the_gpu_and_the_evaluator_give_the_same_numbers_for_every_kind_of_kernel() {
    if !gpu() {
        return;
    }
    let input: Vec<i64> = vec![0, 1, -1, 2, 3, 7, -9, 100, 4_000_000_000, -4_000_000_000, i64::MAX, i64::MIN + 1, 1 << 40];
    let captured = [4, -9];
    for text in [
        "item cap:0 add cap:1 sub",
        "item int:3 mul item int:3 div add item int:5 rem sub",
        "item cap:0 bitand item cap:1 bitxor bitor bitnot neg",
        "item int:2 shl item int:1 shr add",
        "item int:1 gt item int:50 lt and item int:-1 eq or item item neg select",
        "item int:3 ne not item bitnot item abs select",
        "item cap:0 min item cap:1 max add",
        "item int:3 ge item item int:0 le int:1 int:2 select select",
        "item int:9223372036854775807 mul int:-9223372036854775808 sub",
    ] {
        let k = Kernel::from_text(text, 2, true).unwrap();
        let want: Vec<i64> = input.iter().map(|&x| evaluate(&k, x, &captured)).collect();
        assert_eq!(on_gpu(&k, input.len() as u64, &input, &captured), want, "kernel: {text}");
    }
}

#[test]
fn a_range_counts_up_from_its_start_and_a_large_run_is_complete() {
    if !gpu() {
        return;
    }
    let k = Kernel::from_text("item item mul cap:0 add", 1, false).unwrap();
    let n = 100_000u64;
    let got = on_gpu(&k, n, &[-50_000], &[7]);
    let want: Vec<i64> = (0..n as i64).map(|i| (i - 50_000) * (i - 50_000) + 7).collect();
    assert_eq!(got, want);
}

#[test]
fn a_request_the_helper_cannot_take_is_answered_with_a_status_and_not_a_crash() {
    let mut child = Command::new(HELPER).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"\x04\0\0\0nope").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.stdout, [2]);
}

// A compiled Linux program that has a `gpu each` starts the helper, and does the loop itself when that fails.

#[cfg(target_os = "linux")]
#[test]
fn a_compiled_program_uses_the_helper_and_does_the_loop_itself_when_it_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("program");
    let source = "k := 3\nxs := range(0, 200000)\na := gpu each x in xs -> x * x + k\nprint! a[0]\nprint! a[199999]\nb := gpu each i in 0..100000 -> i * 2 - k\nprint! b[99999]\n";
    std::fs::write(dir.join("g.bt"), source).unwrap();
    let built = Command::new(BT).current_dir(&dir).args(["build", "g.bt", "-o", "g"]).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let want = "3\n39999600004\n199995\n";

    let run = |helper: Option<&str>| {
        let mut c = Command::new(dir.join("g"));
        c.current_dir(&dir).env("HOME", dir.join("nohome"));
        if let Some(h) = helper {
            c.env("BT_VULKAN_HELPER", h);
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };

    // The real helper, behind a script that leaves a line each time it is started.
    let trace = dir.join("trace");
    let script = dir.join("wrap.sh");
    std::fs::write(&script, format!("#!/bin/sh\necho ran >> '{}'\nexec '{}' \"$@\"\n", trace.display(), HELPER)).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let got = run(Some(script.to_str().unwrap()));
    assert_eq!(got, want);
    let started = std::fs::read_to_string(&trace).map_or(0, |t| t.lines().count());
    if gpu() {
        assert_eq!(started, 2, "each of the two loops should start the helper once");
    }

    // A helper that exits at once, one that is not there, and no helper named at all: the same answers.
    assert_eq!(run(Some("/bin/false")), want);
    assert_eq!(run(Some("/nonexistent/helper")), want);
    assert_eq!(run(None), want);
}

#[test]
fn the_helper_says_its_name_and_version_for_the_installer() {
    let out = Command::new(HELPER).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("bt-feature-vulkan {}", env!("CARGO_PKG_VERSION")));
}
