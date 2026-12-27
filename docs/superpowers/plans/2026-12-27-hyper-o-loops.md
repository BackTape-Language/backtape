# Hyper-O, plan 1: the flag, the feature and faster loops

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `bt feature add hypo` and `bt build --hypo 1 FILE` work from download to `bt verify`, and part 1 makes loops over lists faster.

**Architecture:** Hyper-O is a Cargo feature, `hypo`. The normal `bt` knows the flag and hands the command to `bt-feature-hypo`, a second `bt` built with that feature. The new passes work on the existing IR and run after everything `-O3` does.

**Tech Stack:** Rust 1.89, no dependencies. Python 3 for the fuzzer and benchmarks.

**Spec:** `docs/superpowers/specs/2026-12-27-hyper-o-design.md`

**What this plan leaves out.** Hyper-O is too much for one plan. This one covers items 1 and 2 of part 1 and everything around them. Later plans, each starting with a measurement: (2) the rest of part 1: recursion into loops, many equal forms, instruction order and registers; (3) part 2, learn from a run; (4) part 3, search.

## Global Constraints

- Same output, same stop message, same line, at every level and with every combination of parts.
- No fused multiply-add. No instructions that only the building computer has.
- Zero dependencies. Ideas from `Reference/`, never code.
- Every limit counts steps, never time. The same build twice gives the same bytes.
- Builds without `--hypo` produce the same bytes as before.
- arm64 and x64 behave the same; six CI jobs pass; added checks take about a minute.
- `hypo` is the name in messages; `hypero` is accepted. Branches off `main`, never pushed to `main`.
- No attribution lines, private names, emails or home paths in anything committed.

## Review Focus

1. A list that grows inside the loop (`push`, directly or in a called function): its length and data move, so nothing may be taken out of that loop. (Task 4)
2. A loop that stops half way: everything it printed and stored before the bad index must still have happened. (Task 4)
3. A loop that runs zero times over an empty list: taking its loads out must not read bad memory or stop the program. (Task 4)
4. A counter near the largest `int`, or a step that is zero or negative. (Tasks 4 and 5)
5. `--hypo 1&2` without quotes, and a file that happens to be called `1`. (Task 1)

## Files

| File | Responsibility |
|---|---|
| `src/hypo.rs` (new) | The choice of parts: reading it, showing it, storing it in a built file |
| `src/hypo_loops.rs` (new, only with the feature) | The loop passes |
| `src/opt.rs` | Holds the chosen parts beside the level; calls the passes last |
| `src/main.rs`, `src/feature.rs`, `src/setup.rs`, `src/qol.rs` | Flag, hand-over, names, completions |
| `src/inspect.rs`, `src/verify.rs` | Show the parts; rebuild with them |
| `tests/hypo.rs` (new) | Everything Hyper-O, from the command line |

---

### Task 1: Choose the parts, and remember them in the file

**Files:** Create `src/hypo.rs`, `tests/hypo.rs`. Modify `Cargo.toml`, `src/main.rs`, `src/opt.rs`, `src/inspect.rs`, `src/verify.rs`.

**Interfaces — produces:**
- `hypo::Parts(pub u8)`: bit 0 is part 1, bit 1 part 2, bit 2 part 3. `Parts::NONE`, `Parts::READY` (what this version has; `Parts(1)` in this plan), `fn has(self, part: u8) -> bool`, `Display` as `1+3`.
- `hypo::parse(text: &str) -> Result<Parts, String>`
- `hypo::record(parts: Parts) -> Vec<u8>` and `hypo::recorded(file: &[u8]) -> Parts`
- `opt::set_hypo(Parts)`, `opt::hypo() -> Parts`, next to `set_level` and `level`.

- [ ] **Step 1: Unit tests in `src/hypo.rs`**

```rust
#[test]
fn parts_are_read_in_any_order() {
    for (text, bits) in [("1", 1), ("2", 2), ("3", 4), ("1+2", 3), ("2+1", 3), ("1&3", 5), ("1 & 3", 5), ("3+2+1", 7), ("1+1", 1)] {
        assert_eq!(parse_any(text).unwrap().0, bits, "{text}");
    }
    for text in ["", "0", "4", "12", "1+", "+", "ALL?", "a.bt"] {
        assert!(parse_any(text).is_err(), "{text}");
    }
}
#[test]
fn all_means_what_this_version_has() {
    assert_eq!(parse("all").unwrap(), Parts::READY);
    assert_eq!(parse("2").unwrap_err(), "this version of Hyper-O does not have part 2 yet; it has 1");
}
#[test]
fn a_record_is_found_again_and_damage_is_not_a_choice() {
    let mut file = b"code".to_vec();
    file.extend(record(Parts(1)));
    assert_eq!(recorded(&file), Parts(1));
    *file.last_mut().unwrap() = 0xFF;
    assert_eq!(recorded(&file), Parts::NONE);
}
```

