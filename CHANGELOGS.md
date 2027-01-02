# Changelogs

The newest section is the notes of the next release.

## 2.2.0 (not released yet)

### Added

- **Easier to write.** Forms that people try first now work:
  - `for i, x in xs` gives the position and the value, for lists and text; `for key, value in map` the key and the value.
  - `match` works on text: `match cmd { "add", "+" => ...  else => ... }`.
  - `xs[1..3]`, `xs[1..]` and `xs[..3]` copy a part of a list or a text.
  - `[0; 5]` is a list of five zeros. The value is worked out for each place, so `[[0; 9]; 9]` has nine separate rows.
  - Closures may leave out types that are already known: `sort(xs, fn(a, b) { a > b })`.
  - `each x in xs -> { ... }` takes several statements; the last one is the value. `{"a": x}` is still a map.
  - `xs += [1, 2]` adds several values to the end of a list, as `push` does for one.
  - `min` and `max` work on text too, in the order of `<`: `max("pear", "apple")`, `min(names)`.
  - `copy` works on records too: `b := copy(a)`. Like a copy of a list it goes one level deep.
  - A function in a C library (`bt build --lib`) can give `T?`: `NULL` when there is no text or list, and for `int?`, `float?`
    and `bool?` true or false, with the value stored through a pointer.
  - `pair.0` and `pair.1` give one of several values: `divmod(17, 5).1`, `for p in pairs { print! p.0 }`.
  - Columns: `{n:8}` makes a value at least 8 characters wide, numbers to the right and text to the left. `{x:8.2}` has
    decimals too, `{n:04}` zeros in front, and `{n:x}` and `{n:04x}` are hexadecimal.
  - `print! match x { ... }` works without brackets, as `print! if ...` does.
  - New functions: `reverse`, `replace`, `starts_with`, `ends_with` and `exists!`. `input! "Name? "` asks first. A
    program that has its own function with one of these names keeps using it.
- **Messages that say what to write instead**, for habits from other languages: `let`, `const`, `def`, `elif`, `n++`,
  `null`, `True`, `'text'`, `xs.length`, `if x:`, `&&`, `||`, `a ? b : c`, `text[0] == "a"`, `range(3)`, and `->`, `,` or
  `_` in a `match`. A mistyped variable or command gets "did you mean". A file that only defines functions, with a
  `fn main!()` that nothing calls, still does nothing when it runs, but `bt` now says why.
- **Fixed:** `sort(xs, rule)` left the list unsorted when the rule pushed to that list. Now `sort` orders the elements
  the list had at the start, and what was pushed follows in the order it came, not compared. If the
  rule takes elements away, the first of the sorted ones stay, as many as the list still holds. A rule that also does
  that, or puts the list itself in another order, can lose what it pushes.
- **Fixed:** `2 ** 3` and `x **= 3` called the program's own function if it had one named `pow`. And
  `xs[f()] **= 2` called `f` twice, so it could read one element and change another.
- **Fixed:** a Python module could lose a change to an array. It took the same `float32` array given twice, and a
  function inside the module with more than 32 parameters. Such a module could also refuse a read-only array.
- **Fixed:** the header of a C library did not compile if a parameter was called `_Bool`, `typename` or another word of
  newer C or C++. And a library may now be called `double` or `int`.
- **Fixed:** arms of a `match` on one line whose value is a name, as in `1 => a  2 => b`. It read `a 2` as a call.
- **Fixed:** a function that calls itself without end inside an `each` crashed the program without a message. Now it says
  "recursion is too deep", as it does everywhere else.
- **Fixed:** arms of a `match` on one line that start with a negative number, as in `1 => a  -1 => b`, or follow a bare
  `return`. The first was read as `a - 1`, the second as `return 2`.
- `y := x++` and `x[0]++` say what to write instead, as `x++` did.
- **Fixed:** when several threads of a program stopped at the same moment, their messages were mixed or came twice. Now
  the first one writes its message and ends the program.
- **Less memory for loops that make text:** each trip of a `for` or `while` loop now frees the text it made, where only
  text, numbers and bools leave the trip. Before, a loop needed `[< ... >]` around its body for that. The output is the
  same. Loops that store lists, maps, records or closures, that grow a text with `+=`, that can call themselves again,
  or that call closures or functions of other libraries work as before.
