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
