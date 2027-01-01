# BackTape v1 design

Written by Claude while the author was away. The author approved: the nine holes, "all of them in v1",
rewind arenas, code style 1 (cassette symbols), the platforms, BSD-3, the install channels, and
"build and release v1 by yourself". Everything else here is Claude's call.

## Shape

- One crate `backtape`, one binary `bt`, **zero dependencies** (small compiler, no supply chain).
- Own front end, own IR, own code generators, own object writers and linker. No clang, no LLVM.
- The runtime (strings, lists, arenas, printing, files, threads, GPU) is `src/prelude.bt`,
  written in BackTape. Dead functions are dropped, so binaries carry only what they use. The front end only reads
  the first line of each function (`parse::library`). The lowerer has a body parsed and checked when something calls it
  (`check::Reader`). A test compares that with parsing and checking the whole file, for every target.
- One semantics: the interpreter runs the same IR the native back ends compile.

```
.bt -> lex -> parse -> check -> lower -> IR -> optimize --> arm64 / x86-64 -> Mach-O / ELF / PE
                                                      \--> vm        (comptime, .btb, bt run --interpret)
                                                      \--> .btb, polyglot script
binary -> embedded source? that source : machine code translated instruction by instruction : refuse
```

## Language (style 1)

```
limit := $ 10 * 1000                    // $ = computed at compile time
total := [<                             // rewind block: its allocations are freed at >]
    nums    := read! "nums.txt", limit  // ! = touches the outside world
    squares := each n in nums -> n * n  // runs on all cores when it is big enough
    sum squares                         // last value is copied out
>]
print! total
```

- Types: `int` (64-bit), `float`, `bool`, `str`, `[T]`, records (`type P { x: int }`). Inferred locally.
- `:=` declare, `=` assign, `if/else`, `while`, `for x in a..b`, `for x in list`, `break`, `continue`,
  `return`, `fn name(a: int) -> int { ... }` (last expression returns), `"text {expr}"` interpolation.
- **Visible effects**: a function that does I/O is named with `!`, and only `!` functions (and the top
  level) may call one. Checked at compile time. `each` bodies cannot call `!`.
- **Rewind blocks** `[< ... >]` are expressions. Each nesting depth has its own arena. Storing a value
  into something that lives at a shallower depth copies it there automatically, so nothing dangles.
- **Comptime** `$ expr`: evaluated by the interpreter while compiling. May not use `!` except
  `$ read! "file"` (embeds a file).
- **Parallel** `each x in xs [where cond] -> expr`. Threads when the list is large and the body is pure
  and allocation-free. `gpu each` uses Metal on macOS and falls back to CPU elsewhere.
- **Crashes** print `file.bt:line: reason`, in the interpreter and in native binaries.
- Low level ("the back side", used by the prelude and by decompiled code): `peek*`, `poke*`,
  unsigned ops, `syscall`, `extern` imports, `match`.

## Targets

macos-arm64, macos-x64, linux-x64, linux-arm64, windows-x64. Any machine builds for all (`--target`).
macOS links libSystem (and signs ad hoc). Linux is static, raw syscalls. Windows imports kernel32.

## Where Claude swapped what the author described

- `--polyglot` carries small native binaries, not "a tiny VM": the binaries are only a few KB each, run
  at full speed, and need nothing installed.
- GPU runs on Metal (macOS) only. "WebGPU built in" is met in part: `bt shader` prints the WGSL of
  `gpu each` loops. Windows and Linux fall back to CPU. A full WebGPU runtime would dwarf the binary.

## Fast, measured

Benchmarks fib, sieve, float mandelbrot, string building and a parallel sum, against `clang -O2`
and Python (`benches/run.sh`). Also compile time and output size. The README claims only what was
measured.

## Round trip

- Default builds embed the compressed source. `bt decompile` returns it exactly, comments included.
- `--strip` removes it. Decompiling then lifts the machine code back to BackTape that behaves the same.
- The translation is one BackTape statement or so per instruction: registers are variables, jumps pick
  the next `match` arm. It behaves like the original; it is not the original source.
- Foreign binaries: always written; whatever has no exact form becomes a stop with a message, never
  a guess. On macOS, calls go to the real C library, from a list of functions that take and return
  whole numbers or pointers and never call back (`src/libc.rs`). Pointers in data are moved with the
  program. arm64 coverage is broad (`src/a64.rs`, fuzzed by `tests/fuzz_c.py`); x86-64 is narrow.
