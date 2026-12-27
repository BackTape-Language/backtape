# BackTape 2.2: easier to write

Status: the owner approved the list of changes on 2026-12-27. This text is for approval before building.

## Intent

Six small programs were written the way a newcomer would write them, and none compiled at first. These changes
make the obvious way work, or make the message say what to write instead.

## Rules

- Every program that works today keeps working and prints the same.
- A function in the program with the name of a new built-in one wins, as it does today.
- Everything works at every `-O` level, on every target and in the interpreter.
- `bt fmt`, `bt lsp` and the editor files know the new forms.
- `bt decompile` gives correct code. It may use the older, longer form.

## 1. Loops with two names

```
for i, x in xs { print! "{i}: {x}" }          // place and element
for name, score in scores { ... }             // key and value of a map
for i, c in "tape" { ... }                    // place and character
```

- Places start at 0. In text, the place is where the character starts, so `text[i..]` begins with it.
- Changing the list or map during the loop does what it does in a loop with one name.
- For a list of tuples, the names are still place and element: `for i, p in pairs { a, b := p }`.
- A range has no second name: `for i, n in 5..9` is an error that says so.

## 2. `match` on text

```
match cmd { "add" => add!()  "list", "ls" => show_all!()  else => print! "what?" }
```

- The whole text must be equal, with capitals counting. `{x}` inside an arm is an error.
- One `match` is over numbers, names or text, never a mix. The same text twice is an error.
- `else` is needed when the `match` gives a value.

## 3. Filled lists and slices

```
row := [0; 5]                  // [0, 0, 0, 0, 0]
grid := [[0; 9]; 9]            // nine separate rows
rolls := [random!(6); 3]       // three rolls
xs[1..3]   xs[1..]   xs[..3]   // a copy of that part; for text too
```

- The value is worked out again for every place. So the rows of `grid` are separate lists, unlike in Python's `[[0] * 9] * 9`. `[row; 3]` with an existing list is three times the same list, as `push` would give.
- A simple value is filled in one go, which is faster than a loop of `push`.
- A length below zero stops the program with a message and the line.
- A slice is `slice(xs, 1, 3)` in a shorter form, with the same checks. It cannot be assigned to.

## 4. Short functions

```
sort(xs, fn(a, b) { a > b })
big := filter(xs, fn(x) { x > 10 })
```

- Types may be left out where a function is given to something that already says which types it wants. The result type follows from the last expression.
- Elsewhere the types stay needed, and the message says so: `f := fn(a) { a }`.
- Some types may be written and others left out.

## 5. Missing functions

| Function | Gives |
|---|---|
| `reverse(xs)`, `reverse(text)` | a new list or text, back to front; text by characters |
| `replace(text, old, new)` | the text with every `old` changed; an empty `old` changes nothing |
| `starts_with(text, part)`, `ends_with(text, part)` | `true` or `false` |
| `exists!(path)` | whether there is a file or folder |
| `input!("Name? ")` | prints the question without a new line, then reads a line |

`sort` changes the list itself, while `reverse` gives a new one. Text cannot be changed in place, and one name
should not do two different things.

## 6. Clearer errors

| Written | The message adds |
|---|---|
| `let x = 5`, `const W = 20` | write `x := 5` |
| `elif` | write `else if` |
| `def f(a)` | write `fn f(a: int)` |
| `if true:` | a block goes in `{ }` |
| `null`, `None` | how BackTape writes a missing value |
| `True`, `False` | write `true`, `false` |
| `'a'` | text goes in `"` |
| `xs.length`, `xs.len` | write `len(xs)` |
| `cuont` for `count` | did you mean `count`? |
| `n++` | write `n += 1` |
| a mistyped command | one line and the closest command, not the whole help |

## Not in this version

`1..=3`, steps in ranges, `x in xs`, `m["a"] += 1` on a missing key, default parameters, padding in text, text over
several lines, `p.0`, `env!`, `bt watch`, `bt eval`. They stay on the list for later.

## Approaches

- **New forms become existing ones while reading the program** (chosen for loops, slices and `match` on text). The rest of the compiler does not change, so every target gets them at once.
- **New instructions for each form.** Faster in a few cases, at the cost of work in each back end. Only filling a list is worth it.

The new functions are written in BackTape, in `src/prelude.bt`, like most of the present ones. `exists!` needs the system.

## Testing

- For each form: a program that uses it, its edges (empty list, empty text, last place, length 0 and below), and each error message.
- The programs from the tryout are written again in their first form and must now compile.
- The program generator of the fuzzer learns the new forms.
- All programs in `tests/programs` and `examples` print the same as before.

## Order

Errors, functions, loops, `match`, slices and filled lists, short functions. Each is small enough to be checked by itself.
