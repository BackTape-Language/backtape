#!/usr/bin/env python3
"""Builds each program in BackTape, Rust, C and Python, checks that they print the same, and times them.

    python3 run.py                 table of best-of-3 time and peak memory
    python3 run.py --levels        only check that bt -O0..-O3 print the same as each other and as Rust
    python3 run.py --hypo          a column more: built with bt --hypo deep+simd+memo (`ahead` would only measure starting; needs a bt with that feature)
BT=path/to/bt picks the compiler; set NAME=a,b to run only some programs.
"""
import os, re, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
BT = os.environ.get("BT", os.path.join(HERE, "..", "..", "target", "release", "bt"))
NAMES = os.environ.get("NAME", "fib,sieve,mandel,strings,collatz,words,lines").split(",")
LEVELS = "--levels" in sys.argv
HYPO = "--hypo" in sys.argv
timer = ["/usr/bin/time", "-l"] if sys.platform == "darwin" else ["/usr/bin/time", "-v"]

def make_big(path):
    words = "the quick brown fox jumps over a lazy dog and then some more text goes here".split()
    seed, out = 1, []
    for _ in range(400000):
        line = []
        for _ in range(1 + seed % 11):
            seed = (seed * 1103515245 + 12345) % 2147483648
            line.append(words[seed % len(words)])
        out.append(" ".join(line))
    with open(path, "w") as f:
        f.write("\n".join(out) + "\n")

def sh(cmd, cwd):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(f"{' '.join(cmd)} failed:\n{r.stderr[:2000]}")

def run(cmd, cwd):
    best, mem, out, cycles = 1e9, 0, "", 0
    for _ in range(1 if LEVELS else 3):
        t = time.time()
        r = subprocess.run(timer + cmd, cwd=cwd, capture_output=True, text=True)
        best = min(best, time.time() - t)
        # macOS: the footprint, which is what Activity Monitor shows and which counts pages given back to the
        # system as given back; its "maximum resident" only ever grows. Linux: the peak resident set.
        m = re.search(r"(\d+)\s+peak memory footprint", r.stderr) or re.search(r"(\d+)\s+maximum resident", r.stderr) or re.search(r"Maximum resident set size \(kbytes\): (\d+)", r.stderr)
        if m:
            mem = int(m.group(1)) / (1048576 if sys.platform == "darwin" else 1024)
        c = re.search(r"(\d+)\s+cycles elapsed", r.stderr)
        if c:
            cycles = int(c.group(1)) if not cycles else min(cycles, int(c.group(1)))
        out = " ".join(r.stdout.split())
    return best, mem, out, cycles

work = tempfile.mkdtemp(prefix="bt-compare-")
make_big(os.path.join(work, "big.txt"))
levels = ["-O0", "-O1", "-O2", "-O3"] if LEVELS else ["-O3"]
if HYPO: levels.append("--hypo deep+simd+memo")
print(f"{'program':9}" + "".join(f"{c:>26}" for c in ["bt -O3"] + ["bt --hypo deep+simd+memo"] * HYPO + ["rust -O", "C -O2", "python"]) + "  outputs")
bad = False
for name in NAMES:
    src = lambda ext: os.path.join(HERE, f"{name}.{ext}")
    row, outs = [], {}
    for lv in levels:
        exe = os.path.join(work, f"{name}{lv.replace(' ', '')}")
        sh([BT, "build", *lv.split(), src("bt"), "-o", exe], work)
        t, m, o, cy = run([exe], work)
        outs[f"bt{lv}"] = o
        if lv in ("-O3", "--hypo deep+simd+memo"): row.append((t, m, cy))
    for label, ext, build in [("rust", "rs", lambda e: ["rustc", "-O", "-o", e, src("rs")]), ("c", "c", lambda e: ["clang", "-O2", "-o", e, src("c")])]:
        if not os.path.exists(src(ext)): row.append(None); continue
        exe = os.path.join(work, f"{name}.{label}")
        sh(build(exe), work)
        t, m, o, cy = run([exe], work)
        outs[label] = o
        row.append((t, m, cy))
    if not LEVELS:
        t, m, o, cy = run([sys.executable, src("py")], work)
        outs["python"] = o
        row.append((t, m, cy))
    same = len(set(outs.values())) == 1
    bad |= not same
    cells = "".join(f"{(str(f'{c[0]:.3f}s {c[1]:.0f}MB' + (f' {c[2] / 1e6:.0f}Mc' if c[2] else '')) if c else '-'):>26}" for c in row)
    print(f"{name:9}{cells}  {'same' if same else 'DIFFERENT ' + str(outs)}")
sys.exit(1 if bad else 0)
