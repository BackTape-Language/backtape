"""Per-call cost of a BackTape module against ctypes, and a sum over 10 million floats against Python.

    python3 benches/python.py            # builds with target/release/bt and cc, if there is a cc
"""
import array, ctypes, os, subprocess, sys, tempfile, time

here = os.path.dirname(os.path.abspath(__file__))
bt = os.environ.get("BT", os.path.join(here, "..", "target", "release", "bt"))
work = tempfile.mkdtemp()
open(os.path.join(work, "bench.bt"), "w").write(
    "export fn add(a: int, b: int) -> int { a + b }\n"
    "export fn total(xs: [float]) -> float { sum xs }\n")
open(os.path.join(work, "bench.c"), "w").write(
    "long add(long a, long b) { return a + b; }\n"
    "double total(const double *xs, long n) { double s = 0; for (long i = 0; i < n; i++) s += xs[i]; return s; }\n")
subprocess.run([bt, "build", "bench.bt", "--python"], cwd=work, check=True)
sys.path.insert(0, work)
import bench


def best(f, repeat=5):
    out = 9e9
    for _ in range(repeat):
        t = time.perf_counter()
        f()
        out = min(out, time.perf_counter() - t)
    return out


def calls(f, n=1_000_000):
    def run():
        for _ in range(n):
            f(1, 2)
    return best(run) / n * 1e9


print("per call, add(1, 2):  BackTape %.0f ns" % calls(bench.add), end="")
add = None
try:
    lib = os.path.join(work, "bench" + (".dll" if os.name == "nt" else ".so"))
    subprocess.run(["cc", "-O2", "-shared", "-fPIC", "-o", lib, os.path.join(work, "bench.c")], check=True)
    c = ctypes.CDLL(lib)
    c.add.argtypes, c.add.restype = [ctypes.c_long] * 2, ctypes.c_long
    c.total.argtypes, c.total.restype = [ctypes.c_void_p, ctypes.c_long], ctypes.c_double
    print(",  ctypes %.0f ns" % calls(c.add))
except (OSError, subprocess.CalledProcessError):
    c = None
    print(",  ctypes: no C compiler")

xs = array.array("d", (i % 1000 for i in range(10_000_000)))
address, n = xs.buffer_info()
print("sum of 10 million floats:  BackTape %.1f ms" % (best(lambda: bench.total(xs)) * 1e3), end="")
if c:
    print(",  ctypes + C %.1f ms" % (best(lambda: c.total(address, n)) * 1e3), end="")
print(",  Python sum %.1f ms" % (best(lambda: sum(xs)) * 1e3))
