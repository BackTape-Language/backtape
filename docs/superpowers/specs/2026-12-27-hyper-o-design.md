# Hyper-O: slower builds, faster programs

Status: approved by the owner, 2026-12-27. Parts 4 to 8 were added the same day: the owner approved the list,
the order and this text.

**Changed on 2026-12-29:** 2.2 ships with six parts: 1, 4, 5, 6, 7 and 8. Parts 2 and 3 were measured first, as planned
below, and the owner dropped them from 2.2. Part 2: what a practice run gains in C comes from copying calls, and a fixed
rule in part 1 gets the same. Part 3: over 51 programs only 12 small patterns were right for every input, and using them
changed the times by -2% to +3.4%. The six are numbered 1 to 6 since then: 1 `deep`, 2 `simd`, 3 `threads`, 4 `memo`, 5 `ahead`, 6 `cpu`; the text below
still has the old numbers. In place of part 3, part 1 learned which numbers are
never negative. The beta of 2.2 has no Hyper-O; nightlies and the stable release have it.

## Intent

Hyper-O (Hyper Optimisation) is the headline of BackTape 2.2. A normal build takes about 10 ms, which leaves no time for expensive ideas. Hyper-O is for the build you make once and run many times: it may take seconds, or a minute, to make a faster program.

It is optional twice: it is a feature install, so the normal `bt` stays small, and it is a flag, so nobody gets a slow build by surprise.

## What people see

```
bt feature add hypo                          install it once
bt build --hypo 1 FILE                       deeper optimiser
bt build --hypo 1+2 FILE -- ARGS < INPUT     parts 1 and 2, with a sample to practise on
bt build --hypo all FILE -- ARGS < INPUT     everything
```

| Part | Name | What it does |
|---|---|---|
| 1 | Deeper optimiser | Stronger passes over the whole program |
| 2 | Learn from a run | Runs the program on a sample, then builds it around what it saw |
| 3 | Search | Tries very many instruction combinations for small, busy pieces |
| 4 | `simd` | One instruction works on several numbers at once |
| 5 | `threads` | Splits a loop over all processor cores |
| 6 | `memo` | A function that only calculates remembers its answers |
| 7 | `ahead` | Runs what needs no input while building, and stores the result |
| 8 | `cpu` | Adds versions for newer processors and picks one when the program starts |

- **Names.** `hypo` and `hypero` both work, for the feature and for the flag. Messages and documents say `hypo`.
- **Choosing parts.** Any combination, in any order, by number or by name: `1`, `4+5`, `simd+threads`, `1+memo` or `all`. Parts 1 to 3 have names too: `deep`, `learn` and `search`.
- **`&` needs quotes.** In a shell, `&` means "run this in the background". Typed without quotes, `--hypo 1&2 FILE` runs `bt build --hypo 1` with no file, then a command called `2`. So the documents use `+`. `"1&2"` in quotes is accepted, and the error for a missing file after `--hypo` mentions the quotes.
- **A choice is required.** `--hypo` with no parts is an error that lists them.
- **Starts from `-O3`.** `--hypo` with an `-O` flag is an error.
- **Only `bt build`.** `bt run` and `bt check` are for quick turns. `--hypo` works with every target and with `--btb`, `--lib`, `--python` and `--polyglot`.
- **Not installed.** The error says to run `bt feature add hypo`.

## Constraints

- **Same results.** A program prints the same things and stops at the same errors, on the same line, with any combination of parts. No fused multiply-add, because it changes the last digits of decimal results.
- **No LLVM and no dependencies.** All of it is our own Rust. The sources in `Reference/` are read for ideas; no code is copied.
- **The same build twice gives the same bytes.** `bt verify` rebuilds a program and compares it. Every limit in Hyper-O is therefore a count of steps, never a time, or a slower computer would build a different program.
- **Normal builds do not change**, in speed or in output.
- **Memory may grow, within a fixed limit.** Parts 5 and 6 use more memory. The limit is a constant in the program, not a share of the computer's memory.
- arm64 and x64 behave the same, and the six CI jobs pass.

## Goals

The ceiling was measured on 2026-12-27 on macOS arm64 by writing each program in C with BackTape's safety checks and building it with clang `-O3`. The computer was not idle, so only the ratios count.

| Program | `bt -O3` | Checked C | Possible saving | Goal for part 1 |
|---|---|---|---|---|
| `sieve` | 447 | 313 | 30% | 15% |
| `fib` | 151 | 120 | 21% | 10% |
| `mandel` | 602 | 475 | 21% | 10% |
| `collatz` | 794 | 663 | 16% | 8% |

(Millions of cycles. The goal is about half of the possible saving.)

**Correction, 2026-12-27.** The row for `sieve` is wrong. The C program started from memory that is already
zero, while the BackTape program fills its list with 20 million calls of `push`. That fill is about 100 of its
269 million cycles, and no loop pass changes it. Written by hand, the loop that crosses numbers off goes from
94 to 83. A goal of 15% for this program cannot be reached with loop passes alone.