`parse_any(&str)` reads the syntax only; `parse` also refuses parts that are not in `READY`.

- [ ] **Step 2: Run** `cargo test --release --bin bt hypo::`. Expected: does not compile, `parse_any` not found.

- [ ] **Step 3: Implement `src/hypo.rs`.** The record is the mark `\0\xB7BACKTAPE\x05\0` followed by one byte. It is added to `module.data` **before** the `btb::embed` marker, and for a `.btb` to `module.data` before `btb::encode`. The marker itself is unchanged, because an older `bt` refuses a level above 3. `recorded` decodes a `.btb` first and looks in its module's data.

- [ ] **Step 4: Command-line tests in `tests/hypo.rs`**, for the build without the feature:

```rust
#[test]
fn a_missing_choice_or_file_is_explained() {
    // args, what the message has to contain
    // ["build", "--hypo"]                -> "--hypo needs a choice: 1, 2, 3, 1+2 ... or all"
    // ["build", "--hypo", "p.bt"]        -> the same
    // ["build", "--hypo", "1"]           -> "put quotes around \"1&2\", or write 1+2"
    // ["build", "--hypo", "1", "-O2", F] -> "--hypo starts from -O3 and cannot be combined with -O2"
}
#[test]
fn without_the_feature_it_says_how_to_get_it() {
    // ["build", "--hypo", "1", F] and "--hypero" -> "run `bt feature add hypo`", exit code not 0, no output file
}
```

- [ ] **Step 5: Run** `cargo test --release --test hypo`. Expected: FAIL, "unknown option --hypo".

- [ ] **Step 6: Implement.** `hypo = []` in `[features]`. `build` in `src/main.rs` takes `--hypo` and `--hypero` with a value, sets level 3 and `opt::set_hypo`. An explicit `-O` flag in the same command is an error, whichever comes first. Without the Cargo feature it ends with the install message.

- [ ] **Step 7: Tests that need the feature**, marked `#[cfg(feature = "hypo")]`:

```rust
#[test]
fn a_build_says_its_parts_and_verifies() {
    // for flags in [[], ["--strip"], ["--btb"], ["--lib"], ["--python"], ["--target", "wasm"]]
    // build --hypo 1 twice: the bytes are equal
    // bt inspect: contains "optimisation: -O3, Hyper-O 1"
    // bt verify FILE [SOURCE when stripped]: exit code 0
}
#[test]
fn a_build_without_the_flag_has_no_record() {
    // bt inspect of an -O3 build contains "optimisation: -O3\n"
}
```

- [ ] **Step 8: Run** `cargo test --release --features hypo --test hypo`. Expected: FAIL, inspect shows no parts.

- [ ] **Step 9: Implement** in `src/inspect.rs` and `src/verify.rs`. `verify` sets both the level and the parts. A `bt` without the feature answers `CannotVerify("built with Hyper-O: run `bt feature add hypo`")`.

- [ ] **Step 10: Run** both test commands above, then `cargo test --release`. Expected: PASS. Commit: "Add the --hypo flag and record the parts in a build".

### Task 2: Install it as a feature, and hand the build over

**Files:** Modify `src/feature.rs`, `src/setup.rs`, `src/main.rs`, `src/qol.rs`, `.github/workflows/release.yml`, `.github/workflows/smoke.yml`, `.github/workflows/ci.yml`. Test `tests/feature.rs`, `tests/hypo.rs`.

**Interfaces — consumes:** `hypo::recorded`. **Produces:**
- `feature::HYPO: &str = "hypo"`; `feature::canonical(name: &str) -> &str` (`hypero` becomes `hypo`); `feature::hypo_built_in() -> bool`
- in `src/main.rs`: `fn hands_over_to(command: &str, rest: &[String]) -> Option<&'static str>`, which replaces `wants_windows_arm`, and `fn own_name() -> &'static str`, which replaces the `is_arm_copy` test in `--version`.

- [ ] **Step 1: Tests.** In `tests/feature.rs`: `feature add hypo` and `feature add hypero` both install `bt-feature-hypo`; `feature list` shows one line for it. In `tests/hypo.rs`:

```rust
#[test]
fn the_normal_bt_hands_the_build_over() {
    // A stand-in bt-feature-hypo that prints its arguments, installed under BT_HOME.
    // build --hypo 1 F                        -> the stand-in ran, with the same arguments; its exit code is ours
    // build --hypo 1 --target windows-arm64 F -> the hypo stand-in ran, not the windows-arm64 one
    // verify FILE, where FILE has a record    -> the stand-in ran
    // build -O3 F                             -> it did not run
}
```

- [ ] **Step 2: Run** `cargo test --release --test feature --test hypo`. Expected: FAIL, "there is no feature 'hypo'".

- [ ] **Step 3: Implement.** Hyper-O wins over windows-arm64 when both apply, because the hypo copy has both. A copy never hands over again. Update the usage texts, `--help`, the completions table and the `setup toolchain` text.

- [ ] **Step 4: Release.** `release.yml` builds with `--features hypo,windows-arm64 --bin bt --target-dir target/hypo` on all six targets and packs `bt-feature-hypo-TARGET` like the windows-arm64 copy. `smoke.yml` installs it, builds with `--hypo 1`, runs the program and verifies it. `ci.yml`, on `ubuntu-latest` and `macos-latest`: `cargo test --release --features hypo --test hypo`. The step after it that uses `target/release/bt` must still get the normal one, so this step uses `--target-dir target/hypo`.

- [ ] **Step 5: Run** the tests from step 2 and `actionlint` on the three files. Expected: PASS, no findings. The release job itself is first proven by the next nightly. Commit: "Install Hyper-O with bt feature add hypo".

### Task 3: Check every program with every combination

**Files:** Modify `tests/hypo.rs`, `tests/fuzz.py`, `benches/compare/run.py`.

- [ ] **Step 1:** In `tests/hypo.rs`, `every_program_prints_the_same_with_every_choice`: each program in `tests/programs` with a recorded output, and each in `examples/`, built with every combination `Parts::READY` allows, natively and as `.btb`. Standard output, error text and exit code must equal the `-O0` build's.
- [ ] **Step 2:** In `tests/fuzz.py`, when `BT_HYPO=1`, the level loop also builds with `--hypo all`.
- [ ] **Step 3:** In `run.py`, `--hypo` adds a column built with `--hypo all`; `--levels` includes it when `BT_HYPO=1`.
- [ ] **Step 4: Run** `cargo test --release --features hypo --test hypo`, then `BT_HYPO=1 python3 tests/fuzz.py 0 60` with a hypo build of `bt`. Expected: PASS, because no pass exists yet. Prove that the test can fail: change one `Add` to `Sub` in a scratch pass, see it fail, and take it out. Commit: "Check Hyper-O builds against -O0".

**Tasks 1 to 3 are the first pull request.**

### Task 4: List loads and range checks out of loops

**Files:** Create `src/hypo_loops.rs`. Modify `src/opt.rs`, and `src/opt3.rs` (make `dominators`, `dominates` and `natural_loops` `pub(crate)`).

**Interfaces — produces:** `hypo_loops::run(m: &mut Module)`, called at the end of `optimize` when part 1 is chosen; inside it `fn guard_loops(m: &Module, f: &mut Func)`.

**What is there now.** The inner loop of `sieve` is 12 instructions. On every trip it loads the list's length, compares, and loads the list's data address:

```
top: n = constant; if j >= n leave
     len = load list+8;  if !(j <u len) stop
     data = load list+24; store data+j; j += i; jump top
```

**What it becomes.** A test in front of the loop picks one of two copies. The fast copy has no range check and no loads of the list's header. The slow copy is the loop as it is today, so a program that stops does so at the same trip with the same message.

**When a loop qualifies (all of these):**
1. It is an innermost loop with one header, and the header's test is `j < limit` or `j <= limit`, where `limit` is not written in the loop.
2. `j` is written once in the loop, as `j + step`. `step` is not written in the loop. That write runs on every trip that comes back to the header.
3. The loop has no call of any kind, except in blocks that end in `Trap`.
4. The check to remove is `ULt(j, len)`, with `len = Load(list, 8, 8)`, a list that is not written in the loop, and a failing side that ends in `Trap`. The check comes before `j` is written.
5. Every store in the loop is an element store: its address is `Load(l, 24, 8)` plus an index that a check of the same `l` has just passed. A list's elements never share memory with any list's header, so such a store cannot change a length or a data address. Any other store, such as one through a raw pointer, means the loop does not qualify.

