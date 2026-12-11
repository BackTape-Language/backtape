# Design: Python calls BackTape (`bt build --python`)

Status: approved by the author on 2026-12-11. Nothing is built.

## Why

Calling a fast language from Python is quick when the types match and tedious when they do not: glue
code, a build system, headers, a compiler on each system. The aim is one command and one file, with
fast calls.

```
// fast.bt
export fn total(xs: [float]) -> float {
    sum xs
}
```

```
bt build fast.bt --python                  # writes the module for this system
bt build fast.bt --python --target T       # or for another system, from here
```

```python
import array, fast
fast.total(array.array("d", [1.0, 2.0]))   # a NumPy float64 array works the same way
```

Building needs no C compiler, no Python headers and no packaging tool.

**Success means:** the module imports on all five targets; a call costs less than the same call
through `ctypes`; a numeric array is read without being copied; no error that BackTape detects kills
the Python process (the low-level `peek`, `poke` and `extern` still can). The README states only
measured numbers.

## Approaches

1. **A real extension module (chosen by the author).** Fastest calls, one file, errors become
   exceptions. `bt` must learn to write shared libraries.
2. **A shared library with a generated `ctypes` wrapper.** Less work and older Pythons, but every
   call pays `ctypes` overhead, and it needs the same shared-library writers and runtime changes.

## What the user sees

- `export fn` marks what Python can call. Everything else stays private. v2 modules use the same word.
  Other builds ignore it. `--python` on a file with no `export fn` is an error.
- **Python version:** CPython 3.11 or newer, one file per system (the stable `abi3` ABI). Free-threaded
  builds are not supported yet: they need a different module entry point (`abi3t`, Python 3.15).
- **File:** `fast.abi3.so` on macOS and Linux, `fast.pyd` on Windows. CI checks these against
  `importlib.machinery.EXTENSION_SUFFIXES` on each system.
- **Names:** the file name is the module name. It must be a Python identifier and not a built-in
  module such as `math` or `sys`. `save!` is `save` in Python. Two names that collide, or a Python
  keyword, stop the build.
- **Top-level code** runs once, at import. A crash there raises `ImportError`. `args!()` is empty.

## Values

| BackTape | Python in | Python out |
|---|---|---|
| `int` | `int` that fits 64 bits, else `OverflowError` | `int` |
| `float` | `float` or `int` | `float` |
| `bool` | `bool` | `bool` |
| `str` | `str`, copied as UTF-8 | `str` |
| `[int]`, `[float]` | list (copied), or an array buffer (not copied) | list (copied) |
| `[bool]`, `[str]` | list (copied) | list (copied) |
| no result | | `None` |

- Anything else raises `TypeError`. Records, maps and nested lists are not in the first version, and
  an `export fn` that uses them does not build.
- **Array buffers** must be one-dimensional, contiguous, and exactly `int64` or `float64`
  (`array.array`, NumPy). A BackTape list is `[depth, length, capacity, data]`, so a list header
  points straight at the caller's memory. No layout change is needed.
- **Writing:** if a function writes to a list parameter, the caller's array changes. That is also how
  to return a large result without copying: pass an `out` array. Plain Python lists are copies, so
  writes to them are not seen. A function that writes needs a writable array.
- `push` on a borrowed list moves it into BackTape memory. The caller's array does not grow, and later
  writes no longer reach it.

## Behaviour

**Memory.** Each call is a rewind block. What it allocated is freed when it returns, after the result
has been converted. Chunks are reused by the next call. `bytes()` is never freed by the runtime, so an
exported function that reaches it does not build.

**Crashes.** A bad index, a division by zero or deep recursion raises `RuntimeError` with the usual
text (`fast.bt:3: index 3 is out of bounds (length 3)`). `exit!` raises `SystemExit`.

**Threads.** Runtime state is one global block, so a module runs **one BackTape call at a time**. The
GIL is released while it runs, so other Python threads keep working, but they do not run BackTape code
from the same module in parallel. A running call cannot be interrupted with Ctrl+C.

