//! `bt shader --spirv`: the SPIR-V a Vulkan helper would run, as a listing. With the SPIRV-Tools programs
//! on the PATH the listing is also assembled and checked by `spirv-val`; without them those parts are skipped.

use std::path::PathBuf;
use std::process::{Command, Output};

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
