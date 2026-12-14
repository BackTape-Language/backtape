# `bt build --python` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `bt build fast.bt --python` writes a CPython extension module for any of the five targets, from any machine.

**Architecture:** `export fn` marks the boundary. `src/python.rs` generates per-export wrappers as BackTape source, parsed as runtime code next to a fixed glue file `src/pyglue.bt` that calls the CPython stable ABI through `extern`. The back ends add one escape routine, and each object writer gains a shared-library form.

**Tech Stack:** Rust (no dependencies), BackTape runtime, CPython `abi3`.

**Spec:** `docs/superpowers/specs/2026-12-11-python-extension-design.md`

## Global Constraints

- Zero Rust dependencies. Building a module needs no C compiler, Python headers or packaging tool.
- CPython 3.11 or newer, `abi3` only. Only call functions that are in the stable ABI.
- File names: `NAME.abi3.so` (macOS, Linux), `NAME.pyd` (Windows).
- Import no data symbols from Python. Get `True`, `False`, `RuntimeError`, `SystemExit`, `TypeError`, `bool`, `str`, `float` with `PyImport_ImportModule("builtins")` and `PyObject_GetAttrString` at import.
- A C `int` result fills half a register: sign-extend it (`v << 32 >> 32`) every time.
- No path to a Python library is written into a module.
- Ordinary programs must build exactly as before. `cargo test --release` and `python3 -I tests/fuzz.py 0 60` pass at the end of every task.
- Work on branch `python-module`. Commit per task with the repository's identity and the `Co-Authored-By` line. **Ask the author before the first push and before any release.**

## Review Focus

1. Two BackTape modules imported into one process: both work (Windows must be able to move a DLL). Task 7, test `two_modules`.
2. One array passed as two parameters, or as input and `out`: works, and writes are visible. Task 4, test `aliased`.
3. Empty list and empty array (the buffer address may be null): works. Task 4, test `empty`.
4. A bad element halfway through a list, or a wrong argument count: `TypeError`, and the next call still works. Task 4, test `recovers`.
5. Text with non-ASCII characters and a `\0` in it: comes back unchanged. Task 4, test `text`.

## File Structure

| File | Responsibility |
|---|---|
| `src/python.rs` (new) | module name rules, output file name, export list, wrapper source, written-parameter analysis |
| `src/pyglue.bt` (new) | module init, value conversion, lock, error state |
| `src/protect.rs` (new) | the escape routine for arm64 and x86-64, as `impl` blocks of the two assemblers |
| `src/macho.rs`, `src/elf.rs`, `src/pe.rs` | each gains `write_library` |
| `src/prelude.bt` | variants of failure, exit, threads and `gpu each` for modules |
| `tests/python.rs`, `tests/python/{fast.bt,other.bt,check.py}` (new) | build the modules and run them in Python |

---

### Task 1: Floats in `extern`

**Files:** `src/ast.rs`, `src/parse.rs`, `src/check.rs`, `src/ir.rs`, `src/arm64.rs`, `src/x64.rs`, `src/btb.rs`, `src/decompile.rs`; test `tests/cli.rs`.

**Interfaces — produces:** `ast::Extern { .., params: usize, float_params: u32, returns: bool, float_ret: bool }`; `ir::Import { lib, symbol, float_params: u32, float_ret: bool }`. Bit `i` of `float_params` means parameter `i` is `float`.

- [ ] **Step 1: Failing test.** Add `extern_floats_reach_c`, run on macOS and Windows (`lib` is `libSystem` / `msvcrt`, symbol `_pow`/`pow`, `_ldexp`/`ldexp`, `_strtod`/`strtod`):

```
extern "libSystem" "_pow" fn c_pow(x: float, y: float) -> float
extern "libSystem" "_ldexp" fn c_ldexp(x: float, n: int) -> float
extern "libSystem" "_strtod" fn c_strtod(text: int, end: int) -> float
print! c_pow(2.0, 10.0), c_ldexp(1.5, 3), c_strtod(addr("2.5") + 16, 0)
```
Expected output: `1024.0 12.0 2.5`. `c_ldexp` covers mixed positions: Windows puts argument 2 in the second integer register, System V in the first.

