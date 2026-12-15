"""Imports the module `bt` built beside this file and checks the groups named on the command line."""
import array
import random
import struct
import subprocess
import sys
import threading

import fast


def raises(kind, call):
    try:
        call()
    except kind as e:
        return e
    raise AssertionError(f"expected {kind.__name__}")


def run_in_thread(call):
    out = []
    thread = threading.Thread(target=lambda: out.append(call()))
    thread.start()
    thread.join()
    return out[0]


def two_threads_call(call, times):
    """Two threads call at once; every answer has to be its own."""
    answers = {}

    def work(k):
        answers[k] = [call(k) for _ in range(times)]

    threads = [threading.Thread(target=work, args=(k,)) for k in range(2)]
    [t.start() for t in threads]
    [t.join() for t in threads]
    for k in range(2):
        assert answers[k] == [call(k)] * times, k


def output_of(code):
    return subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=True).stdout


def basics():
    assert fast.add(2, 3) == 5 and fast.half(5) == 2.5 and fast.flip(True) is False
    assert fast.quiet() is None and not hasattr(fast, "hidden")
    for bad in (lambda: fast.add(1.5, 1), lambda: fast.add(1), lambda: fast.flip(1), lambda: fast.half("x")):
        raises(TypeError, bad)
    raises(OverflowError, lambda: fast.add(2**64, 1))
    # a constant is built when the module loads and is still there after other calls
    assert [fast.nth(3), fast.add(1, 1), fast.nth(9)] == [13, 2, 19]


def errors():
    e = raises(RuntimeError, lambda: fast.at(3))
    assert "fast.bt:" in str(e) and "index 3 is out of bounds (length 3)" in str(e), e
    assert fast.at(1) == 2                                        # still usable
    assert fast.down(100_000) == 100_000
    assert run_in_thread(lambda: fast.down(100_000)) == 100_000   # a small thread stack is not ours
    assert "recursion is too deep" in str(raises(RuntimeError, lambda: fast.down(10**9)))
    assert fast.down(10) == 10
    # recursion through a closure is watched too
    assert "recursion is too deep" in str(raises(RuntimeError, lambda: fast.steps(10**9)))
    assert fast.steps(100) == 100
    assert fast.times([1, 2, 3], 10) == 60
    assert raises(SystemExit, fast.stop).code == 3
    two_threads_call(lambda k: fast.down(1000 + k), 2000)
    # output reaches a pipe, though the program never ends through BackTape
    assert output_of("import fast; fast.quiet()") == "from BackTape\n"


def top_level_crash():
    e = raises(ImportError, lambda: __import__("boom"))
    assert "boom.bt:3" in str(e) and "out of bounds" in str(e), e


def data():
    arrays()
    a = array.array("q", [1, 2, 3])
    out = array.array("q", [0, 0, 0])
    fast.doubled(a, out)
    assert list(out) == [2, 4, 6]
    fast.doubled(a, a)
    assert list(a) == [2, 4, 6]  # aliased
    assert fast.total(array.array("d", [1.5, 2.0])) == 3.5 == fast.total([1.5, 2.0])
    assert fast.total([]) == 0.0 == fast.total(array.array("d"))  # empty
    raises(TypeError, lambda: fast.total(array.array("h", [1])))  # wrong item size
    raises(TypeError, lambda: fast.total([1.0, "x", 2.0]))
    assert fast.total([1.0]) == 1.0  # still usable
    ro = memoryview(array.array("d", [1.0])).toreadonly()
    assert fast.total(ro) == 1.0  # read-only is fine to read
    raises(TypeError, lambda: fast.doubled([1], memoryview(a).toreadonly()))
    plain = [0]
    fast.doubled([1], plain)
    assert plain == [0]  # a list is a copy
    z = array.array("q", [5, 6])
    fast.cleared(z)
    assert list(z) == [0, 6]
    raises(TypeError, lambda: fast.cleared(memoryview(z).toreadonly()))  # through a generic
    fast.poke(z)
    assert z[0] == 7
    raises(TypeError, lambda: fast.poke(memoryview(z).toreadonly()))     # through a closure
    w = array.array("q", [1, 2, 3])
    fast.swap_ends(w)
    assert list(w) == [3, 2, 1]
    raises(TypeError, lambda: fast.swap_ends(memoryview(w).toreadonly()))  # through 'a, b = b, a'
    assert fast.over(memoryview(array.array("d", [1.0, 3.0])).toreadonly(), 2.0) == [3.0]
    assert fast.shout("é\0a") == "é\0A"
    assert fast.grown(a) == 4 and len(a) == 3
    assert fast.squares(list(range(100_000))) == [i * i for i in range(100_000)]
    assert fast.flags([True, False]) == [False, True]
    assert fast.words(["ab", "é"]) == ["AB", "é"]
    assert fast.squares([]) == []
    raises(TypeError, lambda: fast.shout(3))
    raises(TypeError, lambda: fast.squares("abc"))
    raises(TypeError, lambda: fast.squares([1, 2.5]))
    raises(RuntimeError, lambda: fast.inverse([1] * 100_000 + [0]))
    assert fast.inverse([1]) == [100]  # recovers
    raises(RuntimeError, lambda: fast.deep([10**9] * 8))
    assert fast.deep([3]) == [3]
    short = array.array("q", [0])
    raises(RuntimeError, lambda: fast.doubled(a, short))  # index out of bounds inside
    a.append(7)  # nothing is still borrowed after an error
    short.append(1)