- A stripped `.btb` is printed from its IR instead, so the result is portable.
- `.btb` = BackTape Binary: portable, optimized IR plus optional source. `bt run x.btb` works anywhere.
- `--polyglot` = one script that is both `sh` and `cmd`, carrying native binaries for all targets and
  running the matching one. No VM needed. It unpacks to a cache folder, which antivirus may dislike.

## Release

- Under the GitHub organisation `BackTape-Language` (author's instruction), never the personal account.
  The author creates it (no API exists). `backtape` is taken by a user account.
- Repos: `BackTape-Language/backtape`, `BackTape-Language/homebrew-tap`, `BackTape-Language/scoop-bucket`.
- crates.io name `backtape` (free on 2026-12-10). Commits use the GitHub noreply address.
- Never publish `Vault/`, `.claude/`, `Reference/`, or anything with a home path or email in it.
- CI on GitHub Actions is how Linux and Windows get tested (no VM on this Mac). x86-64 macOS is
  tested locally through Rosetta.

## Build order

1. lexer, parser, checker, lowering, IR, VM  2. arm64, x86-64, Mach-O, ELF, PE, `.btb`
3. decompiler  4. threads, GPU, polyglot  5. installers, docs  6. playtest, fuzz  7. release, install

## Not in v1

Maps, closures, generics for user functions, a package manager, GPU outside macOS, Windows arm64. (Python modules, then modules, maps and generic functions, then generic types and closures came later; see below.)

## Modules, maps and generic functions (v2)

All three live in the front end and the runtime; the IR and the code generators did not change.

**Modules.** `import "path"` (a contextual word, so `import` is still a legal name). `bt` appends every
imported file to the source behind a `//bt:module path` line, and that one text is what is parsed,
embedded and decompiled. Line numbers are those of the whole text and are turned back into file and
line for messages. A module holds only definitions, so importing runs nothing. Its names get the
prefix `module.`; calls can never collide with `x.f(y)` method style because a module name cannot be
a variable. `export` in an imported module is ignored.

**Generic functions.** `fn f<T>(...)`. Types are inferred from the arguments; there is no
`f<int>(x)`. The checker makes one ordinary function per set of types, so nothing after it knows
about generics. Bodies are checked per copy (no trait bounds). Recursion that asks for ever deeper
types is refused at 16 lists or maps deep.

**Maps.** `{K: V}`, keys `int` or `str`. In `prelude.bt`: two lists (keys, values) in insertion order
and an open-addressing table of places, all in the map's arena. Values put into a map are copied to
its arena first, as for lists. A fixed hash, so order and timing do not change from run to run.
`remove` is O(n).

## Constants, generic types and closures (1.4)

Again front end and runtime only.

**`$` constants.** `main` builds each one once, before anything else, and keeps it in a word of zeroed
memory that functions read. (Up to 1.3.0 every function rebuilt the constants it named: the copies
were never freed at the top level, and building one inside a parallel `each` crashed.) Because the
value is now shared, writing through the constant's name is refused. A module may declare constants;
they are ordered by what they are made from, since files may import each other.

**Generic types.** `type Pair<A, B>`. One record type per set of types, made when first mentioned, so
nothing after the checker knows about generics. A literal takes its types from the place it goes to,
or else from its values. At most 16 levels deep and 1000 copies.

**Closures.** `fn(x: int) -> int { ... }`, type `fn(int) -> int`. A closure is
`[depth, code, copier, captured...]`. Captures are by value (a heap value is the same object).
The type says nothing about what was captured, so each closure carries the routine that copies it out
of a rewind block, made where the closure is written. Calls go through a pointer, which the
recursion analysis does not follow, so closure bodies always check the stack. A closure cannot call
`!` functions: the type would otherwise have to record it, and the rule "no `!`, no I/O" would break.
`each` treats a closure call as something that may write, and runs on one thread.

## Missing values, enums, tuples (1.5.0)

All three are records to everything after the checker, so printing, `$` constants, copying out of a
rewind block and translation needed no new IR.

**Enums** are `[depth, number, values...]`. The first variant of a type, when it holds nothing, is a
piece of the program's own data; so is `none`. `match` switches on the number. The checker refuses a
`match` that leaves a variant out.

**`T?`** is the enum `none`, `some(T)`, made by the compiler. A plain `T` becomes one where a `T?` is
wanted. There is no `try` or exception: `int(s)`, `float(s)`, `read!`, `xs[i]`, `m[k]` and `pop` are
the things that can fail on good code with bad input, and in a place that wants `T?` they give `none`.
The rule follows the place, not `??`, so `x: int? := int(s)` does not crash. `??` on one of these
branches straight to its right side without building anything.

**Tuples** are records named after their types. `a, b := v` reads the whole value first, so
`a, b = b, a` swaps.

**`filter` and `sort(xs, before)`** are runtime functions calling the closure through its pointer.
The sort is a merge sort, so equal items keep their order. **`{x:.2}`** writes the float's exact
value in decimal and rounds halves to even, as C's `printf` does.

**Printing and reading floats (2.2)** is exact. `print!` writes the fewest digits that read back as the same float, the
nearest of them, a tie going to the even digit: the same digits as Python and JavaScript. `float(s)` gives the float
nearest to the text. From 0.015625 to 1.0e15 the digits come from one 64-bit word: the part behind the point times
five, in units that double. Outside of that both use whole numbers of any size (`__big_...`), as Steele and White do.
On an Apple M5 a number takes about 0.04 microseconds to print, a small one such as 0.001 0.7, and one such as 1.0e300 4.

## C libraries (1.5.3)

`bt build FILE --lib` uses the three writers the Python modules use, with any number of exports and
what a C linker wants on top (`MH_DYLIB` with an install name; ELF section headers, soname and
needed libraries; a sorted PE export table). Exported functions are entered the way C calls them,
so the back ends take `float` parameters from floating-point registers.

The glue (`clib.bt` and a generated part) is BackTape, like the Python one: a lock, lazy start-up,
the library's own stack, errors caught and kept for each thread.

A library is not mirrored unless `--mirror` asks. It carries a table of its functions (name, where
the code starts, types), and `bt decompile` uses it to translate: the machine code becomes one
function holding the registers, memory and an emulation stack are `$ bytes` blocks, and each export
is an `export fn` that places its values as C would and runs the machine. Embedding the IR instead
would have mirrored it in all but name.

## WebAssembly (1.5.4)

`--target wasm` writes the IR straight out (`wasm.rs`): every value is an `i64`, a function with
several blocks is a loop around a `br_table`, and `os "wasm"` in the runtime talks WASI. Errors in a
library are exceptions (`try_table`), since WebAssembly has no other way to unwind. The engine's own
stack overflow cannot be caught from inside, so recursion depth is the host's.

Reading back (`unwasm.rs`) inverts exactly those shapes into IR and refuses any other module; the
IR writer of `.btb` does the rest. Addresses are written as a base global plus an offset, which is
what tells them from numbers.

## Whole numbers, maths, bytes, errors (1.6)

Six holes found by playing with 1.5.5 like a new user. Rule for all of them: no new IR operation;
each lives in the lowerer, the prelude or the glue, so the code generators, the interpreter, the
decompiler and the web build did not change.

**Overflow stops.** `arith()` in `lower.rs` checks every `+ - *` and unary minus with operations that
already exist: for `a + c` with a constant `c >= 0` the answer is fine when `a <= r`; for two unknowns
`0 <= (a ^ r) & (b ^ r)` is the sign test; a product is fine when `MulH(a, b) == Sar(r, 63)`. A failed
check goes through `require(..., "integer overflow")`, so it has the file and line like any crash.
Constants make most checks one compare. The cost measured between 0 and 20% on call-heavy
arithmetic (fib: 30 → 31 ms quiet, 96 → 116 ms on a loaded machine), nothing on memory-bound code. Three things turn it off, because they mean wrapping: `Cx.wrap` is set for the
prelude (hashes, random numbers), for decompiled and translated programs (the pragma at the top of
their text), and for `gpu each` loops that get a shader (a shader cannot stop, so the CPU copy must
agree with it). `wadd wsub wmul` are the explicit forms. `-9223372036854775808` is written as a minus
and the literal `9223372036854775808`, which the lexer accepts only after a minus. `int(1e30)` still
saturates: it is a conversion, not arithmetic, and breaking it would break every parser of numbers.

**Maths in BackTape.** `exp log sin cos tan atan asin acos atan2 pow ceil round` are prelude code, so
a WebAssembly build, an Intel build and a Mac give the same bits (a libm call would not exist on a
bare executable). Argument reduction for `sin cos tan` carries a quarter turn as three doubles with
exact products (`__two_prod_tail`), good to `|x| < 1e15`; `pow` takes a double-double logarithm for
non-integer exponents; whole exponents up to 32 are repeated squaring, which is exact for floats that
fit. `tests/math_accuracy.py` compares 400 random arguments per function with Python's `math`
and fails above 2 units in the last place, 3 for `tan`; the measured worst are the same. `exp`, `sin` and `cos` keep what their
largest part loses by rounding, and the angle functions share `__angle`: one of nine known angles plus a small rest. `**` is `power()` in the parser,
between unary and postfix, right-associative, and becomes `pow(a, b)`; `x **= n` becomes
`x = pow(x, n)`. For `int ** int` the result is an `int`, checked for overflow like `*`.

**Bytes for bools.** `[bool]` stores a byte per item (`element()` in the lowerer picks byte or word
addressing from the static type). Everything that touches a list's data has a byte version in the
prelude (`__list_bnew`, `__list_bpush`, ...), kept apart so ordinary lists did not slow down. Maps
keep word lists inside, even for bool values. The C ABI is unchanged (`int64_t` words, converted at
the boundary) and Python reads and writes bytes directly.

**Every mistake.** `Error` holds `more`. The parser skips to the next statement on a mistake
(indentation-aware: it stops at a line that starts less deep than the broken statement, and an error
at a line start resumes there). The checker recovers per statement, per function and per top-level
statement: a name that failed to declare is declared with its written type, or poisoned so uses of it
stay quiet, and a block whose last line failed has type `Never` so its function does not also fail
on the result. Output stops at 20. Declarations stay first-error because everything after them
depends on them.

**Shaders say no.** `msl.rs` returns `Result<String, String>`; each refusal has a reason
("it uses a float", "it calls ..."). `bt shader` prints `file:line: this loop runs on the CPU,
because ...`. Floats stay CPU-only: the answers would differ.

**Python.** Lists copy in by reading the list object's item array directly and a float's value from
its object (`type == float` is checked against the type pointer found at load), so the common case
makes no C call per item (1.5.5: 10.5 ms for 1,000,000 floats, now 4.0 ms; Python's `sum`: 6.0 ms).
`T?` results come back as the value or `None` (the optional is a record: tag at +8, payload at +16).
`ml_doc` is the signature, then the `//` lines directly above `export fn`; the module's `__doc__` is the
comment at the top of the file.

## Files, levels and checking builds (1.7)

**Files.** `Ty::File` is not a heap type: at run time it is an int. Ids 0, 1 and 2 are stdin, stdout and
stderr; 3 to 18 are slots of a 16-record table (64 bytes each: in use, descriptor, mode 0/1/2 for
read/create/append, a 64 KB buffer, fill, position, end-of-file) in global word 11, allocated with
`__os_alloc` the first time a file is opened. Opening takes a slot or stops with `cannot open 'x'`;
`with` lowers to open, the body, and a close that every way out runs (`Cx.withs` remembers how many
loops were open when each `with` began, so `break` and `continue` close only the files opened inside
their loop, and `return` closes all). `__f_close_all` also runs from the exit and failure paths, so
buffered output reaches the file when the program stops. The checker keeps a file from escaping: it can
be a `with` variable or a bare function argument, never stored, captured by a closure, used in an `each`
body, returned, or assigned. Append is `open(path, 9)` with a create fallback on macOS, flags 1089 on
Linux, creation disposition 4 on Windows, and WASI `fdflags` append in WebAssembly.
`for x in lines!(f)` and `chunks!(f, n)` are rewritten by the parser into `while __f_more!(f) { [< x := __f_line!(f); body >] }`:
no new iterator in the checker or IR, and each trip is a rewind block so memory does not grow with the
file. One bug worth knowing: a call cycle `__fail -> __f_close_all -> __f_close -> __ftab -> __die ->
__fail` made the compiler put stack guards on those functions and crashed x86-64 Python modules, so the
stop path reads the table pointer directly and cannot fail.

**Levels.** `opt::set_level` holds one process-wide level (default 2). `-O0` runs only `prune`; `-O1`
the cleanup passes (propagate, block clean-up, dead code, coalesce) three rounds; `-O2` adds inlining;
`-O3` is `src/opt3.rs`, run after the cleanup, followed by another cleanup. Approach A was chosen over
an SSA rewrite or LLVM: every pass works on the IR as it is, and none may change a result. `opt3`:
`strength` rewrites `x * (2^k±1)` and signed division or remainder by `2^k` with the exact bias form
(`(x + ((x >> 63) >>> (64-k))) >> k`), tested on the extremes of `i64`; `unroll` finds a natural loop whose
single outside predecessor lets it run the loop on known constants, counts the trips (at most 8, body at
most 12 instructions), and copies the loop `trips + 1` times with the last header leaving, keeping every
check; `ranges` is an interval analysis with widening at loop-closing edges only, refining on branch
conditions, which recognises the shapes `arith()` and `bounds()` emit (`x <= x + c`, the xor sign test,
`MulH == Sar`, `ULt`) and turns a branch that cannot go one way into a jump; `licm` moves pure
instructions whose inputs are not defined in the loop and whose every use follows the single definition.
Nothing moves a division, a load or a call.

**The marker.** `btb::MARK` (`\0\xB7BACKTAPE\x02\0`) then flag, three version bytes, level, and a
length-prefixed source file name, then, when mirrored, a length and the compressed source. The 1.6
`\x01` mark is still read, as "no marker". The name is there because a program's stop messages carry
the file name, so a rebuild with a different name is different bytes.

**`inspect`, `verify`, `same`.** `verify` refuses anything built by another version (the output of two
versions of the compiler may differ), rebuilds with the marker's own level, target and name, and
compares bytes. `same` compiles or translates both inputs to IR under one name at `-O2`, runs the
passes until a fixed point, renumbers functions, blocks and registers by first use and compares the
encoded bytes; a stripped `.btb` built at `-O3` is `cannot tell` against its source because normalising
at `-O2` cannot undo `-O3`'s inlining.

## Other languages (1.8)

Translators are separate programs (`bt-feature-rust`, `bt-feature-cpp`), downloaded per version, so
`bt` itself stays small and needs nothing. Each translates into BackTape source rather than machine
code: the result is read by the ordinary compiler, keeps overflow stops and `-O` levels, and can be
decompiled and verified like any other program. The rule is that what a translator accepts behaves
as the original did; everything else is refused with its construct, file and line.

Rust is parsed by the feature itself, type-checked, monomorphised, and written out. C and C++ are
read from the typed tree `clang -ast-dump=json` writes, streamed so that the headers cost no memory.
Inline blocks are translated before anything else reads the file and appended behind a
`//bt:inline` mark, so line numbers stay and the built program needs no feature.

## Python modules (v2)

`bt build FILE --python` writes a CPython extension module (`NAME.abi3.so`, `NAME.pyd`): a Mach-O
bundle, ELF shared object or PE DLL that exports `PyInit_NAME` and imports the stable ABI by name, so
one file loads in every Python from 3.11. The BackTape runtime is the same code as in a program; what
changes is who owns the process:

- The module has its own stack and state (`pyglue.bt`), and one call runs at a time: a lock, taken
  with the GIL released, and released again when the call ends.
- A crash cannot exit the process. `__protect`/`__escape` save and restore the callee-saved registers,
  so a failure inside a call goes back to the entry point, which turns the message into an exception.
- Arrays are borrowed through the buffer protocol and released when the call ends, normally or not.
- `each` threads come from `pthread_create` where the C library must know them; a worker that fails
  escapes to its own area, and the caller finishes its work and reports it.

Spec: `docs/superpowers/specs/2026-12-11-python-extension-design.md`.

**Imports from GitHub (1.5.2).** `git.rs` fetches one commit of a repository into the cache, over
https, with hooks off and links kept as plain files; `bt.lock` pins it. A fetched module is fenced:
its relative imports are resolved inside its repository, it cannot hold a `//bt:module` line (which
would pass its code off as local), and `$ read!` in it is refused, so building never copies this
machine's files into the program. The compile-time machine also opens nothing for it, and no program may
name a `__` function, since the runtime's readers do not end in `!`. The fetched text is carried in the output like any module, so a
decompiled program builds without fetching.

**float32 and 2-D arrays (1.5.1).** BackTape has no 32-bit float, so a float32 buffer is widened into
memory of the call's own and narrowed back afterwards (halves to even, done on the bits), also when the
call ends in an error. A 2-D buffer becomes a list of lists whose rows point into it. Because a row is
the caller's memory, the analysis that decides whether to ask for a writable buffer follows rows too,
using each expression's type: a row that is kept, looped over or copied out counts as written.

## Approaches considered

1. Emit C or LLVM: fastest output, but needs a C toolchain and breaks "small compiler" and
   cross-compilation. Rejected.
2. Interpreter stub plus bytecode appended: easy, but not bare metal. Rejected.
3. **Own code generator (chosen)**: more work, but small, fast to compile, cross-compiles anywhere,
   and makes the stripped round trip possible because the compiler's own instruction set is known.