- [ ] **Step 2:** `cargo test --release extern_floats_reach_c` → FAIL (checker wants `int`).
- [ ] **Step 3:** Parser records which types are `float`; checker expects and returns `Ty::Float` accordingly.
- [ ] **Step 4:** `Inst::CallExt` in both back ends moves float arguments into `d0..` / `xmm0..` and reads a float result from `d0`/`xmm0`. arm64 and System V count integer and float registers separately; Windows uses the argument position. System V sets `al` to the number of vector registers used.
- [ ] **Step 5:** `.btb` stores a float import's symbol as `symbol\tMASK:RET`, and a whole-number one as before, so old files still load. `decompile.rs` prints the float types.
- [ ] **Step 6:** Tests pass. Commit `Pass floats through extern`.

### Task 2: `export fn` and a first module (macOS arm64)

**Files:** create `src/python.rs`, `src/pyglue.bt`, `tests/python.rs`, `tests/python/fast.bt`, `tests/python/check.py`; modify `src/ast.rs`, `src/parse.rs`, `src/ir.rs`, `src/native.rs`, `src/lower.rs`, `src/compile.rs`, `src/arm64.rs`, `src/macho.rs`, `src/main.rs`, `src/prelude.bt`.

**Interfaces — produces:**
- `ast::Func.exported: bool` (`export` joins `KEYWORDS`; other builds ignore it).
- `ir::Module.exports: Vec<(String, usize)>` (C symbol, function); `native::Code.starts: Vec<usize>`.
- `compile::compile_module(source: &str, file: &Path, target: Target, name: &str) -> Result<ir::Module, Error>`.
- `python::module_name(input: &Path) -> Result<String, String>`; `python::file_name(name: &str, target: Target) -> String`.
- `python::Export { name, py_name: String, params: Vec<Ty>, ret: Ty, writes: u32 }`; `python::glue(name: &str, exports: &[Export]) -> String`.
- `macho::write_library(code: &mut Code, module: &Module, arm: bool, fixup: fn(&mut Code, &Layout)) -> Vec<u8>`.
- CLI: `bt build FILE --python [--target T] [-o PATH]`; default output is `file_name(..)` beside the input.

- [ ] **Step 1: Failing test.** `tests/python.rs` builds `fast.bt` with `--python` and runs `check.py GROUP` with `BT_PYTHON` (default `python3`, `python` on Windows), cwd the build folder. It skips when no Python ≥ 3.11 is found, unless `BT_REQUIRE_PYTHON` is set, which makes that a failure.

```
// fast.bt
export fn add(a: int, b: int) -> int { a + b }
export fn half(x: float) -> float { x / 2.0 }
export fn flip(x: bool) -> bool { not x }
export fn quiet!() { print! "from BackTape" }
fn hidden() -> int { 1 }
```
```python
# check.py basics
assert fast.add(2, 3) == 5 and fast.half(5) == 2.5 and fast.flip(True) is False
assert fast.quiet() is None and not hasattr(fast, "hidden")
for bad in (lambda: fast.add(1.5, 1), lambda: fast.add(1), lambda: fast.flip(1), lambda: fast.half("x")):
    raises(TypeError, bad)
raises(OverflowError, lambda: fast.add(2**64, 1))
```
Also assert: `--python` on a file with no `export fn` fails; `math.bt` fails (built-in name: `array builtins errno gc itertools marshal math sys time`); `save` plus `save!` fails; an export named `lambda` fails; `bt decompile` on the module returns the source.