- **Less memory for maps:** `counts[w] = ...` in a rewind block copied the key each time. Now only a new key is copied.
- **Faster builds:** `-O3` and `--hypo` builds take about half the time or less. Large functions also get checks removed
  that were kept before, because the compiler now counts only the registers a function still uses. Small programs build
  in about 60% of the time, because the compiler only reads the parts of its library that a program uses.
- **Changed: decimals print every digit they need.** `print! 1.0 / 3.0` gives `0.3333333333333333` and no longer
  `0.333333`, and `0.1 + 0.2` gives `0.30000000000000004`, as in Python. Before, digits were lost without a word:
  `1.0000001` printed as `1.0`. The digits are the fewest that read back as the same number. For six
  decimals write `"{x:.6}"`.
- **Fixed:** `atan(1.0) * 4.0` and `exp(1.0)` were one step off in the last digit, which shows now that all digits are
  printed. They give `3.141592653589793` and `2.718281828459045`. All angle functions, `exp`, `log`, `sin` and `cos` are
  closer to the exact answer (at most 2 units in the last place from Python's; `tan` stays at 3), and `asin` and `acos`
  take about 20% fewer cycles (Apple M5).
- **Fixed:** `float("...")` was off in the last digits for many numbers with 16 or more digits or a large exponent. Now
  it always gives the nearest one.
- **Fixed:** `-O3` could be slower than `-O2` in loops that read many lists. It kept a copy of each list's place for each
  time the loop reads it, and so had too few registers left for the numbers. A simulation of planets takes 23% fewer
  cycles than before (Apple M5), and is now a little faster than with `-O2`.
- **Hyper-O: `bt feature add hypo` and `bt build --hypo PARTS`.** Slower builds for faster programs, as an optional
  feature. `PARTS` are numbers or names, such as `1`, `simd` or `1+2`, or `all`; `hypero` is accepted for `hypo`.
  This version has part 1, `deep`, part 2, `simd`, part 3, `threads`, part 4, `memo`, part 5, `ahead`, and part 6,
  `cpu`. `bt inspect` and `bt verify` know what was built. A `.btb` built this way still runs on a `bt` without the feature.
  The betas come without Hyper-O; the nightlies have it.
- **Hyper-O part 1, `deep`,** moves range checks and list lookups out of loops: 17 to 18% fewer cycles for adding up or
  copying a list on an M5.
  It also changes the shape of functions and loops: a call that returns at once builds no frame and checks no stack, a
  loop has its test at the end, and on ARM an element of a list is read with one instruction. On an M5 that takes about
  18% off `fib(40)` and 6% off a quicksort. Recursion that is too deep still stops with the same message.
  Inside a function, the length and the place of a list are loaded once and kept until something may change them, and an
  index that passed its range check is not checked again. That takes another 8% off the quicksort,
  and 13% on an Intel Xeon.
  After `x % 2 == 0`, `x / 2` is one shift. A test such as `x & 1 == 0` is one instruction and a jump. On x64 a checked
  multiplication is one instruction and a jump, and on ARM `x * 2` and `x * 3` are additions. On an M5 that takes 20%
  off a program that counts Collatz steps.
  On x64 too, an element of a list is now read or written with one instruction: 15% off the quicksort on that Xeon.
  Calls on x64 hand over their arguments in registers instead of over the stack, and check the stack with fewer
  instructions: 26% off `fib` and 17% off a recursive `gcd` on that Xeon.
  Larger functions are copied into the places that call them, and a function that calls itself is copied into itself
  three times over, unless it has a loop. That takes about 44% off `fib` on an M5 and on a Xeon, about 20% off `gcd`,
  and 4% (M5) to 16% (Xeon) off a program that builds texts.
  Finding a key in a map is copied to where it is needed as well: 8% and 15% off a program that counts words, and 26%
  and 36% off one that counts numbers.
  A number that is never negative needs fewer steps for `/` and `%` by a constant. `bt` works out which numbers those
  are, also from overflow checks that passed. That takes 43% (M5) and 45% (Xeon) off a loop that makes random numbers,
  and 33% and 44% off one that adds up digits.
  An `if` in a loop that only counts, such as `if x < limit { a += 1 } else { b += 3 }`, no longer jumps, and neither does
  an `x % 2` test that changes `x` itself. A processor guesses which way a jump goes, and a wrong guess costs more than
  doing both. With choices it cannot guess, counting takes 46% (M5) and 47% (Xeon) less time, and the program that counts
  Collatz steps 30% and 45%. Choices that are easy to guess mostly stay as fast; the worst case measured, a loop that
  does nothing else, took 24% and 38% longer. Other choices, such as those of a binary search, keep their jump, because
  there the loss would be larger. Counters that overflow stop at the same trip, with the same message.
- **Hyper-O part 2, `simd`.** Loops that calculate each element of a list by itself, such as
  `for i in 0..len(xs) { ys[i] = xs[i] * k + ys[i] }`, work on two numbers at a time on arm64 and x64. Copying between
  lists with an addition takes a third of the cycles of `-O3`, and scaling decimals a ninth (Apple M5). A whole number
  that overflows still stops the program at the same trip. WebAssembly and `.btb` files keep their normal loops.
  `bt decompile` also translates these loops back from a program built with `--strip`.
  Loops that add up whole numbers, count, join bits or look for the largest or smallest value work in the same way, and
  so do an `if` that chooses between two values and a list filled from the counter, such as `ys.push(i * 3 + k)`. For
  lists of 1000, compared with part 1 alone, sums and fills take about half the time on an Apple M5 and the others about a fifth;
  on an AMD EPYC 7763 with `cpu` as well, all of them take a ninth to a fourteenth. Short lists gain less: on x64, sums and the like
  start at 32 numbers, and the largest whole number at 128 without `cpu`. Not yet: sums of decimals, whose result depends on the
  order, sums with numbers beyond 2^40, the place of the largest value, and an `if` around a store.
  An inner loop that calculates with decimals, such as the one in `mandel`, now runs for up to eight trips of the loop
  around it at once: the program guesses what the next trips start with, and uses an answer only if the guess was right to
  the last bit. `mandel` takes 30 ms instead of 119 on an Apple M5, and the x64 program 48 instead of 177 on the same Mac.
  When all guesses are wrong, the program soon stops guessing; very short loops then lose up to 9%, or 14% on an
  Intel Core i7-8700B. Not yet: inner loops
  that read lists, multiply whole numbers, or have an `if` that does more than leave the loop.
- **Hyper-O part 3, `threads`.** A `for` loop whose trips do not need each other runs on all cores. It may calculate, read
  lists, add up whole numbers, and keep the largest or smallest value so far and what belongs to it. On an Apple M5,
  `collatz` takes 30 ms instead of 160 and `mandel` 20 instead of 120, with 7 to 11% more processor time in all. Short loops stay
  on one core: the program does the first trips and counts. A loop that stops the program does so on the same trip,
  with the same message. Inner loops that `simd` runs for several trips at once do so on every core: with both, a
  `mandel` of 3000 by 3000 points takes 74 ms. Not yet: loops that write to lists, add up decimals or call functions that
  are not inlined.
- **Hyper-O part 6, `cpu`.** On x64, the loops of `simd` work on four numbers at a time if the processor has AVX2. The
  program asks it once and carries both forms, so it still runs on every x64 processor. `cpu` includes `simd`. `mandel`
  takes 34 ms on an AMD EPYC 7763 (`simd` 72, `-O3` 229) and 41 ms on an Intel Core i7-8700B (82 and 198). Loops over
  lists of 1000 take 5 to 24 ms where `simd` takes 8 to 99; a list too big for the processor's cache gains little.
  Programs grow by a few KB. On arm64 nothing changes.
- **Hyper-O part 5, `ahead`.** A program that never asks for input, arguments, files, the clock or random numbers is run
  while it is built, and becomes its output and its exit code, also when it stops with an error. The limits are 3
  billion steps (5 to 10 seconds on an Apple M5; a call counts as five), 1 MB of output and 256 MB of memory; past one of them, `bt` says so
  and builds the program normally. `bt inspect` tells such a program apart. Programs only: not libraries, Python
  modules, `.btb` files or WebAssembly.
- **Hyper-O part 4, `memo`.** In a program, a function that only calculates with numbers and calls itself at least twice
  remembers its answers in a table of a fixed size. `fib(35)` takes 5 million cycles instead of 99 (Apple M5). A
  function that seldom meets the same numbers again goes on without the table, at no cost that could be measured. A
  program that runs out of stack still does. Up to 8 functions get a table, of 1 MB at most.
- **Hyper-O fills lists in batches.** `for i in a..b { xs.push(v) }`, where `v` only computes with numbers and
  elements of lists, asks once for each batch how many more fit instead of on every trip. Filling a list of `bool`
  takes a seventh of the cycles of `-O3`, one of `int` half, and `sieve` as a whole 31% fewer (Apple M5).
- **The Vulkan backend.** A `gpu each`
  body is now also written as a *kernel*, a postfix list of operations (`src/kernel.rs`), from the same checked
  expression as the Metal and WGSL text, so the three agree on what is allowed. `src/spirv.rs` turns a kernel
  into a SPIR-V compute shader for Vulkan 1.1 with 64-bit integers, as words and as a listing.
  `bt shader --spirv FILE` prints that listing for every `gpu each` loop, or why the loop stays on the CPU.
  The tests assemble and validate every kind of kernel with `spirv-as` and `spirv-val` when SPIRV-Tools is
  installed.
- **`bt-feature-vulkan`, the program that runs a kernel on a Vulkan GPU** (`bt feature add vulkan`). It loads
  the system's Vulkan library when it starts, so it is one static file and answers "no GPU" where Vulkan is not
  installed. A request on its standard input carries the kernel and the numbers; the reply carries the results,
  or a status that says to use the CPU. It needs a GPU with 64-bit integers (`shaderInt64`). The tests run
  every kind of kernel on the GPU and by a plain evaluator and compare the numbers; on Linux CI that is lavapipe,
  Mesa's software driver. On Linux the release builds this one program against glibc, because a static musl
  program cannot load the system's Vulkan library.
- **`gpu each` runs on Vulkan in compiled Linux programs.** A loop of 65536 items or more starts
  `bt-feature-vulkan` (from `~/.bt`, or `BT_HOME`, or the path in `BT_VULKAN_HELPER`) over two pipes. Without the
  program, without a driver with 64-bit integers, or on any error, the loop runs on the CPU and gives the same
  numbers. Python modules, libraries, Windows and Intel Macs still use the CPU.
- **Tryouts.** `bt tryout FILE` runs a program that can read and print and can change nothing: no `write!`,
  `create!` or `append!` (said at their line and column), no `rust!`, `c!` or `cpp!` blocks, no import from an
  address, and no cache or file written next to the program. It reads files, imports files beside it, and takes
  `.ez` files. The sandbox is in the language, not in the operating system: the interpreter has no operation
  that writes, deletes, starts a program or reaches the network, but a tryout can still read any file the person
  running it can read. `bt setup tryout beta|nightly` downloads that channel's newest `bt`, checks it against the
  release's `SHA256SUMS` and keeps it under `~/.bt/tryouts/`; `bt tryout --beta FILE` (or `--nightly`) runs the
  program with it, so new syntax can be tried without trusting it with your files. `bt setup tryout list` and
  `remove beta|nightly` show and remove them. At most once a day, `bt tryout --beta` or `--nightly` looks for a
  newer release of that channel and asks before it updates. It does not look or ask when a script runs it.

### Changed

- **Calls that return early cost less.** A function such as `fib`, which often returns straight away, used to
  save registers and set up its stack space before looking at anything. Now it does that only when it gets
  past the early return. `fib` takes 25% fewer processor cycles at `-O3` on Apple Silicon (128 to 96
  million); the other comparison programs are unchanged.
- **`bt build -O3` is faster** where a program has many loops: `examples/grep.bt` compiles in 845 million
  cycles instead of 2,782 million. The programs it makes are the same, byte for byte.
## 2.1.1 (2026-12-30)

One fix. Update if your programs use `each`.

- **Fixed:** a function that makes text with `+=` and is called from an `each` ran on several threads, which used the
  same memory at once. The program gave wrong results, said "out of memory", stopped with a false "out of bounds" or
  crashed. Now such an `each` runs on one thread, so it can take longer than before. To stay on 2.1.0, write
  `s = s + "..."` instead of `s += "..."` in such functions.

## 2.1.0 (2026-12-27)

**Released early.** 2.1.0 was planned for 1 January 2027. It is ready now, so it is out five days sooner.

### Added

- **EZwrap**, a first small version: write `.ez` files, a layer of easier spelling that `bt` rewrites into
  plain BackTape before compiling (`bt run`, `bt build`, `bt check`, `bt test`; `bt ezwrap FILE.ez` shows
  the result). Three rules: no `!` on names (I/O names and every function that calls one get it, also
  across imported files), `x = 5` makes the variable when it is new and changes it when it exists, and
  `def` for `fn`. No line is added or removed, so a mistake is shown at the line and column of your `.ez`
  text, and a file that is already plain BackTape comes out unchanged. *Why:* forgetting the `!` was the
  commonest first mistake, and `:=` against `=` the next. *Known limits:* imports must be `.bt` files in
  your own folder, and `lines!` keeps its `!` (`lines(text)` is pure).

- **`bt test`** runs the `test_` functions of files and folders (`bt test [PATH...]`, `--filter NAME`,
  `--list`). A test is a plain function named `test_...` that takes nothing and returns nothing, and it
  fails when it stops the program: a failed `assert`, a division by zero, an index out of range. Each
  test runs in its own process, because a stop ends the whole program, so one failure does not hide
  the others. *Why:* a language meant to close the holes in the others should not need another tool to
  check its own programs.

- **`bt lsp`**, a language server. An editor that speaks the Language Server Protocol (Neovim, Helix, Zed,
  Sublime Text) starts it and gets every mistake of the open file with its place, 150 ms after the last
  keystroke, and `bt fmt` formatting on request. It checks the text in the editor, so nothing has to be
  saved. *Why:* mistakes should show while you type, not after you run `bt check`.

- **`bt setup toolchain`** installs the optional features (rust, cpp, windows-arm64) in one go. By hand
  it asks `[a]` everything or `[b]` one by one, showing each download's size; it skips what is already
  installed and says so when there is nothing to do. With no terminal it never waits: `--default`,
  `--only rust,cpp`, `--list` and `--carry-over` (install what the version before had, since features
  belong to one version) say what you want. Every download is still checked against `SHA256SUMS`.
  *Why:* a new version lost its features, and adding them one command at a time was easy to forget.

- **A measured decision, not a feature:** `bt` is 2.06 MB (2.0.1 was 1.88 MB). `bt fmt`, `bt test` and `bt lsp`
  are 62 KB of that, and WebAssembly, Python modules and C library output together about 118 KB, so
  moving all of them out would save at most 9%. They stay in the base: a missing formatter or language
  server would break an editor to save a few kilobytes.

- **`bt new NAME`** makes a starter project: `main.bt` with a function and its `test_` function,
  `bt.toml` and a README. It never writes into a folder that already exists. *Why:* the first minutes
  with a language should not be spent making files by hand.
- **`bt completions zsh|bash|fish`** prints a tab-completion script for the commands and their flags. A
  test keeps the list in step with `bt --help`.
- **`bt clean`** removes the inline-translation cache and the temporary folders over an hour old, and
  says how much it freed. It leaves folders that a running `bt` may still use.
- The playground (the try-it page) runs EZwrap: pick the language, and a program is run as `main.ez`. It also
  has a Version picker: Stable is the latest release, Nightly is the newest code, so a new feature can be tried
  without touching an installed copy. Pages builds both interpreters (Stable from its own release tag) and
  rebuilds when a stable release is published. Stable cannot run EZwrap until a stable release has it. Still no
  files, libraries, keyboard input or downloads there.
- An `.ez` file can import another `.ez` file: `import "geom"` finds `geom.bt`, or `geom.ez` when there is no
  `.bt`. The module's functions that read or print get their `!` where they are called, and a mistake inside it
  is shown against that file's own text, at its line and column. This was refused with "an EZwrap file cannot be imported yet". Found by writing a
  program in several files. Two modules that import each other stop after eight levels of looking.
- `bt fmt` formats `.ez` files, and a folder means its `.ez` files too. Before it writes, it turns the old and
  the new text into plain BackTape and checks they have the same words, as it does for `.bt` files.

#### Known limits of `bt test`

- A test that writes to the file path it is given as its second argument, on purpose, passes without
  running. Nothing in a normal program does this. A test that calls `exit!` with any number, before or
  inside the test, fails as it should.
- There is no time limit for a test: one that never ends keeps the run waiting.
- A crash of `bt test` in the instant between making its lock file and making its folder in the temp
  folder leaves one empty `bt-...lock` file there. Folders and their lock files are removed by the next
  run once they are over an hour old, but this one file is not.
- On a computer with no code generator `bt test` uses the interpreter, which prints what a test prints
  as it goes, even for a test that passes. This path is written but has no test of its own yet.
- `bt test --list` reads a file the way `bt check` does, so a versioned import in it is fetched and
  pinned in `bt.lock` even when the listing finds nothing.

#### Known limits of `bt lsp`

- The Visual Studio Code extension does not start it yet; the other editors need one line of settings
  (see the README).
- Only mistakes and formatting: no hover, go to definition, completion or outline.
- A mistake in an imported file is shown on the first line of the importing file, not in the other file.
- An import from an address is not fetched while you type; the file gets a note, and `bt check` fetches it.
  While that note shows, the mistakes of the file itself are not shown.

### Changed

- **A list that grows gives its old block back.** Pushing onto a list copies it into a bigger block each time
  it is full, and the old block stayed in memory until the enclosing rewind block ended. Now the old block's
  whole pages go back to the system (`madvise` on macOS and Linux, `DiscardVirtualMemory` on Windows), and a
  big copy goes a megabyte at a time, giving each megabyte back once it is across, so the old and new blocks
  are never both full. The same applies to reading a whole file. Peak memory of the 20-million-item sieve
  fell from 52 MB to 21 MB (C: 20 MB), a 30 MB file read from 95 MB to 62 MB. The cost is time: the sieve
  runs about 4% slower, because the system has to unmap the pages. WebAssembly cannot give memory back and
  is unchanged. `benches/compare/run.py` now reports the peak footprint on macOS, which counts memory given
  back, instead of the peak resident size, which never goes down.
- Beta rules changed. A beta now comes monthly on the 15th, about two weeks after each stable, instead of every
  two weeks. A beta is built only from a commit that has a `NEWLOG.md` (what is new, the risks found in testing,
  why; a template is in `dist/NEWLOG.template.md`), and the release puts it in the notes and attaches it. A
  second beta less than 27 days after the last one waits. Nightly is unchanged: every push to `main`, untested.

- **Building from source needs Rust 1.89 or newer** (`rust-version` is now set in `Cargo.toml`; the code already
  used let chains, which need 1.88). `cargo clippy --all-targets -- -D warnings` is clean on all five release
  targets plus Windows arm64; a few style lints are left off on purpose, with the reason beside them in `Cargo.toml`.

#### Known limits of the memory work

- Temporary strings made inside a loop (`"item {i}"` makes two, the number and the joined text) are still
  only freed when the enclosing rewind block ends, so the `strings` and `words` benchmarks still use 41 MB and
  26 MB against 4 MB and 1 MB in C. Closing that gap needs the compiler to rewind each trip of a loop
  when nothing from it escapes, which changes the memory rules, so it is not part of this change.

### Fixed

Found by the 2.1 playtest and a CodeRabbit review of everything since 2.0.1.

- `bt add` of a crate that translates to nothing (a crate whose API is traits or macros, such as `heck` or
  `cfg-if`) said "added" with no hint that the module is empty. It now says that nothing in it could be translated.
- A character you cannot see (a NUL byte, say) in a program was shown raw in "unexpected character"; it is now
  written out (`'\0'`).
- A `c!` or `cpp!` block that includes a header from beside the program with angle brackets
  (`#include <config.h>`) was served from the translation cache after the header changed. The cache key now
  covers such headers too, and a translation is not kept if a header changed while it ran.
- `bt lsp` did not look at a file again when a file it imports was saved or edited, so its marks went stale.
  It now checks every open file again after a change or a save (an unsaved edit of the imported file still
  shows only after a save, because an importing file reads the imported one from disk). It also never fetches
  an import from an address, however deep in the imports it sits; it says so, and `bt check` fetches it.
- `bt fmt` takes a folder (the `.bt` files below it, as `bt test` does) and `bt test` says when a path could not
  be read, not only that a file did not compile.
- `read! "file", n` named the data file where the call site belongs when a word was not a number
  (`numbers.txtnot a number`); it now says `prog.bt:3: not a number: 'abc'`.
- An error under a word with a letter such as `é` underlined one mark too many.
- `bt completions fish` wrote `-s O0`, which fish rejects (`-s` takes one letter); it now writes `-o O0`.
- `bt new` refuses names Windows cannot make (`con`, `nul`, `com1` ..., also with an extension) and names that end in a dot.
- The cleaner of old temporary folders no longer deletes a folder whose lock it cannot test (some network
  file systems), and a failed start no longer leaves its lock file behind.

#### Known limits found, not fixed

- `bt lsp` takes the path of a Windows network file address (`file://server/share/...`) as a relative one, does
  not number its answers by the version of the text it checked, and a very slow check can answer for text the
  editor has already replaced.
- `bt fmt` makes its temporary copy with the default permissions before it restores those of the original, so
  for a moment another user of the machine could read a private source file.
- A sort comparison that pushes onto the list being sorted is a mistake in the program. Before 2.1 it lost
  data; now it may also read pages that were given back.
- A `c!` header that is changed and changed back while the translator runs can leave a translation in the
  cache under the key of the original header. `bt clean` removes the cache.
- The Rust translator keeps a module under a nested `cfg_attr(..., cfg(...))` that Rust would leave out, and
  loads a child of an inline `mod` whose `#[path]` leaves the folder instead of refusing it.

Found by an audit of the whole repository after EZwrap:

- The smallest `int` divided by `-1` gave the smallest `int` again. It now stops with `integer overflow`, like
  `+`, `-`, `*`, a minus in front and `abs`. `%` is still 0, and a file that starts with `// bt: wrapping`
  still wraps.
- Two `bt` commands in one folder that pinned different GitHub imports at the same moment could each save a
  `bt.lock` without the other's line, and a third could read the file half written. The pin is now recorded
  under the same project lock `bt add` uses, and the file is replaced in one step. A first run that pins an
  import leaves a `.bt-lock` file in the folder, as `bt add` already did.
- `import "lib"` in a program where only `lib.ez` exists said to put `lib.bt` beside it. It now says an EZwrap
  file cannot be imported yet and gives the `bt ezwrap lib.ez -o lib.bt` command that makes it.
- Checking took the square of the length of the top level: 120,000 variables took 7 seconds. It is now in
  proportion, 0.3 seconds. This only mattered to generated programs, such as translations and decompiled files.

Found by playing EZwrap with beginner programs:

- `for line in lines(f)` over a file opened by `with` in an `.ez` file failed with "'lines' does not work with
  (file)". The `!` now goes on `lines` there. `lines(text)` stays pure, so `lines("notes.txt")` is still the
  lines of that text, and a file has to be opened by `with`.
- Mistakes in an `.ez` file, and the test names `bt test` prints for one, were said with `!` and `:=`, which the
  file's writer never types. They are said in the file's own spelling.
- A function that reads a variable made at the top of the file said "make it first with ...". It now says
  that a function cannot see a variable made outside it, and to pass it in or make it a `$` constant.
- `print!` of an open file stopped with "internal: nothing to show" at line 1, column 1. It now says
  "'print!' cannot show a file" at the call, and to use `write!(file, text)`.
- A test of the temporary-folder sweep could fail once in a while on a busy machine, because a lock is let go
  only when every copy of its file handle is closed. The test now sweeps again, as the next run of `bt` would.
- `bt fmt` wrote the new text into a file with the default mode and gave it the old file's mode afterwards, so
  for a moment the text of a private file (mode 600) could be read by others. The new file now has the old
  mode from the start.

- In an `.ez` file, `for line in lines("notes.txt") { ... }` reads the file: it is rewritten to open it with
  `with` and loop with `lines!`, on the same lines, so a missing file stops at the line of the loop.
  `lines("notes.txt")` used to be the lines of the text "notes.txt", which nobody wants. `lines(text)` of a
  variable, and `lines` anywhere but a one-line `for ... in lines("...") {`, are still the lines of a text.

- `assert x > 3` (and `assert add(1, 2) == 3`) said "'assert' does not work with (int)", because a call written
  without brackets takes only one short value, so it read as `assert(x)` and then `> 3`. It now says that
  `assert` takes only one short value there, and to write `assert(x > 3)`, or `assert(x == 4, "message")`.

- A bare enum value where the enum's name is needed (`Red => Green` instead of `Red => Light.Green`) said
  "'Green' does not exist" and "make it first with 'Green := ...'", which sends a beginner the wrong way. The
  help now says `'Green' is a value of 'Light': write Light.Green`.



## 2.0.1

The first stable release with the new versioning (`2.Y.Z`) and three release channels. 2.0.0 went out
only as nightlies; 2.0.1 is 2.0.0 with the fixes found while testing it.

### Added

- **Windows on ARM64.** `--target windows-arm64` makes programs, C libraries, Python modules and a
  program in the one-file script, and `bt decompile` reads them. It is an optional target: add it with
  `bt feature add windows-arm64`. A `bt` that runs on Windows on ARM64 has it built in, and releases,
  the installer, Scoop and the wheels carry that `bt`. *Why:* these machines were running the x64
  build under emulation, and could not build or load anything native; most other people do not need
  the target.
- **`==` and `!=` on lists, maps, records, tuples and enums.** *Why:* they were refused, and writing the
  loop by hand for every type is the kind of hole BackTape is meant to close.
- **`bt decompile` and `bt inspect` read a `--polyglot` script.** *Why:* it was the one thing `bt`
  wrote that `bt` could not read back.
- **`stable`, `beta` and `nightly` channels**, released by GitHub Actions. *Why:* everyone should be
  able to choose between settled and new.

### Changed

- Versions are `2.Y.Z`: `Y` moves monthly, `Z` counts fixes.
- Every platform is now tested on its own hardware, Windows on ARM64 included.

### Fixed

- Editing a header that a `c!` or `cpp!` block includes could have no effect: the old translation was
  reused when the include line was spaced differently from `#include "`, or named by a macro.
- The `--polyglot` script could keep a half-written program on Windows if its first run was stopped,
  and then fail every time. It now writes a temporary file and renames it.
- Stopping `bt run` with Ctrl+C left its temporary folder behind. The next `bt run` now removes
  folders over an hour old.
- A release made by pushing a tag ran no tests first, and no test ran with overflow checks on.
- `bt build --lib -o libNAME` wrote `liblibNAME.so` (or `.dylib`).
- A `bt` built from source without `--release` no longer crashes under `-O3` when a program multiplies
  by the largest `int`. Released builds were not affected.
- The compiler crashed on very deeply nested types and on long chains of `not`; it now says so.
- A file starting with a byte order mark was rejected.
- Two parameters, or two bindings in one `match` arm, could share a name.
- `sort` left floats unsorted when the list held a `nan`; `nan` now sorts last.
- A closed pipe (`bt help | head`) made `bt` panic, and `bt run | head` said the program crashed.
- A function named `abs`, `sqrt`, `int`, `peek64` or another built-in broke the runtime with errors in
  code the program never wrote.
- `bt build --lib` could export names such as `div` or `printf`, giving a header C cannot compile.
- `bt check a b` ignored `b`, and `--btb --polyglot` silently dropped one of them.
- C translation: `char w[32] = "hello";`, `char w[] = "..."`, `char w[32] = {0}` and
  `char *p = "..."` were refused or produced a file that did not compile.
- The README said translated programs wrap on overflow; programs translated from source stop.
- Reading a file that could not be read, such as a folder, looked like an empty file. The program
  now stops with `cannot read`. *Why:* data must not go missing without a word.
- A write that failed (a full disk) through `create!` or `append!` was ignored, leaving a cut-off file
  and exit code 0. It now stops with `cannot write`.
- `bt build --help` and the other commands' `--help` said `unknown option`; they print the help.
- The help left out the `windows-arm64` feature, and `bt feature list` did not line up.
- The README now says that text functions count bytes and that recursion has a limit.
