export default {
  Hello: `print! "hello"
name := "tape"
print! "{name} has {len(name)} letters"
`,
  Rewind: `// [< ... >] frees everything made inside, except the result
total := [<
    nums    := each n in 0..10000 -> n % 100
    squares := each n in nums -> n * n
    sum squares
>]
print! total
`,
  "Compile time": `// $ runs ordinary code while compiling
fn fib(n: int) -> int { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }

answer := $ fib(25)
print! answer
`,
  "Missing values and enums": `enum Shape { Circle(float), Rect(float, float), Empty }

fn area(s: Shape) -> float {
    match s {
        Circle(r) => 3.14159 * r * r
        Rect(w, h) => w * h
        Empty => 0.0
    }
}

for s in [Shape.Circle(1.0), Shape.Rect(2.0, 3.0), Shape.Empty] {
    print! "{s} covers {area(s):.2}"
}

// not a number gives none, not a crash
for word in words("12 x 30") {
    match int(word) {
        none => print! "{word}: not a number"
        n => print! "{word}: {n * 2}"
    }
}
`,
  "Types and closures": `type Song { title: str, plays: int }

fn top<T>(xs: [T], score: fn(T) -> int) -> T {
    best := xs[0]
    for x in xs { if score(x) > score(best) { best = x } }
    best
}

side := [Song { title: "Hiss", plays: 3 }, Song { title: "Click", plays: 8 }]
print! top(side, fn(s: Song) -> int { s.plays })

counts: {str: int} := {}
for word in split("press play then press rewind", " ") {
    counts[word] = get(counts, word, 0) + 1
}
print! counts
`,
};

// The same kind of programs in EZwrap: no `!` on names, `x = 5` makes a variable, `def` for `fn`.
export const ez = {
  Hello: `name = "tape"
print "hello, {name}!"
`,
  "Variables and loops": `total = 0
for n in 1..11 {
    if n % 2 == 0 { continue }
    total = total + n
}
print "the odd numbers up to 10 add up to {total}"

words = ["rewind", "play", "stop"]
for w in words {
    print "{upper(w)} has {len(w)} letters"
}
`,
  "Functions and maps": `def shout(text: str) {
    print upper(text) + "!"
}

def count_words(text: str) -> {str: int} {
    counts: {str: int} = {}
    for w in split(text, " ") {
        counts[w] = get(counts, w, 0) + 1
    }
    counts
}

shout("press play")
print count_words("press play then press rewind")
`,
};