- [ ] **Step 2:** `cargo test --release --test python` → FAIL (`unknown option --python`).
- [ ] **Step 3:** Parse `export fn`. Module builds parse `PRELUDE`, then `pyglue.bt` and `python::glue(..)` as runtime code, then the user's file. `Lowerer` starts from `PyInit_<name>` instead of `main`, and the back end emits no entry stub.
- [ ] **Step 4:** Replace the OS tag `macos-arm64` for module builds: add `exe` or `python` to every target's tags, and select the CPU `__gpu_each` stub for `python`.
- [ ] **Step 5:** Add builtins `__cast_str(int) -> str`, `__cast_ints(int) -> [int]`, `__cast_floats(int) -> [float]`, `__cast_bools(int) -> [bool]`, `__cast_strs(int) -> [str]` (identity, runtime code only, like `addr`), so generated wrappers type-check.
- [ ] **Step 6:** `pyglue.bt` externs use library `"python"` and C names without underscores. Init fills zeroed memory: `PyModuleDef` is 104 bytes (word 0 = 1; `m_name` at 40, `m_size` at 56 = -1, `m_methods` at 64); each `PyMethodDef` is 32 bytes (name, function from `__funcptr`, flags `0x80` = `METH_FASTCALL`, doc 0), ended by a zeroed one; then `PyModule_Create2(def, 3)`. Top-level code runs after it. `args!()` is empty because `argc` stays 0.
- [ ] **Step 7:** Wrapper `fn __py_wN(self: int, argv: int, nargs: int) -> int`, with `argv[i]` at `argv + 8*i`. Checks: count; `int` via `PyLong_AsLongLong` then `PyErr_Occurred`; `float` via `PyFloat_AsDouble` likewise; `bool` by identity with `True`/`False`. The result is a new reference. Each call is wrapped in `__enter`/`__leave`, so its allocations are freed. The module embeds its source unless `--strip`.
- [ ] **Step 8:** `write_library` for Mach-O: `filetype` 8, flags `0x84`, base 0, no `__PAGEZERO`, `LC_LOAD_DYLINKER` or `LC_MAIN`; an export trie in `LC_DYLD_INFO_ONLY` plus external defined symbols; library `python` binds with the flat-lookup ordinal (opcode `0x3E`, symbol `n_desc` `0xFE00`) and gets the `_` prefix; code signature with `execSegFlags` 0.
- [ ] **Step 9:** Test passes on this Mac. Commit `Build Python modules on macOS arm64`.

### Task 3: Errors become exceptions

**Files:** create `src/protect.rs`; modify `src/ir.rs`, `src/lower.rs`, `src/check.rs`, `src/arm64.rs`, `src/pyglue.bt`, `src/prelude.bt`, `src/python.rs`; test `tests/python/`.

**Interfaces — produces:**
- Runtime builtins `__protect(func: int, arg: int, stack_top: int, area: int) -> int` and `__escape(area: int)`. `__protect` calls `func(arg)`, on `stack_top` when it is not 0, and gives 0; it gives 1 if `__escape(area)` ran meanwhile. `__escape` does not return.
- IR `Inst::Protect(V, Op, Op, Op, Op)`, `Inst::Escape(Op)`; both count as calls.
- `area` is 32 words: stack pointer, resume address, then callee-saved registers (arm64 `x19`–`x29`, `d8`–`d15`; x86-64 `rbx rbp r12`–`r15`, plus `rsi rdi` on Windows). Word 31 is the low end of the stack being switched to.
- Module state at `__global(24576)`: lock, owner thread, stack low, stack top, error kind, error message, jobs, job count, then the 32-word main area, then the cached Python objects.

- [ ] **Step 1: Failing tests.**

```
export fn at(i: int) -> int { v := [1, 2, 3]
    v[i] }
export fn down(n: int) -> int { if n == 0 { 0 } else { 1 + down(n - 1) } }
export fn stop!() { exit! 3 }
```
```python
# check.py errors
e = raises(RuntimeError, lambda: fast.at(3)); assert "fast.bt:" in str(e) and "index 3 is out of bounds (length 3)" in str(e)
assert fast.at(1) == 2                                   # still usable
assert fast.down(100_000) == 100_000                     # on a Python thread too:
run_in_thread(lambda: fast.down(100_000))
assert "recursion is too deep" in str(raises(RuntimeError, lambda: fast.down(10**9)))
assert raises(SystemExit, fast.stop).code == 3
two_threads_call(lambda i: fast.down(1000 + i), 2000)    # every result right
# a subprocess with a piped stdout sees quiet!'s line, though it never exits through BackTape
assert output_of("import fast; fast.quiet()") == "from BackTape\n"
```
Also a second module whose top-level code divides by zero raises `ImportError`.

- [ ] **Step 2:** Tests fail (the process exits).
- [ ] **Step 3:** Implement the two instructions for arm64 in `protect.rs`.
- [ ] **Step 4:** In `os "python"` blocks, `__fail` stores `place + message` and kind `RuntimeError`, then escapes; `__rt_exit` stores kind `SystemExit` and the code. The current `__fail`, `__rt_exit` and `__stack_overflow` move to `os "exe"` where they differ. After an escape: `__leave` until the depth is the starting one.
- [ ] **Step 5:** Allocate one stack per module with `__os_alloc(stack_budget + 2 MB)` at import. While the body runs, the stack floor is `stack low + 1 MB`; otherwise 0. Run conversion and result building under `__protect` with `stack_top` 0, the body and the top-level code on the module stack.
- [ ] **Step 6:** Lock: `PyThread_allocate_lock` at import. Owner is this thread → `RuntimeError`. Else `PyThread_acquire_lock(lock, 0)`; if refused, `PyEval_SaveThread`, acquire with 1, `PyEval_RestoreThread`. Release the GIL around the body only. Flush output before returning.
- [ ] **Step 7:** Tests pass. Commit `Turn crashes in a module into exceptions`.