**Parts 2 and 3 have no goal yet, because their ceilings are not measured.** Four of six estimates in phase 1 of the speed work were wrong, so each part starts with a hand-made experiment that shows what it could gain. If the experiment shows little, the result is reported to the owner before the part is built.

### Parts 4 to 7, and filling a list

Measured on 2026-12-27 on an M5, best of five runs. The bold versions were written by hand in C and print the same
answers. Starting a program takes about 6 ms of every time below.

| Program | `bt -O3` | Bold version | Uses |
|---|---|---|---|
| `mandel` | 112 ms | 24 ms | `simd` |
| `mandel` | 112 ms | 9.5 ms | `simd+threads` |
| `collatz` | 163 ms | 30 ms | `threads` |
| copying between lists | 55 ms | 17 ms | `simd` |
| adding up a list | 36 ms | 28 ms | `simd` |
| `fib` | 22 ms | 7 ms | `memo` |
| `sieve` | 64 ms | 39 ms | filling a list at once, in part 1 |

These are ceilings. The goal for each part is half of the saving on the programs it is meant for. `collatz` without
its unpredictable jump was 10% slower, so that idea is dropped. Part 8 is not measured yet.

Build time for a program the size of the benchmarks: part 1 under a second; part 2 adds the practice run; part 3 up to about a minute.

## Not goals

- A rewrite of the whole middle end to SSA form, or a just-in-time compiler.
- A program that only runs on the computer that built it. It must run on every computer of its target, so part 8 always keeps a version for the oldest one.
- Failure even if it works: a faster program whose output or stop message changed.

## Approaches

- **A. Deeper optimiser.** Helps every program; the most code.
- **B. Learn from a run.** Helps programs with many branches; needs a good sample.
- **C. Search.** Can find surprising tricks; slow, and gains little over a whole program.

The recommendation was A for 2.2 and B in 2.3. The owner chose all three, as parts 1, 2 and 3 that people pick from.

## Part 1: deeper optimiser

In this order, each measured by itself:

1. **Range checks out of loops.** Prove once, before the loop, what is now checked on every trip. Built.
2. **Filling a list at once.** A loop that only pushes one unchanging value a known number of times becomes one reservation and one fill. It must stop in the same way when memory runs out.
3. **Recursion into loops**, only where it is proven that the program stops in exactly the same cases. (Was item 7.)
4. **Many equal forms.** Keep every equivalent form of a calculation side by side and pick the cheapest at the end. This is the idea of an e-graph, from egg and Cranelift.
5. **Better instruction order and register choice.**

Dropped: unrolling with a count known only at run time. By hand it took the inner loop of `sieve` from 86 to 83
million cycles together with better jumps and held constants, and four trips at a time added nothing.

Read: LLVM, Polly, Cranelift, regalloc2, egg, egglog.

## Part 2: learn from a run

1. `bt` builds the program with counters and runs it once with the arguments after `--` and the input it was given.
2. It rebuilds with the counts: busy paths are laid out in a straight line, busy calls are copied in, and rare paths move out of the way.

- **The practice run is a real run.** If the program writes files or uses the network, so does the practice run. `bt` prints a line before it starts, and the help and README say so.
- **No sample given.** The program runs with no arguments and empty input, and `bt` says so. It never waits for typing.
- **The practice run fails or stops with an error.** The build stops and says why. Nothing is written.
- **Building for another computer.** Preferably the counting run uses the interpreter, which works for any target. The builder first checks that the counts fit the target's own code, and that programs with C inside can be counted. Where they cannot, part 2 refuses with a clear message.
- **`bt verify`.** The counts are stored in the program beside its source, so a rebuild does not need the sample. `--strip` leaves both out.

Read: BOLT.

## Part 3: search

1. Pick small pieces of plain calculation. With part 2 on, the busiest ones; otherwise the ones in the innermost loops.
2. Try other combinations of instructions, cheapest first, and throw out those that give a wrong answer on test values.
3. **Prove** that a survivor is right for every input. A piece that cannot be proven within the step limit keeps its old code.

Souper and Alive2 hand the proof to an outside solver. BackTape has no dependencies, so it needs a small prover of its own. This is the riskiest item in Hyper-O: multiplication is hard to prove, and such pieces will often be left alone. The experiment for part 3 covers the prover too.

Read: Souper, Alive2.

## Part 4: `simd`

- It uses only what every computer of the target has: NEON on arm64 and SSE2 on x64. That is two whole numbers or two decimals at a time, and more for smaller values. WebAssembly keeps its normal loops.
- **Loops.** Innermost loops over lists that calculate each element by itself, and loops that add up, count, or find the smallest or largest whole number.
- **Whole numbers can overflow.** The loop does a batch, collects "something overflowed" along the way, and looks once at the end of the batch. If something did, it does that batch again one by one, so the program stops at the same line with the same values. A batch therefore must not change a list that it reads from.
- **Decimals.** Each number is calculated with the same operations in the same order. Adding up a list of decimals stays one by one, because another order gives other last digits.
- **`while` loops in a loop**, as in `mandel`: several outer trips run side by side until all are finished. This is the hardest case, so it comes last.

