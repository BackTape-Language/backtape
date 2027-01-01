#!/usr/bin/env python3
"""How far the built-in math functions are from Python's math module, in units in the last place.
Every function must stay within 2, tan within 3."""
import math, os, random, struct, subprocess, sys, tempfile
BT = os.path.abspath(os.environ.get("BT", "target/release/bt"))
tmp = tempfile.mkdtemp()
random.seed(7)
def ordered(x):
    b = struct.unpack("<q", struct.pack("<d", x))[0]
    return b if b >= 0 else -(1 << 63) - b
def ulps(a, b):
    if a != a and b != b: return 0
    if a != a or b != b: return 1e9
    if a == b: return 0
    return abs(ordered(a) - ordered(b))
def rnd(lo, hi): return random.uniform(lo, hi)
def logu(lo, hi): return math.exp(random.uniform(math.log(lo), math.log(hi)))
cases = {
 "sin":  (lambda: rnd(-100, 100), math.sin, 1),
 "sin_small": (lambda: rnd(-1, 1), math.sin, 1),
 "cos":  (lambda: rnd(-100, 100), math.cos, 1),
 "tan":  (lambda: rnd(-100, 100), math.tan, 1),
 "sin_big": (lambda: rnd(-9e14, 9e14), math.sin, 1),
 "cos_big": (lambda: rnd(-9e14, 9e14), math.cos, 1),
 "tan_big": (lambda: rnd(-1e9, 1e9), math.tan, 1),
 "atan": (lambda: rnd(-50, 50), math.atan, 1),
 "atan_s": (lambda: rnd(-1, 1), math.atan, 1),
 "exp":  (lambda: rnd(-700, 700), math.exp, 1),
 "exp_s": (lambda: rnd(-5, 5), math.exp, 1),
 "log":  (lambda: logu(1e-300, 1e300), math.log, 1),
 "log_near1": (lambda: rnd(0.5, 2), math.log, 1),
 "log2": (lambda: logu(1e-300, 1e300), math.log2, 1),
 "log10": (lambda: logu(1e-300, 1e300), math.log10, 1),
 "asin": (lambda: rnd(-1, 1), math.asin, 1),
 "acos": (lambda: rnd(-1, 1), math.acos, 1),
}
src = []
expect = {}
names = []
for name, (g, f, n) in cases.items():
    xs = [g() for _ in range(400)]
    fn = name.split("_")[0]
    expect[name] = (fn, xs, [f(x) for x in xs])
two = []
for _ in range(400):
    x, y = rnd(0.1, 20), rnd(-20, 20)
    two.append((x, y, math.pow(x, y)))
atan2s = [(rnd(-5, 5), rnd(-5, 5)) for _ in range(400)]
lines = []
for name, (fn, xs, ys) in expect.items():
    lines.append(f"xs_{name} := [" + ", ".join(repr(x) for x in xs) + "]")
    lines.append(f"for x in xs_{name} {{ print! bits({fn}(x)) }}")
lines.append("ps := [" + ", ".join(repr(x) for x, y, z in two) + "]")
lines.append("qs := [" + ", ".join(repr(y) for x, y, z in two) + "]")
lines.append("for i in 0..len(ps) { print! bits(pow(ps[i], qs[i])) }")
lines.append("ay := [" + ", ".join(repr(a) for a, b in atan2s) + "]")
lines.append("ax := [" + ", ".join(repr(b) for a, b in atan2s) + "]")
lines.append("for i in 0..len(ay) { print! bits(atan2(ay[i], ax[i])) }")
open(os.path.join(tmp, "acc.bt"), "w").write("\n".join(lines) + "\n")
out = subprocess.run([BT, "run", os.path.join(tmp, "acc.bt")], capture_output=True, text=True)
if out.returncode: print(out.stderr); sys.exit(1)
vals = [struct.unpack("<d", struct.pack("<q", int(v)))[0] for v in out.stdout.split()]
bad = []
i = 0
def report(name, got, want):
    u = [ulps(a, b) for a, b in zip(got, want)]
    print(f"{name:10} max {max(u):>6} ulp   mean {sum(u)/len(u):.2f}")
    if max(u) > (3 if name.startswith("tan") else 2): bad.append(name)
for name, (fn, xs, ys) in expect.items():
    report(name, vals[i:i+len(xs)], ys); i += len(xs)
report("pow", vals[i:i+400], [z for x, y, z in two]); i += 400
report("atan2", vals[i:i+400], [math.atan2(a, b) for a, b in atan2s])

sys.exit(1 if bad else 0)
