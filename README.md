<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-white.png">
  <img src="assets/logo.png" alt="BackTape logo" width="240">
</picture>

# BackTape

[![CI](https://github.com/BackTape-Language/backtape/actions/workflows/ci.yml/badge.svg)](https://github.com/BackTape-Language/backtape/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/backtape)](https://crates.io/crates/backtape)
[![PyPI](https://img.shields.io/pypi/v/backtape)](https://pypi.org/project/backtape/)
[![Licence](https://img.shields.io/badge/licence-BSD--3--Clause-blue)](https://github.com/BackTape-Language/backtape/blob/main/LICENSE)

[Quick start](#quick-start) · [Install](#install) · [The language](#the-language) ·
[Translate Rust and C](#other-languages) · [Playground](https://backtape-language.github.io/backtape/)

An esolang that turned out useful. It reads like it has cassette symbols stuck to it, compiles to small
native programs for macOS, Linux and Windows, and can rewind a program back into BackTape.

<img src="assets/demo/start.gif" alt="A terminal: bt runs and builds a program, then gets its source back from the binary" width="720">

```
limit := $ 10 * 1000                          // $  = computed at compile time

total := [<                                   // [< = start a rewind block
    nums    := each n in 0..limit -> n % 100  // each = runs on all cores
    squares := each n in nums -> n * n        // when the work is big enough
    sum squares                               // last value is copied out
>]                                            // >] = rewind, free everything

print! total
```

**[Try it in your browser](https://backtape-language.github.io/backtape/)**, nothing to install.

## Install

With pip, on macOS, Linux and Windows:

```sh
pip install backtape
```

macOS and Linux, with Homebrew:

```sh
brew install BackTape-Language/tap/backtape
```

macOS and Linux, without:

```sh
curl -fsSL https://raw.githubusercontent.com/BackTape-Language/backtape/main/install.sh | sh
```

Windows, with Scoop:

```powershell
scoop bucket add backtape https://github.com/BackTape-Language/scoop-bucket
scoop install backtape
```

Windows, without:

```powershell
irm https://raw.githubusercontent.com/BackTape-Language/backtape/main/install.ps1 | iex
```

Anything else with Rust (Raspberry Pi and friends):

```sh
cargo install backtape --locked
```

A new stable release reaches GitHub first, and with it the two install scripts. Homebrew and Scoop follow within
a few hours. crates.io and PyPI (`cargo install` and `pip install`) are published by hand, so they can be slightly later.

### Building for Windows on ARM64

`bt` on an ARM64 Windows machine builds for it out of the box. Everywhere else, add the target first:

```sh
bt feature add windows-arm64
bt build hello.bt --target windows-arm64 -o hello.exe
```

Without it, `bt` refuses the target and `--polyglot` leaves it out. A `windows-x64` program still
runs on Windows 11 on ARM, through Windows' own x64 emulation. Building `bt` yourself:
`cargo install backtape --features windows-arm64`.

## Versions and release channels

A version is `2.Y.Z`. The `2` is permanent. **Every `2.x.x` release counts as a `0.x` version of other
programming languages: BackTape is not fully stable yet.** A release can change the language or the
tools in a way that breaks your code, and the changelog says when it does. `Y` goes up by one with each
monthly release, carrying everything done that month. `Z` counts bug and security fixes to that release and
goes back to 0 when `Y` moves. What changed is in [CHANGELOGS.md](CHANGELOGS.md).

| Channel | Released | What it is | Versions |
|---|---|---|---|
| `stable` | monthly, and when a fix is needed | the default: every install command above gives you this | `2.1.1` |
| `beta` | every four weeks, about two weeks after each stable | the next stable, plus optional new features, tested on every platform first; it comes with a newlog | `2.1.0-beta.1` |
| `nightly` | every push to `main` | the newest code, with no testing, which may break or change the same day | `2.1.0-nightly.20261217.5` |

`stable` and `beta` take a commit once it has been reviewed, and release it only after the tests pass
on every platform. A beta breaks nothing you do not opt into: what it adds is optional, and the newlog (a
file on the release) says what is new, the risks found in testing, and why. Using a new feature may break
your code; not using it must not. Beta and nightly builds are on the
[releases page](https://github.com/BackTape-Language/backtape/releases), marked as pre-releases;
`install.sh` takes one with `BT_VERSION=2.1.0-beta.1`, `install.ps1` with `$env:BT_VERSION`.

## Quick start

**1. Install** (any one of the ways [above](#install)):

```sh
pip install backtape
```

**2. Write and run a program.**

```sh
echo 'print! "hello"' > hello.bt
bt run hello.bt              # compile and run
```

**3. Ship it.**

```sh
bt build hello.bt                          # a native program, here
bt build hello.bt --target linux-x64       # or for another system
```

**4. Lost the source? Rewind it.**

```sh
bt decompile hello           # the source, back again
```

**5. Bring code you already have** (needs `clang` for C; try it on
[primes.c](https://github.com/BackTape-Language/backtape/blob/main/assets/demo/primes.c)):

```sh
bt feature add cpp
bt translate primes.c        # writes primes.bt
bt run primes.bt
```

<img src="assets/demo/translate.gif" alt="A terminal: bt translates a C program into BackTape and runs it" width="720">

Next: [the language](#the-language), or `bt help` for every command.

## What it fixes

| Usual problem | BackTape |
|---|---|
| Compiling is one-way | `bt decompile` turns programs back into BackTape |
| Shipping means one build per system | `--target` cross-builds from any machine; `--polyglot` makes one script that runs on all three |
| Using the GPU means a second language and a pile of setup | `gpu each` (Metal on macOS, Vulkan on Linux) |
| Using all cores means threads, locks and care | `each` splits large pure work by itself |
| Compile-time code is a separate macro language | `$ expr` is ordinary BackTape, run while compiling |
| Readable or fast, pick one | Plain syntax, native code, no garbage collector |
| Any function might touch the disk or network | Names ending in `!` do I/O. Nothing else can |
| Importing a library can run its code, or read your files | `import` only adds definitions. A fetched one cannot read your files while you build |
| Map order is random, or depends on the runtime | Maps keep the order keys arrived in, on every system |
| Memory is a GC or a borrow checker | `[< ... >]`: everything made inside is freed at the end |
| Bad input ends the program, or every call returns an error to check | `int(s) ?? 0`, or `match` on the `int?` |
| Release crashes say `Segmentation fault` | `crash.bt:4: index 3 is out of bounds (length 3)` |
| Integer overflow wraps silently | `crash.bt:2: integer overflow`; `wadd`, `wsub`, `wmul` wrap when you mean it |
| One mistake at a time, rebuild, repeat | `bt check` lists every mistake in the file (up to 20) |
| Making Python fast means a C extension and a build chain | `bt build --python` makes the extension module directly |

## The language

```
// values
n := 10                      // new variable; the type is inferred
n = n + 1                    // assign
xs: [int] := []              // an empty list needs its type
name := "tape"
half := 7.0 / 2.0            // int and float do not mix by accident: float(n), int(x)
print! "{name} has {n} items, next is {n + 1}"

// flow
if n < 5 { print! "few" } else if n < 50 { print! "some" } else { print! "lots" }
for i in 0..n { xs.push(i * i) }
for x in xs { show! "{x} " }             // show! prints without a newline
for i, x in xs { print! "{i}: {x}" }     // position and value; key and value for a map
while n > 0 { n -= 1 }                   // break and continue work
kind := match len(xs) { 0 => "empty"  11 => "eleven"  else => "other" }
said := match name { "tape", "cassette" => "music"  else => "?" }     // the whole text has to be equal

// parts of lists and text, and lists of one value
print! xs[1..3], xs[8..], name[..2]      // each is a copy
xs += [7, 8]                             // adds to the end of the same list; xs + [7, 8] makes a new one
row := [0; 5]                            // [0, 0, 0, 0, 0]
grid := [[0; 9]; 9]                      // nine separate rows: the value is worked out for each place

// functions: the last expression is the result
fn add(a: int, b: int) -> int { a + b }
fn greet!(who: str) { print! "hi {who}" }
print! add(2, 3)
greet! "you"                             // brackets optional when the line starts with the call

// records
type Song { title: str, plays: int }
side := [Song { title: "Hiss", plays: 3 }]
side[0].plays += 1

// numbers: whole numbers stop at the edge, floats have the usual functions
print! 2 ** 10, 2.0 ** 0.5, sin(1.0)     // 1024 1.4142135623730951 0.8414709848078965
print! 0.1 + 0.2, "{0.1 + 0.2:.6}"       // 0.30000000000000004 0.300000: every digit it needs, or six
big := 9223372036854775807
// big + 1                               // stops: "app.bt:9: integer overflow"
print! wadd(big, 1)                      // wraps on purpose: -9223372036854775808

// transforming lists, on all cores when it pays
evens := each x in xs where x % 2 == 0 -> x * 3
sizes := each x in xs -> {               // several statements: the last one is the value
    half := x / 2
    if half > 9 { 9 } else { half }
}
hot := gpu each x in xs -> x * x         // GPU on macOS (Metal) and Linux (Vulkan), CPU elsewhere

// maps: keys are int or str, and stay in the order they arrived
plays := {"Hiss": 3, "Hum": 0}
plays["Hum"] += 1
empty: {str: [int]} := {}                // an empty map needs its type
for title in plays { print! "{title}: {plays[title]}" }
print! get(plays, "Wow", 0), contains(plays, "Wow")   // no crash for a missing key
print!({"a": 1})                         // a map written in place needs the brackets

// generic functions: the types come from what you pass
fn biggest<T>(a: T, b: T) -> T { if a > b { a } else { b } }
print! biggest(2, 9), biggest("ape", "bee")

// generic types: the types come from the values, or from what you write
type Stack<T> { items: [T] }
tapes: Stack<str> := Stack { items: [] }
tapes.items.push("B side")

// closures: functions as values, with their own copy of the variables they use
fn adder(n: int) -> fn(int) -> int { fn(x: int) -> int { x + n } }
add5 := adder(5)
sort(xs, fn(a, b) { a > b })             // no types needed where they are already known
print! add5(1), tapes                    // 6 Stack { items: ["B side"] }

// $ constants: built once, read by every function, not changed through their names
// ($ bytes(n) is n zeroed bytes kept for the whole run, written with poke)
cubes := $ each i in 0..100 -> i * i * i
fn cube(i: int) -> int { cubes[i] }

// memory
report := [<
    lines := lines(read! "log.txt")      // everything built in here...
    "{len(lines)} lines"                 // ...except the result...
>]                                       // ...is freed here
```

**Built in:** `len push pop sum min max abs sqrt floor sort filter split lines words join trim upper lower find
contains starts_with ends_with replace reverse slice repeat chr ord range copy str int float assert get remove keys values`
(`sort` changes the list; what its rule pushes to that list goes to the end, if the rule does not also take elements
away or reorder them; `reverse`
gives a new list or text; `copy` takes a list, a map or a record and goes one level deep: a list inside it is still
the same list, so for rows of their own write `each row in grid -> copy(row)`)

**Maths:** `** pow sqrt exp log log2 log10 sin cos tan asin acos atan atan2 floor ceil round`, and
`wadd wsub wmul` for whole numbers that wrap.

- `a ** b` is `pow(a, b)`. It groups to the right and binds tighter than a minus on its left, so
  `-2 ** 2` is `-4` and `2 ** 3 ** 2` is `512`. `x **= 2` works.
- On `int`s it gives an `int`: a negative exponent is an error (`negative exponent`), since the answer is
  no whole number; use floats, `2.0 ** -1.0`. On `float`s it gives a `float`. They do not mix: `float(n)`.
- The functions are written in BackTape, not taken from the system, so every target (WebAssembly too)
  gives the same bits. They stay within 2 units (`tan`: 3) in the last place of Python's `math` module
  (`tests/math_accuracy.py`) over a few thousand random arguments each. `sin`, `cos` and `tan` are
  that good for `|x|` below 1e15; beyond it they give `nan`. Whole powers of floats come out exact
  (`10.0 ** 15.0`, `log2(8.0)`, `log10(1000.0)`). `round` takes halves away from zero. `exp(710.0)` is `inf`,
  `log(0.0)` is `-inf`, `log(-1.0)` is `nan`.
- **Whole numbers do not wrap.** `+ - *`, a minus in front, `**`, `abs` and `sum` stop the program with
  `file:line: integer overflow` when the answer does not fit in 64 bits, and so does a number written
  too big (`number too large`). `int(1.0e30)` is the largest `int`, and `int(nan)` is 0, as before.
  Hashes and random number generators need the old behaviour: `wadd`, `wsub` and `wmul` wrap, and a file
  whose first line is `// bt: wrapping` wraps everywhere. Programs decompiled from machine code wrap,
  since machine code does; C, C++ and Rust translated from source stop, as their debug builds would. A
  `gpu each` loop wraps too, because a shader cannot stop.
- **Shifts never stop.** `<<` and `>>` use the count modulo 64, as the processor does: `1 << 64` is `1`, and bits
  shifted out are gone. `>>` keeps the sign: `-8 >> 1` is `-4`.

**Outside world:** `print! show! read! write! exists! input! eof! args! exit! clock! sleep! random!`, and for files read a piece at a time `open! create! append! lines! chunks!`

`input! "Name? "` asks and reads one line. `exists!` is true for a file or a folder. `read! "file"` is the text; `read! "file", 100` is its first 100 numbers. `$ read! "file"` bakes a file
into the program.

### Files, a piece at a time

`read!` puts a whole file in memory. For a big file, or one you only need the start of, open it with
`with` and read it by lines or by chunks:

```
total := 0
with f := open! "big.log" else { print! "no log"; exit!(1) } {
    for line in lines!(f) { total += len(line) }   // one line in memory at a time
}
with out := create! "copy.txt" {                    // append! adds to the end instead
    write!(out, "{total} bytes of lines\n")
}
write!(stderr, "done\n")                           // stdin, stdout and stderr are ready-made
```

- The file is closed when the `with` block ends, however it ends (`break`, `continue`, `return`, a
  crash). Output you wrote is flushed first.
- A file lives only inside its `with` block. It cannot be stored in a variable, a list, a record or a
  closure, or returned; it can be handed to a function (`fn count!(f: File) -> int`) as a plain
  argument. The checker says so, so nothing can use a file that is already closed.
- If the file cannot be opened the program stops with `file.bt:LINE: cannot open 'big.log'`. Add `else { ... }` to
  handle it yourself; `break`, `continue` and `return` work there.
- `lines!(f)` gives each line without its newline (a last line without one still counts).
  `chunks!(f, 4096)` gives text of up to that many bytes. Each trip of the loop is a rewind block: the
  piece is freed before the next is read, and anything you store outside is copied out. `examples/grep.bt`
  reads a 23 MB file in under 2 MB this way.
- `lines!` and `chunks!` work only as the thing a `for` loops over, and over a file's name.

### Missing values, enums and several values

```
// T? is a T or none
count := int("12x") ?? 0                 // not a number: 0 instead of a crash
port: int? := int("80")                  // kept as int?, to look at later
xs := [1, 2, 3]
print! xs[9] ?? -1, pop(xs) ?? 0, port == none
match port {
    none => print! "no port"
    p => print! "port {p}"
}
fn half(n: int) -> int? { if n % 2 == 0 { n / 2 } else { none } }

// enum: one of several shapes; 'match' must cover every one
enum Shape { Circle(float), Rect(float, float), Empty }
fn area(s: Shape) -> float {
    match s {
        Circle(r) => 3.14159 * r * r
        Rect(w, h) => w * h
        Empty => 0.0
    }
}
print! area(Shape.Rect(2.0, 3.0)), Shape.Empty

// two values at once
fn divmod(a: int, b: int) -> (int, int) { return a / b, a % b }
q, r := divmod(17, 5)
q, r = r, q
both := divmod(17, 5)
print! both.0, both.1                    // or by place, counted from 0

// your own filter and order; the characters of a text; decimals
big := filter(xs, fn(x: int) -> bool { x > 1 })
sort(big, fn(a: int, b: int) -> bool { a > b })
for c in "héllo" { show! c }
print! " {area(Shape.Circle(1.0)):.2}"   // 3.14

// columns: `:8` is at least 8 characters wide, numbers to the right, text to the left; zeros in front; hexadecimal
print! "{"Hiss":8}{3.14159:8.2}{42:6}"   // Hiss        3.14    42
print! "{7:03} {255:x} {255:04x}"        // 007 ff 00ff
```

Where an optional is wanted (left of `??`, in `match` with a `none` arm, next to `== none`, or going
into a `T?`), `int(s)`, `float(s)`, `read!`, `xs[i]`, `m[k]` and `pop` give `none` instead of ending
the program. Everywhere else they behave as before. An enum may be generic (`enum Tree<T> { Leaf,
Node(Tree<T>, T, Tree<T>) }`). `for c in s` gives each character as a `str`; `s[i]` is still the
number of the byte at `i`. The loop makes all the characters before it starts, so a very long text costs memory.

A closure's type is written `fn(int, str) -> bool`. It cannot call `!` functions, so a name without
`!` still means no I/O. It cannot assign to a variable it captured; a captured list, map or record is
the same one, so what goes into it is seen outside. To pass a named function as a value, wrap it:
`fn(x: int) -> int { double(x) }`.

A generic function is checked once for each set of types it is used with, so a mistake in one that
is never called goes unreported, and `biggest` above fails for records with a message saying which
type it was given. Generic types work the same way.

`bt check`, `bt run` and `bt build` report every mistake they can find, not only the first: up to 20, in
the order of the file, each with its line and a caret. A name whose declaration was wrong is not
blamed again where it is used. A mistake in a type declaration or a function's header, or one the
text itself makes (an unclosed string), still stops at the first.

A test is a function named `test_...` that takes nothing and returns nothing; it fails when it stops
the program (a failed `assert`, a division by zero, an index out of range). `bt test FILE` runs every
test of the file, `bt test FOLDER` every `.bt` file below it that has one (not `bt_modules`), and with
no path it looks at the current folder. Each test runs in its own program, so one failure does not hide
the others. A passing test prints nothing but `ok` and its time; a failing one shows what it printed
and the line it stopped at, such as `sample.bt:21: two plus two`. `--filter NAME` runs the tests whose
name contains NAME, and `--list` only prints them. The exit code is 0 when every test passed and 1
when one failed, a file did not compile, or no test was found. A test that prints or reads must have
a `!` in its name, like any function (`fn test_greeting!()`). A file with tests builds and runs as it
always did; the test functions are simply not called. Top-level statements of the file run before
each test, and there is no time limit, so a test that never ends stops `bt test` too.

`bt fmt` rewrites only the white space of a file: 4-space indentation by brackets, a space around
operators and after commas, no trailing spaces, one blank line at most, one line break at the end. It
works on the words of the file, not on the parsed program, so comments stay (a comment set apart by two
spaces or more keeps its column when the code before it allows), the code of `rust!`, `c!` and `cpp!`
blocks is left as written, and before it writes, the real lexer must read the old and the new text as
the same words. It does not wrap long lines, and it leaves alone any spacing the language reads:
`f(x)` and `f (x)`, `xs[0]`, `print! -x`, and `<` and `>`, which can also close a type. A file with a
mistake in its words (an unclosed string) is refused and left as it was.

The logical operators are `and`, `or`, `not`. Raw memory (`peek64`, `poke8`, `bytes`), unsigned
arithmetic, `syscall!` and `extern` exist for low-level work, and are what decompiled code is made of.

## EZwrap: easier to write

BackTape spends symbols on things a beginner forgets. EZwrap is an optional layer for that: write a `.ez`
file, and `bt` rewrites it into plain BackTape before it compiles it. `bt run`, `bt build`, `bt check` and
`bt test` take `.ez` files, and `bt ezwrap FILE.ez` shows the plain BackTape (`-o FILE.bt` writes it).

```
def greet(name: str) {            // def is fn
    print "hello, {name}!"        // print! and greet! get their ! by themselves
}
total = 0                         // first use of a name makes it, like Python: total := 0
for n in 0..5 { total = total + n }       // later uses change it
greet("EZwrap")
```

The three rules of this first version:

1. **No `!` on names.** I/O names (`print`, `show`, `read`, `write`, `open`, `create`, `append`, `chunks`, `input`,
   `eof`, `args`, `exit`, `clock`, `sleep`, `random`) get one, and so does every function that calls one,
   directly or through other functions, and a function of an imported file that has a `!` there
   (`tally.say(...)`). `lines(f)` of a file opened by `with` gets its `!` too, and
   `for line in lines("notes.txt") { ... }` reads that file (a plain quoted path, in a `for` on one line:
   it becomes `with ez_file_1 := open!("notes.txt") { for line in lines!(ez_file_1) { ... } }`). Anywhere
   else `lines(text)` is pure and stays as it is, so `lines(path)` with a variable is the lines of that text. A name you make yourself (`read := 5`, a field, your own `fn read`) is left alone.
2. **`x = 5` makes `x` when `x` is new, and changes it when it exists.** This follows BackTape's blocks, not
   Python's: a name made inside `{ }` or `[< >]` is gone after it, a function does not see the names
   outside it, and `a, b = 1, 2` and `xs: [int] = []` work too.
3. **`def` is another word for `fn`.**

Only the spelling changes: no line is added or removed, and a mistake is shown against your `.ez` text, at
your line and column. A file that is already plain BackTape comes out as it went in. `import "x"` finds `x.bt`, or
`x.ez` when there is no `x.bt` beside it, and an `.ez` module gets its `!` at the places that call it. This is a first
version: an address (`github.com/...`) must be a `.bt` file, and a mistake is explained in the spelling of the file (no `!`, `=` and not
`:=`), though what it says is the compiler's. `bt fmt` lays out `.ez` files like `.bt` ones, and checks that
the plain BackTape they become has the same words before it writes.

## Modules

```
// shapes.bt
type Rect { w: float, h: float }
fn area(r: Rect) -> float { r.w * r.h }
```

```
// main.bt
import "shapes"                      // or "lib/shapes": the path starts beside this file

r := shapes.Rect { w: 2.0, h: 3.0 }
print! shapes.area(r)
```

- A module holds functions, types, `$` constants, `extern` and `import`. Other top-level code is
  refused, so importing never runs anything. `$ read!` in a module starts beside that module.
- Everything a module defines is used as `module.name`. The module sees its own names and the ones it
  imports, never the main file's.
- A program and all its modules compile into one output. `bt decompile` gives back one `.bt` file:
  your main file, then each module behind a `//bt:module path` line. It builds and runs as it is.

### Code from GitHub

```
import "github.com/user/repo/path/shapes@v1"      // user/repo, the file path/shapes.bt, at v1
```

- The part after `@` is required: a tag, a branch or a full commit.
- The first build fetches it with `git`, which must be installed, into your cache folder. `bt.lock`,
  beside your main file, records the commit. Later builds use that commit, with no network. Keep
  `bt.lock` in version control. To move to a newer commit, delete its line.
- Fetched code stays in its repository: its imports cannot leave it, and it cannot use `$ read!`.
  Its other `$` expressions run while you build, where they can compute but not touch files or the
  system. Its `!` functions do what their names say when you call them, so read what you import.
- `bt` fetches over https only and never asks for a password. `BT_CACHE` moves the cache.

## Other languages

`bt` can turn Rust, C and C++ source into BackTape. It reads a defined part of each language. What
it cannot translate exactly it refuses, naming the construct, the file and the line. It never
guesses. The two translators are optional downloads, checked against the release's `SHA256SUMS`:

```sh
bt feature add rust      # Rust, inline rust!, and bt add
bt feature add cpp       # C and C++; needs clang on your machine
bt feature list
```

`bt setup toolchain` does it in one go. By hand it asks once: `[a]` installs every feature (it shows
each download's size first), `[b]` asks about each one. It skips what is already installed. In a
script, or anywhere nobody can answer, it never waits: give it `--default`, `--only rust,cpp` or
`--list`, or it says so and stops with an error.

A feature belongs to one version of `bt`; after upgrading, run `bt setup toolchain --carry-over` to
install the ones the version before had.

```sh
bt translate main.rs                 # or lib.rs, a crate folder, .c, .cpp, .h, .hpp
bt translate shapes.hpp -o out -I include -D NDEBUG
```

A translated program does what a debug build of the original does: overflow and out-of-range
indexes stop it, and unsigned C arithmetic wraps.

Files are translated for reading only. In Rust that is `File::open` with `BufReader` and `lines()`
or `split(b'\n')`, and `fs::read_to_string`; in C it is `fopen` for reading with `getline`, which
reads the whole file at once. C memory from `malloc` and `calloc` is translated for arrays of
numbers, and a `char` array that holds text becomes a string. Where a copy would print something
else than C does, it is refused: a pointer kept into a `char` array that is written afterwards, or
a second reading of one `FILE`.

### Crates from crates.io

```sh
bt add levenshtein                   # needs cargo; --path DIR, --features a,b, NAME@VERSION
bt update
bt remove levenshtein
```

```
import "levenshtein"
print! levenshtein.levenshtein("kitten", "sitting")    // 3
```

`cargo` picks the versions and downloads them; `bt` translates the crate and everything it depends
on into `bt_modules/`, records them in `bt.toml` and `bt.lock`, and writes nothing at all if any
part is refused. Keep all three in version control. A translated file that was edited is refused
unless you pass `--allow-edited`; `bt add` and `bt remove` will not overwrite it, `bt update` will. A crate that is only a program is translated to
`bt_modules/NAME-VERSION/main.bt` for you to `bt build`.

**Expect many crates to be refused.** Of thirty popular small ones tried (`dist/crates.sh` repeats the
test), four were added. The usual reasons are `unsafe` (most of them), `u128`, const generics,
`impl Trait` as a return type, a build script (`build.rs`) and procedural macros. A refusal says what
it found, how many places use it and where the first is, and why BackTape does not take it. A library offers its public functions; generic ones are left out, except those
taking `impl AsRef<str>`, and so are the methods of traits.

### A few lines of Rust or C inside a .bt file

```
print! double(21)
print! square(9)

rust! {
    fn double(x: i64) -> i64 { x * 2 }
}

c! {
    int square(int a) { return a * a; }
}
```

`rust!`, `c!` and `cpp!` start at the left margin. Their functions, types and constants are
translated when the file is built, so the finished program holds BackTape only: it can be
decompiled, verified and rebuilt with no feature installed. A block cannot have a `main`, and a
module fetched from GitHub cannot use one.

### Without clang

`bt translate --exe prog.c` compiles with your `clang` or `gcc` and decompiles the result. It works
on macOS on Apple silicon only, needs a `main`, and gives the register-and-jump form described
under **Decompiling, honestly**. The program is never run.

Plain C comes through best. A C++ program that uses the standard library (`std::cout`,
`std::string`, `std::vector`) is still written out, but it stops as soon as it reaches a call into
that library, since there is nothing to translate the call to. The calls are listed at the top of
the file.

## Editors

- **Visual Studio Code:** download `backtape.vsix` from the
  [latest release](https://github.com/BackTape-Language/backtape/releases/latest), then run
  `code --install-extension backtape.vsix`.
- **Vim and Neovim:** copy the folders in [`editors/vim`](editors/vim) into `~/.vim` (Neovim:
  `~/.config/nvim`).

### Mistakes while you type: `bt lsp`

`bt lsp` is a language server (the Language Server Protocol, which most editors speak). The editor
starts it and sends it the text of each open `.bt` file; it answers with every mistake `bt check`
would find, each with its place, 150 ms after you stop typing. It also formats a file the way
`bt fmt` does when the editor asks. It reads the file the editor holds, not the one on disk, so
nothing has to be saved. A mistake in a file you import is shown on the first line, because the
editor has no place for it in the other file. An import from an address (`github.com/...`) is not
fetched while you type: the file shows a note, and `bt check` does the fetch.

- **Neovim** (0.11 or newer, with the folders of `editors/vim` installed so `.bt` files get the filetype `backtape`), in `init.lua`:
  `vim.lsp.config('bt', { cmd = { 'bt', 'lsp' }, filetypes = { 'backtape' } })` and `vim.lsp.enable('bt')`.
- **Helix**, in `languages.toml`: `[language-server.bt]` with `command = "bt"` and `args = ["lsp"]`,
  then `[[language]]` with `name = "bt"`, `file-types = ["bt"]` and `language-servers = ["bt"]`.
- **Zed** and **Sublime Text** (with the LSP package): add a server whose command is `bt lsp` for `.bt` files.
- **Visual Studio Code:** the extension does not start it yet.

Not done yet: names of functions and types, hover, go to definition and completion.

## Commands

```
bt run FILE [ARGS...]      run a .bt or .btb file (--interpret skips compiling; -O0..-O3 as for build)
bt build FILE [options]    compile (-O0 to -O3 sets the optimisation; see below)
    -o NAME                where to write it
    --target T             macos-arm64, macos-x64, linux-x64, linux-arm64, windows-x64, wasm; windows-arm64 once added
    --btb                  portable BackTape Binary, runs anywhere bt does
    --polyglot             one script that runs on macOS, Linux and Windows
    --strip                leave the source out
    --python               a Python module of the 'export fn' functions
    --lib [--mirror]       a C library of them, with its header
    --hypo PARTS           a slower build for a faster program (see Hyper-O)
bt check FILE              report mistakes without building
bt ezwrap FILE.ez [-o FILE.bt]   the plain BackTape for an EZwrap file (see EZwrap)
bt fmt [--check] FILE|FOLDER...   put files in the standard layout; --check only lists the files that would
                           change (exit 1); `bt fmt -` reads the standard input
bt test [PATH...]          run the test_ functions of files or folders (--filter NAME, --list)
bt lsp                     language server for editors: mistakes while you type, formatting (see Editors)
bt inspect FILE            what a built file says about itself: kind, target, bt version, -O level,
                           whether its source is inside (exit 0; 2 if not a file bt can read)
bt verify FILE [SOURCE]    rebuild FILE from its source (inside it, or SOURCE) the way its marker says,
                           and compare the bytes: exit 0 verified, 1 mismatch, 3 cannot verify
bt same A B                compare two programs, sources or built files, after both are put in one
                           normal form: exit 0 identical, 1 cannot tell, 2 an error
bt decompile PROGRAM       turn an executable, .btb or bt library into BackTape (-o NAME.bt);
                           a translation goes to NAME.bt instead of the screen
bt shader [--spirv] FILE   print the WGSL for each 'gpu each' loop, or why it stays on the CPU; --spirv prints
                           the Vulkan SPIR-V listing instead
bt add NAME[@VERSION]      add a crates.io crate, translated (also: bt remove NAME, bt update)
bt translate PATH...       Rust, C or C++ into BackTape (-o DIR; -I, -D for C; --exe)
bt feature add NAME        install rust, cpp, vulkan, hypo or windows-arm64 (also: remove, list, path)
bt setup toolchain         install them in one go: asks a or b by hand; --default, --only NAME,NAME,
                           --list (with download sizes), --carry-over (what the version before had)
bt new NAME                make the folder NAME with main.bt (it has a test_ function), bt.toml, README.md;
                           never writes into a folder that exists
bt completions SHELL       print the tab-completion script for zsh, bash or fish
bt clean                   remove the inline-translation cache and temporary folders over an hour old
bt tryout FILE             run a program that can read and print and change nothing; --beta or --nightly runs it
                           with that channel's bt (bt setup tryout beta|nightly installs it; list, remove);
                           once a day it looks for a newer one and asks before updating
```

## Decompiling, honestly

- **Programs `bt` built** carry their compressed source. You get it back exactly, comments and all.
  Use `--strip` if you do not want to ship your source. C libraries are the other way round: they
  carry it only with `--mirror`.
- **Stripped programs and `.btb` files** are translated from the code itself. The result behaves like
  the original and compiles again, but it is thousands of lines: registers, memory and jumps, written
  out in BackTape. A translated native program builds only for the system it came from.
- **Programs from other compilers** keep calling the real C library, so ordinary macOS command-line
  tools (`pwd`, `echo`, `cat`, `wc`, `uname`) translate and run as before. Where something has no
  exact translation, `bt` lists it, still writes the file, and the program stops with a message if
  it gets there. It never carries on with a guess.
- **What stops:** library functions that call back into the program (`qsort`, signal handlers, so
  `ls` and shells such as `bash`), functions that take or return floating-point numbers, `setjmp`,
  threads, Objective-C and Swift, and most vector instructions.
- **This is for arm64.** Intel, Linux and Windows programs from other compilers usually stop within
  their first few instructions.
- One thing is left out of the running program: a handler for Ctrl+T. The translated file says so.

No tool can turn every executable back into good source. BackTape does not pretend to.

## What a build says about itself

Every program, library, Python module, WebAssembly file and `.btb` that `bt` builds ends with a small
marker: whether the source is inside (**mirrored**) or left out (**stripped**), the `bt` version, the
`-O` level, and the name of the source file. The marker is the same on every machine, so builds stay
byte-for-byte reproducible.

```
$ bt inspect hello
kind: program
target: macos-arm64
built from: hello.bt
built by: bt 2.1.0
optimisation: -O2
source: mirrored, 31 bytes inside
note: the marker is a label; use 'bt verify' to check it
```

**The marker is a label, not a proof.** Anyone can edit those bytes. `bt verify` is the check: it
reads the marker, rebuilds from the source (the one inside the file, or `bt verify FILE SOURCE` for a
stripped one) with the same target, level and mirror setting, and compares every byte. It says
`verified`, `mismatch`, or `cannot verify` and why (a file built by another version of `bt` cannot be
rebuilt the same way, a stripped file needs its source, a file with no marker has nothing to check).

**`bt same A B` never says two programs behave differently.** It puts both in a normal form
(the same names for the same things, and every optimisation pass run until nothing changes) and
compares. Equal means `identical`; anything else is `cannot tell`, because whether two programs do
the same thing is not something a compiler can decide. A stripped native program is first translated
back from machine code, so it is usually `cannot tell` against its source; a mirrored or `.btb` file
carries what it needs to be `identical`. Two files built for different targets are `cannot tell`.

## Optimisation levels

`-O0`, `-O1`, `-O2` (the default) and `-O3` go after `run` or `build`. **No level changes what a
program prints, or when and how it stops**: every level gives the same output, the same
`file.bt:line: integer overflow`, the same exit code. The test suite and the fuzzer run every program
at every level and compare.

| Level | What it does |
|---|---|
| `-O0` | only drops functions nothing calls: the code as written |
| `-O1` | folds constants, forwards copies, removes dead code and dead blocks |
| `-O2` | also copies small functions into their callers (24 instructions, 8 blocks) |
| `-O3` | a larger copy limit (48, 16); multiplies by `2^k±1` as a shift and an add and divides by a power of two without a divide; moves arithmetic that is the same on every trip out of loops; removes an overflow check when the ranges of its inputs show it cannot fail; unrolls loops of at most 8 trips known at compile time |

There is no LLVM: these are small passes over BackTape's own instruction set, so `-O3` costs a little
more compile time and makes the file bigger, and it helps most on loops of arithmetic. It cannot prove
a sum (`total + i`) stays in range, so those checks stay, and a bounds check against a list's length
stays. A `-O3` build is a normal build: `inspect` shows the level and `verify` rebuilds it at that level.

## Hyper-O: a slower build for a faster program

For a program you build once and run many times. It is an optional feature, so install it first:

```
bt feature add hypo
bt build --hypo all primes.bt
```

`all` turns on every part. You can also choose, by number or by name: `--hypo 1+2` is the same as `--hypo deep+simd`.

| Part | What it does | Helps |
|---|---|---|
| 1 `deep` | copies more functions into their callers, moves checks out of loops, divides with fewer steps | nearly every program |
| 2 `simd` | works on several numbers with one instruction | loops over lists, calculations with decimals |
| 3 `threads` | runs the trips of a loop on all processor cores | long loops that only calculate |
| 4 `memo` | a function that only calculates remembers its answers | recursion that meets the same numbers again |
| 5 `ahead` | runs a program that asks for nothing while it is built, and stores what it prints | programs that always print the same |
| 6 `cpu` | uses the wider instructions of newer x64 processors where there are any; includes `simd` | the loops of `simd`, on x64 |

**The program prints the same and stops with the same message on the same line**, whichever parts you choose. The tests
and the fuzzer compare programs with and without Hyper-O. What changes:

- The build takes longer. With `ahead` that can be 5 to 10 seconds, and more on a slow or busy computer; past
  its limit the program is built normally.
- The program can be larger, and `threads` and `memo` use more memory while it runs.
- `threads` uses all cores, so it finishes sooner but does not use less processor time.

How much it gains depends on the program: some run several times faster, some not at all. `CHANGELOGS.md` has the
measurements. `--hypo` starts from `-O3`, works with `bt build` only, and goes with every target, but WebAssembly and
`.btb` files get less out of it. `bt inspect` shows the parts, and `bt verify` rebuilds with them.

Hyper-O is in the stable releases from 2.2 on and in the nightlies, not in the betas.

## Call it from Python

Mark a function `export` and build with `--python`. The result is a real Python extension module, with
no binding code, no Python headers and no C compiler:

```
// speed.bt
export fn total(xs: [float]) -> float { sum xs }
export fn shout(s: str) -> str { upper(s) }
```

```sh
bt build speed.bt --python           # speed.abi3.so (speed.pyd on Windows)
python3 -c "import speed, array; print(speed.total(array.array('d', [1, 2, 3.5])))"
```

| In BackTape | In Python |
|---|---|
| `int`, `float`, `bool`, `str` | `int`, `float`, `bool`, `str` |
| `[int]`, `[float]` | a list, or an `array`, `memoryview` or NumPy array of 64-bit ints or doubles (`[float]` also takes float32) |
| `[[int]]`, `[[float]]` | a list of lists, or a C-contiguous 2-D array of the same (arguments only) |
| `[bool]`, `[str]` | a list |
| `int?`, `float?`, `bool?`, `str?`, `[int]?` ... (results only) | the value, or `None` |

- **Arrays are not copied.** The function reads and writes the caller's memory, so an array you pass in is
  changed in place; each row of a 2-D array is a view of it. A plain list is copied in and never changed; a list of 1,000,000 floats takes about 4 ms to go in and
  be summed, a little under Python's own `sum` and 2.5 times faster than 1.5.5, but an `array` takes 1.2 ms.
- **float32 is copied** to float64 on the way in, and copied back if the function writes to it. The same float32
  array passed for two parameters is two copies, so a write through one is not seen through the other.
- **Writing into `m[i][j]` reaches a 2-D array; replacing a whole row with `m[i] = ...` does not.** A
  function that loops `for row in m`, or keeps a row, counts as writing, so it needs a writable array.
- A slice such as `a[:, ::2]` is not C-contiguous: pass `np.ascontiguousarray(it)`.
- **Mistakes are Python exceptions.** A wrong type or argument count is a `TypeError`; a crash such as
  `index 3 is out of bounds (length 3)` is a `RuntimeError` with that text; `exit! 3` is
  `SystemExit(3)`. The module stays usable afterwards.
- **One call at a time per module.** Other threads wait for their turn, with Python's lock released.
  Inside a call, `each` still uses every core.
- **Output goes to file descriptor 1**, not to `sys.stdout`, so it can come out ahead of Python's
  own buffered output.
- **`help(speed.total)` works.** Each function carries its signature and the `//` lines directly above its
  `export fn`; the comment at the top of the file is the module's own docstring.
- A result of type `T?` (`int?`, `str?`, `[float]?` ...) comes back as the value, or `None`. It cannot
  be a parameter yet.
- Records, enums, tuples, maps, closures and deeper or other lists of lists cannot cross, and `bytes()` is refused: `bt` says so when it builds.
- Needs Python 3.11 or newer. `bt decompile speed.abi3.so` gives the source back.
- `--target` builds for other systems, as for programs.

Measured on the same Apple M5 (Python 3.15; `benches/python.py`): a call to `add(1, 2)` takes 44 ns, and
the same function through `ctypes` takes 166 ns. Summing 10 million floats in an `array` takes 4.9 ms,
against 65.9 ms for Python's `sum`. The same numbers as float32 take 18 ms, against 137 ms when turned into
a list first; as a 10,000 x 1,000 array they take 5.2 ms, against 141 ms.

## Libraries for C and everything that calls C

Build the same `export fn` functions into a `.dylib`, `.so` or `.dll`, with no C compiler (for
`.wasm`, see [WebAssembly](#webassembly)):

```sh
bt build speed.bt --lib            # libspeed.dylib (.so, or speed.dll) and speed.h
cc main.c -L. -lspeed -Wl,-rpath,. # or load it with ctypes, cgo, Rust, C#, ...
```

`-Wl,-rpath,.` lets the program find the library in the folder you start it from. Windows does not need it.

```c
int64_t total_len = 3;
double xs[] = {1, 2, 3.5};
double sum = total(xs, total_len);          /* export fn total(xs: [float]) -> float */
char *loud = shout("tape");                 /* export fn shout(s: str) -> str */
if (speed_error()) puts(speed_error());     /* NULL when the last call worked */
speed_free(loud);
```

| In BackTape | In C |
|---|---|
| `int`, `float`, `bool` | `int64_t`, `double`, `bool` |
| `str` | `const char *` in, `char *` out, both UTF-8 ending in a zero |
| `[int]`, `[float]` taken | a pointer and a length; written in place unless the header says `const` |
| `[int]`, `[float]` given | a pointer, with the length stored through the last argument |
| `str?`, `[int]?`, `[float]?` given | the same, or `NULL` when there is none |
| `int?`, `float?`, `bool?` given | `bool`: whether there is one, with the value stored through the last argument |

```c
int64_t at = 80;                            /* export fn place(xs: [int], x: int) -> int? */
if (place(xs, 3, 5, &at)) printf("found at %lld\n", (long long)at);    /* no 5: at is still 80 */
```

- A returned `str` or array is the caller's: free it with `NAME_free`.
- A call that fails returns 0 or `NULL`. `NAME_error()` then tells the thread that made it why,
  until that thread calls again. It gives `NULL` when nothing failed and there was just no value.
  `exit! 3` is the error `exit 3`; the host is never ended.
- One call runs at a time; other threads wait. `each` and `gpu each` run on the calling thread.
- An exported name cannot be one the C library uses (`free`, `write`, `exit`, ...).
- A library only defines things: top-level code other than `$` constants is refused.
  `$ bytes(n)` is memory that lasts between calls.
- Records, enums, tuples, maps, closures and other lists cannot cross, and `T?` only as a result.
- On Windows a `NAME.def` comes too, for Microsoft's linker: `lib /def:NAME.def /machine:x64` (or `arm64`).

**Decompiling.** A library does not carry its source. `bt decompile libspeed.dylib` translates the
machine code, with the same exports, into BackTape that builds back into a library:
`bt build translated.bt --lib -o libspeed.dylib`. The translation is long and builds only for the
same target. Build with `--mirror` to put the exact source inside instead.

## WebAssembly

```sh
bt build tool.bt --target wasm           # tool.wasm, a WASI program
node --no-warnings run.mjs tool.wasm     # a WASI preview1 host; tested with Node
bt build speed.bt --lib --target wasm    # speed.wasm and speed.h
```

[`tests/wasm/run.mjs`](tests/wasm/run.mjs) is a ten-line Node host for programs. Programs see the
files under the directory the host opens first. There is one thread, so `each` and `gpu each` run in
order, and `extern` reaches only WASI.

A library is called as C on 32-bit WebAssembly would be: `speed.h` is the list of its functions.
An `int` is a `BigInt` in JavaScript, a `bool` is 0 or 1, and a `str` or array is a place in the
library's memory, which `speed_alloc` hands out and `speed_free` takes back:

```js
const wasi = new WASI({ version: 'preview1' });
const module = await WebAssembly.compile(fs.readFileSync('speed.wasm'));
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
wasi.initialize(instance);
const lib = instance.exports;

const text = new TextEncoder().encode('tape\0');
const at = lib.speed_alloc(BigInt(text.length));
new Uint8Array(lib.memory.buffer).set(text, at);
const loud = lib.shout(at);                  // export fn shout(s: str) -> str
```

Errors work as in the other libraries: the call gives 0, and `speed_error()` points at why. A library
needs WebAssembly exception handling (`try_table`), which Node 26 has; that and Node's WASI are what
is tested.
[`tests/wasm/call.mjs`](tests/wasm/call.mjs) shows every kind of value.

`bt decompile` reads both. A program carries its source unless you `--strip` it, a library only with
`--mirror`; otherwise you get a translation that builds back with `--target wasm`.

## Speed and size

Apple M5, best of three, seconds. `clang -O2` is the yardstick.

| Benchmark | BackTape | clang -O2 | Python 3 |
|---|---|---|---|
| fib (recursive calls) | 0.031 | 0.015 | 0.457 |
| sieve (20 million, one byte per flag) | 0.084 | 0.125 | 1.957 |
| mandelbrot (floats) | 0.111 | 0.076 | 5.896 |
| string building | 0.014 | | 0.037 |
| parallel sum | 0.180 | 0.296 (one thread) | |

So: about twice the time of optimised C on call-heavy code, about 1.5 times on float loops, level or ahead
on the sieve, and ahead where it can use more cores. The checks that stop integer overflow cost almost
nothing here (`fib` went from 0.030 to 0.031 s); `sieve` got faster, 0.178 to 0.084 s, since `[bool]` is a
byte per flag (its peak memory fell from 430 MB to 55 MB, and 22 MB when the list is built whole).
Building a "hello" takes 3 ms (clang: 32 ms). The compiler is under 2 MB with no dependencies. Since 1.8, dividing by a
constant uses a multiplication instead of the divide instruction.

A stripped "hi" is 2 KB as WebAssembly, 1.4 KB on Linux x86-64, 1.5 KB on Linux arm64, 3 KB on Windows, 8.5 KB on Intel
macOS and 33 KB on Apple silicon (mostly page padding and the signature). Run `benches/run.sh`.

## Limits

- GPU execution is Metal on an Apple-silicon Mac, and Vulkan on Linux with `bt feature add vulkan`. Elsewhere
  `gpu each` runs on the CPU. The Vulkan program (`bt-feature-vulkan`) is started by the compiled program for a
  loop of 65536 items or more, and needs a Vulkan driver with 64-bit integers (`shaderInt64`); with no helper,
  no driver, or any error, the loop runs on the CPU and gives the same numbers. Set `BT_VULKAN_HELPER` to the
  path of a helper to use that one for every loop size. `bt shader` gives you the WGSL (`--spirv`: the Vulkan
  listing); there is no built-in WebGPU runtime. Only loops over `int` lists (and `bool` lists) get a shader:
  a GPU has 32-bit floats and BackTape's are 64-bit, so a float loop would give other answers on the GPU
  than on the CPU. Such a loop runs on the CPU, and `bt shader` says why for every loop that does.
- Whole numbers stop at the 64-bit edge (see **Maths**), and the check costs between nothing and 20% on code that
  is all arithmetic (`fib(35)` 30 → 31 ms on a quiet machine, 96 → 116 ms on a busy one). `// bt: wrapping`
  turns it off for a file.
- `sin`, `cos` and `tan` give `nan` for `|x|` of 1e15 or more. `int(x)` of a float too big for an `int`
  gives the largest or smallest `int` rather than stopping.
- Text is bytes: `len`, `find`, `slice`, `s[i]` and `ord` count and read bytes, `chr(n)` makes the one
  byte `n mod 256`, and `upper` and `lower` change only `a` to `z`. `for c in s` gives whole characters.
- Functions calling each other can go about a million deep for a small one, and 500,000 under
  `bt run --interpret`; past that the program stops with `recursion is too deep`, naming no line.
  Inside `each` each thread has a stack of its own, of 16 MB (64 MB on Windows). So on macOS it is about a
  quarter of that, on Linux with its usual main stack of 8 MB about twice as much.
- A `[bool]` takes one byte per item, other lists eight. A list built with `push` grows by copying, and
  the old copy stays until its block ends, so a 20-million `push` sieve peaks at about 55 MB; a list made
  whole (`each i in 0..n -> true`) takes 21.8 MB.
- `bt check` reports every mistake in function bodies and top-level statements, but a mistake in a
  `type`, `enum` or a function's header, or in the text itself, ends the list there.
- Python: a result can be `T?` but a parameter cannot. A `[bool]` list crosses as a list only.
- Files read by `lines!` and `chunks!` come back a piece at a time, but `read!` and `lines(text)` still
  hold everything. A file cannot be stored, returned, or used inside a closure or an `each` body; see
  **Files, a piece at a time**.
- Memory is given back at the end of a rewind block, and after each trip of a loop that makes text, if only text,
  numbers and bools leave the trip and no text from outside grows with `+=`. The compiler has to be sure of that: a
  loop keeps its text until the block around it ends if it can call itself again, or if it calls a closure, a
  function of another library, or a function that stores a list, map, record or closure. A list that keeps growing
  keeps its old copies until its block ends: 100 million pushes use about 1.8 GB.
- Closures cannot do I/O.
- `==` looks inside lists, maps, records, tuples and enums. Functions and files cannot be compared, and
  `<` is for numbers and text only.
- A `$` constant cannot be written through its own name. Another name for it can: after
  `ys := cubes`, `push(ys, 1)` changes what every function reads. `copy` it first.
- There is no BackTape package registry: `import` takes files you have, files in a public GitHub
  repository, or crates added with `bt add`.
- The translators read a part of Rust, C and C++. Not translated, among others: `unsafe`, trait
  objects, threads, `async`, C pointers used as pointers, C++ exceptions, `virtual` and inheritance,
  `union`, `goto`, `float`. `u64` and `usize` stop at 2^63. C and C++ are tested with the Clang on
  GitHub's macOS, Linux and Windows machines; a much older or newer one may refuse more.
- Module names are shared by the whole program. A fetched `util` and your own `util.bt` collide; rename
  yours.
- `remove` from a map moves every later entry, so removing many keys from a big map is slow.
- On systems with no code generator (32-bit, BSD, RISC-V) `bt run` interprets. Untested there.
- WebAssembly: how deep calls may go is the host's to say, about 5,000 in Node by default (native
  programs go far deeper), and running out is the host's `RangeError`, not a BackTape message.
  `node --stack-size=8000` goes further.
- A `--polyglot` script unpacks a program into a cache folder and runs it. Some antivirus tools
  object to that.

## Building from source

```sh
git clone https://github.com/BackTape-Language/backtape
cd backtape
cargo build --release
cargo test --release
python3 tests/fuzz.py 0 200     # random programs: interpreter vs compiled vs decompiled
web/build.sh && node tests/web.mjs   # the browser page (rustup target add wasm32-wasip1)
```

## Licence

BSD 3-Clause.