**`each`** still uses all cores, except that a body which can recurse runs on the calling thread,
because the stack guard does not cover worker threads. `gpu each` runs on the CPU in a module.

**Output.** `print!` writes to file descriptor 1 and is flushed at the end of every call. It does not go
through `sys.stdout`, so redirecting `sys.stdout` does not capture it.

## How it is built

1. **Floats in `extern`.** Today `extern` passes only whole numbers. `PyFloat_AsDouble` and
   `PyFloat_FromDouble` need doubles. Windows picks float registers by argument position. This also
   lets decompiled programs call `strtod`.
2. **Glue in BackTape**, a runtime file like `prelude.bt`, included only in module builds. `PyInit_*`
   fills `PyModuleDef` and the method table in zeroed memory at run time, so the file holds no
   absolute pointers and needs no relocations for them. Methods use `METH_FASTCALL`. Types are
   checked in generated code, one small wrapper per export.
3. **Escape point.** A short fixed routine in each back end saves the stack pointer and the
   callee-saved registers, then calls the function. In a module, `__fail`, `__die`, `exit!` and the
   stack guard record the message and jump back there instead of ending the process. All rewind
   depths above the starting one are then cleared. No `setjmp`.
4. **Own stack.** The routine also switches to one stack that the module owns, of the same size as a
   program's. Python threads have much smaller stacks, and this keeps the existing guard correct. Only
   BackTape code runs on it; Python is never called from it.
5. **Lock.** One `PyThread` lock per module, held from argument conversion to result conversion. A
   thread never waits for it while holding the GIL: try without waiting, else release the GIL, wait,
   and take the GIL back. A call from the thread that already holds it raises `RuntimeError`.
6. **Crash inside `each`.** A worker that fails ends its own thread without allocating or printing.
   After joining, the caller finds the unfinished slice and runs it again itself, which raises the
   error normally. This is safe because `each` bodies cannot have effects.
7. **Linux threads.** Programs create workers with a raw `clone` that gives them no thread-local
   storage, and a signal delivered to one would crash Python. Modules use `pthread_create`.
8. **Linking to Python.** No path to a Python library is written into the file. macOS uses flat
   lookup, Linux resolves from the running process, Windows imports from `python3.dll`.
9. **Writers.** Code is already position independent (`adrp`/`adr`, `rip`-relative).
   - Mach-O: a signed bundle with the exported `PyInit_*`.
   - PE: a DLL with an export table.
   - ELF: the largest piece. A shared object with a dynamic section, symbol and string tables, a hash
     table and its few relocations. Today's writer makes static programs only.

Embedded source stays on by default, so `bt decompile fast.abi3.so` returns it; `--strip` removes it.

## Order of work

Each step ends with a passing test.

1. Floats in `extern`.
2. `export fn`, glue and the Mach-O bundle on arm64: whole numbers and floats.
3. Escape point, own stack, lock.
4. Strings, lists, array buffers, `each`.
5. Intel macOS, then Linux, then Windows.
6. Benchmarks, README, release.

## Tests, on all five CI machines

- Import and call every type, and each rejected type.
- A crash raises with `file.bt:line`, inside and outside `each`, and the next call still works.
- Deep recursion raises instead of crashing.
- Two Python threads calling at once.
- Arrays read and written in place, with `array.array`, so CI needs no NumPy.
- Windows saved registers: Python state survives many calls.
- Benchmark: per-call cost against `ctypes`, and a loop over 10 million floats.

## Risks

- The ELF shared-object writer is the largest piece of new work.
- Switching stacks on Windows is untried here. CI has to prove it before Windows is announced.

## Not in the first version

Records, maps, nested lists, keyword and default arguments, `.pyi` stubs, wheels and PyPI,
free-threaded Python, calling Python from BackTape.

## Left to the builder

The glue's internal names, how the checker finds written parameters, and the exact stack size on each
system.
