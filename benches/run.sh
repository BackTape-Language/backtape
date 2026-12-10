#!/bin/sh
# Builds each benchmark with bt and clang -O2, then times them. Python too, where installed.
set -e
cd "$(dirname "$0")"
bt=${BT:-../target/release/bt}
out=$(mktemp -d)
timeit() { python3 -c 'import subprocess,sys,time
best = 9e9
for _ in range(3):
    t = time.time(); r = subprocess.run(sys.argv[1:], capture_output=True, text=True); best = min(best, time.time() - t)
print("%.3f s  %s" % (best, " ".join(r.stdout.split())))' "$@"; }
for name in fib sieve mandel strings parallel; do
    echo "== $name"
    "$bt" build $name.bt -o "$out/$name.bt"
    printf '  bt     %6s bytes  ' "$(wc -c < "$out/$name.bt" | tr -d ' ')"; timeit "$out/$name.bt"
    if [ -f $name.c ]; then
        clang -O2 $name.c -o "$out/$name.c"
        printf '  clang  %6s bytes  ' "$(wc -c < "$out/$name.c" | tr -d ' ')"; timeit "$out/$name.c"
    fi
    if [ -f $name.py ]; then
        printf '  python               '; timeit python3 $name.py
    fi
done
rm -rf "$out"