### Task 4: Text, lists, arrays and `each`

**Files:** `src/python.rs`, `src/pyglue.bt`, `src/prelude.bt`, `src/lower.rs`, `src/compile.rs`; test `tests/python/`.

**Interfaces — produces:**
- `python::written_params(prog: &Program, func: &str) -> u32`: bit `i` set unless every use of list parameter `i` is a read: index read, `for`/`each` source, `len sum min max contains join copy`, or an argument to a function whose matching bit is clear. Recursion starts clear and is repeated until nothing changes.
- `Lowerer` field `serial: HashSet<String>`: functions that can reach recursion. An `each` whose body calls one passes `i64::MAX` as its parallel minimum in module builds.

- [ ] **Step 1: Failing tests** for `str`, `[int]`, `[float]`, `[bool]`, `[str]`; arrays; the Review Focus cases `aliased`, `empty`, `recovers`, `text`; and `each`.

```
export fn total(xs: [float]) -> float { sum xs }
export fn doubled(xs: [int], out: [int]) { for i in 0..len(xs) { out[i] = xs[i] * 2 } }
export fn shout(s: str) -> str { upper(s) }
export fn squares(xs: [int]) -> [int] { each x in xs -> x * x }
export fn grown(xs: [int]) -> int { push(xs, 1)
    len(xs) }
export fn inverse(xs: [int]) -> [int] { each x in xs -> 100 / x }
fn down(n: int) -> int { if n == 0 { 0 } else { 1 + down(n - 1) } }
export fn deep(xs: [int]) -> [int] { each x in xs -> down(x) }
```
```python
a = array.array("q", [1, 2, 3]); out = array.array("q", [0, 0, 0])
fast.doubled(a, out); assert list(out) == [2, 4, 6]
fast.doubled(a, a);   assert list(a) == [2, 4, 6]                      # aliased
assert fast.total(array.array("d", [1.5, 2.0])) == 3.5 == fast.total([1.5, 2.0])
assert fast.total([]) == 0.0 == fast.total(array.array("d"))           # empty
raises(TypeError, lambda: fast.total(array.array("f", [1.0])))         # wrong item size
raises(TypeError, lambda: fast.total([1.0, "x", 2.0])); assert fast.total([1.0]) == 1.0
ro = memoryview(array.array("d", [1.0])).toreadonly()
assert fast.total(ro) == 1.0                                           # read-only is fine to read
raises(TypeError, lambda: fast.doubled([1], memoryview(a).toreadonly()))
plain = [0]; fast.doubled([1], plain); assert plain == [0]             # a list is a copy
assert fast.shout("é\0a") == "é\0A"
assert fast.grown(a) == 4 and len(a) == 3
assert fast.squares(list(range(100_000))) == [i * i for i in range(100_000)]
raises(RuntimeError, lambda: fast.inverse([1] * 100_000 + [0])); assert fast.inverse([1]) == [100]
raises(RuntimeError, lambda: fast.deep([10**9] * 8)); assert fast.deep([3]) == [3]
```

- [ ] **Step 2:** Tests fail to build (`export fn` types refused).
- [ ] **Step 3:** `str` in: `PyUnicode_AsUTF8AndSize` → `__str_from`. Out: `PyUnicode_FromStringAndSize`. Lists in: `PyList_Size`/`PyList_GetItem`, each item checked. Out: `PyList_New`/`PyList_SetItem`. Records, maps and nested lists are a build error naming the function.
- [ ] **Step 4:** Buffers: if not a `list` and the type is `[int]`/`[float]`, `PyObject_GetBuffer` with flags `0x3C` (`0x3D` when written). `Py_buffer` is 80 bytes: `buf` 0, `len` 16, `itemsize` 24, `ndim` 36, `format` 40. Require `ndim` 1, `itemsize` 8, format `q`/`l` or `d`. The list header is `[depth, len/8, len/8, buf]` in the call's arena. `PyBuffer_Release` on every path out.
- [ ] **Step 5:** `each` failure: a worker's job record grows to hold its thread identity, its 32-word area and a done flag. `__thread_entry` (module variant) runs its slices under `__protect`. `__fail` on a thread that is not the owner escapes to its job's area without allocating. After joining, the caller runs any unfinished job itself, which raises normally; if that succeeds, raise `RuntimeError("a worker thread failed")`. `__fail_index` must not format on a worker.
- [ ] **Step 6:** A module whose lowered functions include `__bytes` is a build error: `an exported function cannot use bytes(): nothing would free it`. Add a test.
- [ ] **Step 7:** Tests pass. Commit `Pass text, lists and arrays to modules`.