Read: LLVM's loop vectoriser.

## Part 5: `threads`

- BackTape already runs `each` on all cores. This part does the same for a plain `for` loop when it can prove that no trip needs another trip.
- **Allowed:** calculating, reading lists nobody changes, writing element `i` of a list on trip `i`, and one total, count, smallest or largest whole number, put together in order at the end. "The best so far and where it was", as in `collatz`, counts as one of these; the first one found wins, as today.
- **Not allowed:** printing, files, changing a map, `push`, or `break`. Such a loop stays as it is.
- **Stopping.** If trips on several cores would stop the program, the one that comes first in the normal order decides the message.
- **Small loops** stay on one core. The program decides from the number of trips, because starting threads costs more than a short loop.
- It uses more processor time in total: `collatz` finished 5.5 times sooner with 24% more cycles.

## Part 6: `memo`

- For a function that only calculates with numbers, and calls itself at least twice. Others gain too rarely.
- The answers go into a table of a fixed size. A full table forgets old answers. A function that seldom finds its answer there stops looking after a fixed number of calls.
- **Stopping.** A program that runs out of stack must still do so. Remembering must not make a function use more stack than before.
- In a loop on several cores, each core has its own table.
- A patent on a related idea (US 9207923) is shown by Google Patents as expired for unpaid fees.

## Part 7: `ahead`

- While building, `bt` runs the program in its interpreter until the first thing it cannot know: input, arguments, files, the clock, random numbers or the network. What was printed and what is in memory at that point is stored, and the program starts from there.
- The first version handles a program that never asks for anything: it becomes its output and its exit code. Starting in the middle, with lists and maps already filled, is the second step.
- **A limit on steps**, about ten seconds of work on this Mac, and a limit on the size of the output and memory. A program that reaches a limit is built normally, and `bt` says so.
- **A program that stops with an error** stops with the same message, line and exit code.
- C, C++ or Rust inside a program cannot be run ahead, so such a program is built normally.
- `bt inspect` says that the result was worked out while building. Benchmarks of programs built this way say so too, because they measure nothing but starting.

## Part 8: `cpu`

- Busy loops from part 4 get extra versions. On x64 that is AVX2, for four numbers at a time. The program asks the processor once when it starts and picks a version.
- All versions give the same results, so no version uses fused multiply-add.
- The experiment needs an Intel or AMD computer; the CI runners are the first place to try. If AVX2 gains little there, the part is reported and dropped.

## Order when parts are combined

Run ahead (7), then the practice run (2), the deeper optimiser using its counts (1), remembered answers (6), loops over cores (5), loops over several numbers (4 and 8), search on what is left (3), and last the layout of busy paths (2).

## Shipping

- It follows `windows-arm64`: a Cargo feature, and a second `bt` with it switched on, released as `bt-feature-hypo-TARGET`. The normal `bt` hands the command over to it.
- The hypo copy also has `windows-arm64` switched on. Otherwise `--hypo 1 --target windows-arm64` would need two copies at once.
- `bt verify` hands over as well when a file was built with Hyper-O.
- `bt inspect` shows the parts, for example `optimisation: -O3, Hyper-O 1+2`.
- The parts are stored apart from the `-O` level, because `bt` treats a level above 3 as damage. A `.btb` built with Hyper-O must still run on a `bt` without it.
- `bt decompile` keeps working on programs that carry their source. For a stripped one it gives correct code or refuses clearly, never wrong code.

## Testing

- Every example, test and benchmark program is built with each part alone, with `all`, and with a changing sample of the other combinations, and must print and stop exactly as at `-O0`.
- The fuzzers run with the combinations too, and arithmetic is tested at the smallest and largest numbers.
- The prover is tested with wrong rewrites that it must refuse.
- One test builds the same program twice and compares the bytes; one runs `bt verify` on each part and on `all`.
- Loops on several cores run with one core, two cores and all cores, many times, and must give the same result. Overflow is placed at every position of a batch.
- In CI the added checks take about a minute, split over jobs. Longer runs go to the nightly.

## Order and dates

Filling a list, `simd` (4), `memo` (6), `ahead` (7), `threads` (5), `cpu` (8), the rest of part 1, then parts 2 and 3. The language changes of 2.2 come before all of these. Each is its own pull request into `main`. The first few are meant for 2.2 and the others for 2.3. The dates of the 2.2 design stand: beta on 15 January, stable on 1 February. The 28 January rule stands too: a part that is not safe by then moves to 2.3. In that case choosing it says that this version does not have it, and `all` means every part the version has.

This document replaces phase 2 (items 7 to 9) of the 2.2 design, and its speed goals.

## Left to the builder

- Where the parts and the counts are stored in a built file.
- The size of each step limit, set from the build times above, and of the tables in part 6.
- How the prover works, within the rule that anything unproven is thrown away.