def grid(code, rows, cols, values):
    a = array.array(code, values)
    return a, memoryview(a).cast("B").cast(code, [rows, cols])


def arrays():
    # float32 is copied in and back; Python's own rounding is the judge.
    special = [0.0, -0.0, 1.5, -2.25, 0.1, float("inf"), float("-inf"), float("nan"), 1e-45, 1e-46, 7.1e-46,
               1.1754942e-38, 1.1754944e-38, 3.4028235e38, 3.4028236e38, 1e39, -1e39, 1e300, 5e-324,
               1.0000000596046448, 1.0000001788139343, 2.0 - 2**-24, 2**-149, 2**-150, 3 * 2**-151]
    some = random.Random(1)
    values = special + [struct.unpack("d", some.randbytes(8))[0] for _ in range(5000)]
    values += [struct.unpack("f", some.randbytes(4))[0] * (1 + some.randrange(-3, 4) * 2**-25) for _ in range(5000)]
    values = [v if v == v else float("nan") for v in values]
    narrow = array.array("f", [0.0]) * len(values)
    fast.copy_floats(array.array("d", values), narrow)
    assert narrow.tobytes() == array.array("f", values).tobytes()
    singles = array.array("f", [struct.unpack("f", some.randbytes(4))[0] for _ in range(5000)] + special)
    singles = array.array("f", [v if v == v else float("nan") for v in singles])
    wide = array.array("d", [0.0]) * len(singles)
    fast.copy_floats(singles, wide)
    assert wide.tobytes() == array.array("d", singles).tobytes()
    f = array.array("f", [1.5, 2.0, 0.25])
    assert fast.total(f) == 3.75 == fast.total(memoryview(f).toreadonly())
    raises(RuntimeError, lambda: fast.write_then_fail(f))
    assert f[0] == 9.0  # what ran before the error reached the array, as with float64

    for code in ("d", "f"):
        a, m = grid(code, 2, 3, range(6))
        assert fast.grid_sum(m) == 15.0 == fast.grid_sum(m.toreadonly())
        fast.grid_scale(m, 2.0)
        assert list(a) == [0, 2, 4, 6, 8, 10]
        fast.grid_first(m)
        assert list(a) == [0, 2, 4, 0, 8, 10]
        raises(TypeError, lambda: fast.grid_scale(m.toreadonly(), 2.0))
        raises(TypeError, lambda: fast.grid_first(m.toreadonly()))
    assert fast.grid_sum([[1.0, 2.0], [3.0]]) == 6.0 and fast.grid_sum([]) == 0.0
    plain = [[1.0]]
    fast.grid_scale(plain, 2.0)
    assert plain == [[1.0]]  # lists are copied
    q, m = grid("q", 3, 2, range(6))
    assert fast.grid_rows(m) == [1, 5, 9] and fast.grid_shape(m) == [3, 2]
    assert fast.grid_shape([]) == [0, 0] and fast.grid_shape([[]]) == [1, 0]
    e = raises(TypeError, lambda: fast.grid_sum(array.array("d", [1.0])))  # one dimension
    assert "ascontiguousarray" in str(e), e
    raises(TypeError, lambda: fast.total(grid("d", 1, 1, [1.0])[1]))  # two
    raises(TypeError, lambda: fast.grid_sum([1.0]))
    raises(TypeError, lambda: fast.grid_rows([["a"]]))


def two_modules():
    # Two modules in one process, called in turn thousands of times: whatever one call leaves
    # behind (a register, a stack bound) must not reach the interpreter or the other module.
    import other

    assert other.one() == 1
    assert other.distinct(["a", "b", "a"]) == 2  # an imported module and a map inside
    keep = [str(i) for i in range(50)]
    total = 0
    for i in range(10_000):
        total += fast.add(i, 1) if i % 3 else other.one()
        if i % 7 == 0:
            assert fast.shout("ab") == "AB"
        if i % 11 == 0:
            raises(RuntimeError, lambda: fast.inverse([0]))
    assert total == sum(i + 1 if i % 3 else 1 for i in range(10_000))
    assert keep == [str(i) for i in range(50)]


if __name__ == "__main__":
    for group in sys.argv[1:]:
        globals()[group]()