### Task 5: Intel macOS

**Files:** `src/protect.rs`, `src/x64.rs`, `src/macho.rs`, `tests/python.rs`.

- [ ] **Step 1:** Make `tests/python.rs` also build `--target macos-x64` and run it with `arch -x86_64 $BT_PYTHON` when that works.
- [ ] **Step 2:** It fails to build.
- [ ] **Step 3:** x86-64 `Protect`/`Escape` (System V), and `write_library` with `arm == false`.
- [ ] **Step 4:** All groups pass under both. Commit `Build Python modules for Intel Macs`.

### Task 6: Linux

**Files:** `src/elf.rs`, `src/prelude.bt`, `src/compile.rs`, `src/main.rs`, `.github/workflows/ci.yml`.

**Interfaces — produces:** `elf::write_library(code, module, arm, fixup) -> Vec<u8>`; OS tags `linux-exe` and `linux-python`.

- [ ] **Step 1:** In CI, add `actions/setup-python` (3.11 on Linux x64, newest elsewhere) to all five jobs, set `BT_REQUIRE_PYTHON=1`, and print `importlib.machinery.EXTENSION_SUFFIXES`. Ask the author, then push the branch and open a draft PR: Linux jobs FAIL.
- [ ] **Step 2:** Module builds spawn workers with `pthread_create`/`pthread_join` (symbols from the running process), 16 MB stacks as on macOS. The raw `clone` version stays for programs only.
- [ ] **Step 3:** `write_library`: `ET_DYN`; two `PT_LOAD`, `PT_DYNAMIC`, non-executable `PT_GNU_STACK`; `DT_HASH`, `DT_SYMTAB`, `DT_SYMENT`, `DT_STRTAB`, `DT_STRSZ`, `DT_RELA`, `DT_RELASZ`, `DT_RELAENT`, `DT_FLAGS` = `DF_BIND_NOW`; one `GLOB_DAT` relocation per import (6 on x86-64, 1025 on arm64); no `DT_NEEDED`.
- [ ] **Step 4:** Both Linux jobs pass. Commit `Build Python modules for Linux`.

### Task 7: Windows

**Files:** `src/pe.rs`, `src/protect.rs`, `tests/python/other.bt`, `tests/python.rs`.

**Interfaces — produces:** `pe::write_library(code, module, fixup) -> Vec<u8>`.

- [ ] **Step 1:** Add test `two_modules`: build `fast` and `other` (`export fn one() -> int { 1 }`), import both, call both. Add a loop of 10,000 mixed calls that checks Python's own values afterwards (saved registers). Windows job FAILs.
- [ ] **Step 2:** `write_library`: characteristics `0x2022`, `DllCharacteristics` `0x0160`, entry point 0, export directory with `PyInit_<name>`, library `python` → `python3.dll`, and a `.reloc` section holding one block of `ABSOLUTE` padding so the loader may move the DLL.
- [ ] **Step 3:** `Protect` on Windows saves and sets the thread block's stack fields while on the module stack, and restores them on return and escape: `gs:[0x08]` = stack top, `gs:[0x10]` and `gs:[0x1478]` = stack low.
- [ ] **Step 4:** All five jobs pass. Commit `Build Python modules for Windows`.

### Task 8: Measure and document

**Files:** `benches/python.py` (new), `README.md`, `docs/design.md`.

- [ ] **Step 1:** `benches/python.py` measures per-call cost of `add` against the same function through `ctypes` (a C library built with `cc -O2 -shared`), and `total` over 10 million floats against Python `sum`. Record the numbers.
- [ ] **Step 2:** If a call costs more than through `ctypes`, profile and fix before documenting (spec success criterion).
- [ ] **Step 3:** README section "Call it from Python": the example, the type table, one call at a time per module, writes to arrays are visible, output goes to file descriptor 1, Python 3.11+. Only measured numbers.
- [ ] **Step 4:** Commit `Document Python modules`. Ask the author about releasing.