**The test in front**, on values known before the loop: `j >= 0`, `step >= 0`, `limit <= len` (`limit < len` for `<=`), for every list whose check goes. If the increment had an overflow check, that check stays. The loads for the test are done only when the header's test would let the first trip run, so a loop that runs zero times does nothing new.

- [ ] **Step 1: Behaviour tests in `tests/hypo.rs`**, `loops_stop_where_they_did`. Each program prints inside or after the loop and is compared with `-O0` on output, error text and exit code:

| Program | Point |
|---|---|
| `while j < n { xs[j] = j  j += 3 }`, `n` equal to, one below and one above the length | the edge |
| the same, `n` far above, printing the list from a second run up to the stop | stores before the stop still happen |
| start at `-1`; step `0` with a `break`; step `-1` | fall back to the slow copy |
| `n = 9223372036854775807`, step `2^62` | the overflow stop stays |
| empty list with `n = 0` | nothing is read |
| `push` in the loop; `push` in a function it calls | not changed |
| two lists of different lengths, and the same list twice | each check on its own |
| `j` used after the loop | same value from both copies |

- [ ] **Step 2: Unit tests in `src/hypo_loops.rs`** on hand-made functions: `a_checked_store_loop_gets_a_fast_copy` (one loop left with no `ULt` and no load at offset 8 or 24); `a_store_through_a_raw_address_changes_nothing`; `a_call_changes_nothing`; `a_step_that_changes_changes_nothing`.

- [ ] **Step 3: Run** `cargo test --release --features hypo`. Expected: `a_checked_store_loop_gets_a_fast_copy` FAILS; the behaviour tests pass already, as they guard the change.

- [ ] **Step 4: Implement `guard_loops`.** Copy the loop as `opt3::copy_loop` does. Limits: a loop of at most 200 instructions, and at most 2,000 added to one function.

- [ ] **Step 5: Run** the tests, `BT_HYPO=1 python3 tests/fuzz.py 0 300`, and `python3 benches/compare/run.py --hypo` on a quiet computer. Record the cycles in the commit and pull request. **If `sieve` saves less than 5%, stop and report before Task 5.**

- [ ] **Step 6: Commit:** "Take range checks out of loops in Hyper-O". **Second pull request.**

### Task 5: A tighter loop shape, and unrolling with a run-time count

**Files:** Modify `src/hypo_loops.rs`. Test there and in `tests/hypo.rs`.

**Interfaces — produces:** `fn rotate(f: &mut Func)`, `fn hold_constants(f: &mut Func)`, `fn unroll_fast(f: &mut Func)`, run in the order `guard_loops`, `unroll_fast`, `rotate`, `hold_constants`.

- `rotate`: the header's test is also put at the end of the loop, so each trip has one jump instead of two.
- `hold_constants`: a constant that needs more than one instruction to build is put in a register in front of the loop. It must run after the last `tidy`, because `propagate` would put the constant straight back. At most two for each loop, because each one takes a register.
- `unroll_fast`: only fast copies from Task 4, four trips at a time while `j <= limit - 4 * step`, then the ordinary fast copy for the rest. The test in front also needs `step <= 2^60` and `limit >= -2^62`, so that neither side can overflow.

- [ ] **Step 1: Tests.** `any_number_of_trips_gives_the_same`: 0 to 9 trips, and steps 1, 2, 3 and 7, compared with `-O0`. The largest-`int` rows of Task 4 run again. Unit tests: after `rotate` the loop has one jump for each trip; `hold_constants` leaves `C(7)` alone and moves `C(20000000)`.
- [ ] **Step 2: Run.** Expected: the unit tests FAIL, function not found.
- [ ] **Step 3: Implement one function at a time**, measuring after each. One that gains under 3% on every benchmark is taken out again and noted in the pull request.
- [ ] **Step 4: Run** everything from Task 4 step 5, and the full `cargo test --release`. Expected: PASS. **Goal: `sieve` 15% below `-O3`**; no benchmark more than 3% slower.
- [ ] **Step 5: Changelog and README**: what `--hypo 1` is, how to install it, and the measured numbers. In the same pass, add that the Linux Vulkan helper needs glibc 2.34 or newer. Commit: "Unroll and tighten loops in Hyper-O". **Third pull request.**

## After this plan

`fib`, `mandel` and `collatz` have no list checks, so this plan is not expected to move them much. Plan 2 is for them, and starts by measuring what each of its three items could gain.
