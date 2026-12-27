# Hyper-O: slower builds, faster programs

Status: approved by the owner, 2026-12-27. Nothing in this document is built yet.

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

- **Names.** `hypo` and `hypero` both work, for the feature and for the flag. Messages and documents say `hypo`.
- **Choosing parts.** Any combination, in any order: `1`, `2`, `3`, `1+2`, `1+3`, `2+3`, `1+2+3` or `all`.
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

Build time for a program the size of the benchmarks: part 1 under a second; part 2 adds the practice run; part 3 up to about a minute.

## Not goals

- Running loops on several values at once (vector instructions), a rewrite of the whole middle end to SSA form, or a just-in-time compiler.
- Using instructions that only the building computer has. The program must run on every computer of its target.
- Failure even if it works: a faster program whose output or stop message changed.

## Approaches

- **A. Deeper optimiser.** Helps every program; the most code.
- **B. Learn from a run.** Helps programs with many branches; needs a good sample.
- **C. Search.** Can find surprising tricks; slow, and gains little over a whole program.

The recommendation was A for 2.2 and B in 2.3. The owner chose all three, as parts 1, 2 and 3 that people pick from.

## Part 1: deeper optimiser

In this order, each measured by itself:

1. **Range checks out of loops.** Prove once, before the loop, what is now checked on every trip. (Was item 8 of the 2.2 design; its rule about counters that go up by one still applies.)
2. **Unrolling with a count known only at run time.** (Was item 9.)
3. **Recursion into loops**, only where it is proven that the program stops in exactly the same cases. (Was item 7.)
4. **Many equal forms.** Keep every equivalent form of a calculation side by side and pick the cheapest at the end. This is the idea of an e-graph, from egg and Cranelift.
5. **Better instruction order and register choice.**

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

## Order when parts are combined

Practice run (2), then the deeper optimiser using its counts (1), then search on what is left (3), then the layout of busy paths (2).

## Shipping

- It follows `windows-arm64`: a Cargo feature, and a second `bt` with it switched on, released as `bt-feature-hypo-TARGET`. The normal `bt` hands the command over to it.
- The hypo copy also has `windows-arm64` switched on. Otherwise `--hypo 1 --target windows-arm64` would need two copies at once.
- `bt verify` hands over as well when a file was built with Hyper-O.
- `bt inspect` shows the parts, for example `optimisation: -O3, Hyper-O 1+2`.
- The parts are stored apart from the `-O` level, because `bt` treats a level above 3 as damage. A `.btb` built with Hyper-O must still run on a `bt` without it.
- `bt decompile` keeps working on programs that carry their source. For a stripped one it gives correct code or refuses clearly, never wrong code.

## Testing

- Every example, test and benchmark program is built with all seven combinations and must print and stop exactly as at `-O0`.
- The fuzzers run with the combinations too, and arithmetic is tested at the smallest and largest numbers.
- The prover is tested with wrong rewrites that it must refuse.
- One test builds the same program twice and compares the bytes; one runs `bt verify` on each combination.
- In CI the added checks take about a minute, split over jobs. Longer runs go to the nightly.

## Order and dates

Part 1, then part 2, then part 3, each as its own pull requests into `main`. The dates of the 2.2 design stand: beta on 15 January, stable on 1 February. The 28 January rule stands too: a part that is not safe by then moves to 2.3. In that case choosing it says that this version does not have it, and `all` means every part the version has.

This document replaces phase 2 (items 7 to 9) of the 2.2 design, and its speed goals.

## Left to the builder

- Where the parts and the counts are stored in a built file.
- The size of each step limit, set from the build times above.
- How the prover works, within the rule that anything unproven is thrown away.
