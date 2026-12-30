## Newlog for 2.2.0-beta.1

What is new in this beta that is not in the stable release (2.1.0), one section per feature.
The README says how to install a beta. Installing the stable release again takes you back.

**Not in this beta: Hyper-O.** The changelog of 2.2.0 describes it, but it comes with the stable release. Here
`bt feature add hypo` and `bt build --hypo` only say so. The nightlies have it.

### Easier ways to write things

- **What it is:** forms that people try first now work, so there is less to look up.
- **How to use it:**

  ```
  names := ["Ada", "Bo", "Cy"]
  for i, name in names { print! "{i}: {name}" }     // the position and the value
  print! names[1..]                                 // a part of a list or a text
  board := [[0; 3]; 2]                              // two separate rows of three zeros
  match "add" { "add", "+" => print! "adding"
    else => print! "what?" }                        // match on text
  xs := [3, 1, 2]
  sort(xs, fn(a, b) { a > b })                      // largest first; no types needed
  ```

  New functions: `reverse`, `replace`, `starts_with`, `ends_with` and `exists!`. `input! "Name? "` asks first.
- **Risks found in testing:** arms of a `match` on one line whose value is a name were read as a call. Fixed. Still
  open, also in 2.1.0: on one line, an arm that starts with a negative number after an arm that ends with a name
  (`1 => n  -1 => 9`) is read as `n - 1`, and you get an error. Put each arm on its own line.
- **If you use it:** a program that has its own function with one of the new names keeps using its own. A program with
  the new forms does not run on 2.1.0, so do not use them in something you share with people on the stable release.

### Messages that say what to write instead

- **What it is:** when you write something from another language, such as `let x = 5`, `elif`, `n++` or `xs.length`,
  the error says how BackTape writes it. A mistyped name gets "did you mean".
- **How to use it:** nothing to do.
- **Risks found in testing:** none that changes a program. `y := x++` and `x[0]++` do not get the special help yet.
- **If you use it:** a script that compares the exact text of error messages may need a change.

### Tryouts

- **What it is:** `bt tryout` runs a program that can read and print, but cannot change anything on your computer.
- **How to use it:** `bt tryout FILE`. With `--beta` or `--nightly` it uses that channel's `bt`, which
  `bt setup tryout beta` or `bt setup tryout nightly` installs next to yours.
- **Risks found in testing:** `extern`, `syscall!`, and `rust!` or `c!` blocks in imported files were not refused early or
  clearly. All of them are refused now, before anything runs.
- **If you use it:** a tryout can still read every file that you can read, and print it. Do not send the output of a
  program you do not trust to anyone. Nothing in your own code changes. `bt setup tryout remove beta` takes it off.

### The graphics card on Linux

- **What it is:** `gpu each` can run on the graphics card on Linux, through Vulkan. Until now only Macs could.
- **How to use it:** `bt feature add vulkan`, then build as always. Loops of 65,536 items or more use it.
- **Risks found in testing:** results could be read before the card had finished handing them over, and the first
  Linux build of the helper could not load the system's Vulkan library. Both are fixed. The automatic
  tests use a software driver, so real cards are less tested.
- **If you use it:** without a suitable card or driver the loop runs on the processor and gives the same numbers.
  `bt feature remove vulkan` goes back to that.

### Faster programs and builds

- **What it is:** a function that often returns early costs less: `fib` takes 25% fewer processor cycles at `-O3` on
  Apple Silicon. `-O3` builds are faster when a program has many loops: about three times for one example.
- **How to use it:** nothing to do.
- **Risks found in testing:** none. The tests and thousands of random programs give the same output at every level.
- **If you use it:** built files are not byte for byte the same as those of 2.1.0. `bt verify` needs the version that
  built the file.

### Loops that make text use less memory

- **What it is:** each trip of a loop now frees the text it made. A program that counts 400,000 words needs 1.2 MB
  instead of 27 MB. It works where only text, numbers and bools leave the trip.
- **How to use it:** nothing to do. Loops that store lists, maps, records or closures, that grow a text with `+=`,
  that can call themselves again, or that call closures or functions of other libraries work as before.
  With `[< ... >]` around its body such a loop frees its text too, but then it stores copies.
- **Risks found in testing:** none. Random programs give the same output with and without it.
- **If you use it:** the speed is about the same.

### One message when threads stop together

- **What it is:** when several threads of an `each` loop stopped at the same moment, their messages were mixed or came
  twice. Now the first one writes its message and ends the program.
- **How to use it:** nothing to do.
- **Risks found in testing:** none.
- **If you use it:** which of the threads is first can still change from run to run.

### Text that grows inside `each`

- **What it is:** a function that makes text with `+=` and is called from an `each` ran on several threads, which used
  the same memory at once. The program gave wrong results, said "out of memory" or crashed. Now it runs on one thread.
- **How to use it:** nothing to do. In 2.1.0, write `s = s + "..."` instead of `s += "..."` in such a function.
- **Risks found in testing:** none.
- **If you use it:** such an `each` can take longer than before, because one thread does all of it.

### Endless recursion inside `each`

- **What it is:** a function that calls itself without end inside an `each` loop crashed the program without a message.
  Now the program says "recursion is too deep", as it does outside `each`.
- **How to use it:** nothing to do.
- **Risks found in testing:** none.
- **If you use it:** on macOS a function can go less deep inside `each` than outside, because each thread has a smaller
  stack than the main one. On Linux it can go deeper, on Windows about as deep.
