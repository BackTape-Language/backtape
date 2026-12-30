# Each trip of a loop frees its own text

Status: approved on 2026-12-30 and built (`src/trips.rs`). Ruled on 2026-12-21 that the compiler shall do this; this is the short design that ruling asks for.

## Why

`"item {i}"` makes new text on every trip of a loop, and nothing frees it until the rewind block around the loop ends. Measured on an M5, peak memory:

| Benchmark | C | Today | Rewind on each trip | The same, and map keys copied only when new |
|---|---|---|---|---|
| `words` | 1.3 MB | 27.3 MB | 14.5 MB | **1.2 MB** |
| `strings` | 4.7 MB | 43.5 MB | **33.9 MB** | 33.9 MB |

The two right columns come from rewind blocks written by hand, so they are what the compiler can reach. Time: `words` 9% fewer cycles, `strings` 5% more.

`strings` cannot get near C. It keeps 300,000 texts in a list and then splits them into a second list. The C program writes them into one buffer and keeps none.

Copying a key only when it is new is a change of its own. It changes no rule and is already built.

## What changes for a user

Nothing but the memory. The output, the messages and the order of everything stay the same. No new syntax. A loop that does not qualify works as it does today.

## The rule

The compiler puts a rewind block around the body of a `for` or `while` loop when all of this is true:

1. **The body makes text**, itself or in a function it calls. Other loops would pay for nothing.
2. **Only text, numbers and bools leave a trip.** To leave is to be assigned to a variable from outside the loop, pushed or put into a list, map or record, or returned. What leaves is copied, and nobody can notice a copy of text, because text never changes.
3. **The loop cannot be reached from its own body.** Rewind blocks go at most 4,000 deep, so a function that calls itself could stop where it works today.
4. **It is not inside an `each` that runs on several cores.** Such a body makes no text today, so this costs nothing.

5. **No text from outside grows in it**, as in `out += "{i},"`. Added while building: `+=` makes the whole text again, and copying it out of the trip would do that work twice, to free one small piece.

Lists, maps, records and closures may not leave. They can change later, and then a copy shows:

```
outer: [[int]] := []
for i in 0..2 { xs := [i]; outer.push(xs); xs.push(9) }
print! outer      // [[0, 9], [1, 9]], but with a copy [[0], [1]]
```

They may be made and used inside a trip, and are freed with it.

## How it knows

By type, not by following values. For each function: does it store a list, map, record or closure into something, or can it reach a function that does? If so, no loop that calls it qualifies. This refuses some loops that would be fine, such as one that calls a function with a list of lists of its own. It never accepts a wrong one. Unknown means no.

## Tests

- Programs with every way out of a trip (assign, push, map, field, `return`, `break`, `continue`, an open file) print the same with the rule on and off, at each level and in the interpreter.
- The example above, a function that calls itself 4,500 times through a loop, and `each`.
- The random programs get loops that make text. Each runs twice, once with a list of lists that grows, which switches the rule off, and compares the two. All levels follow the rule, so comparing levels would show nothing.
- `words`, and loops that make over 40 MB of text, run in 8 MB on Linux, checked in CI. `strings` is measured by hand (43.5 MB before, 34.0 MB now): the limit of the system counts memory that is reserved, and there both versions are alike.
- No benchmark that makes no text changes by a byte.

## Left out

- A list of free blocks for text. With this rule it gains little, and it costs time in every program.
- Records and lists that leave a trip but provably never change afterwards. Possible later.
