"""Imports the module `bt` built beside this file and checks the groups named on the command line."""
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


def errors():
    e = raises(RuntimeError, lambda: fast.at(3))
    assert "fast.bt:" in str(e) and "index 3 is out of bounds (length 3)" in str(e), e
    assert fast.at(1) == 2                                        # still usable
    assert fast.down(100_000) == 100_000
    assert run_in_thread(lambda: fast.down(100_000)) == 100_000   # a small thread stack is not ours
    assert "recursion is too deep" in str(raises(RuntimeError, lambda: fast.down(10**9)))
    assert fast.down(10) == 10
    assert raises(SystemExit, fast.stop).code == 3
    two_threads_call(lambda k: fast.down(1000 + k), 2000)
    # output reaches a pipe, though the program never ends through BackTape
    assert output_of("import fast; fast.quiet()") == "from BackTape\n"


def top_level_crash():
    e = raises(ImportError, lambda: __import__("boom"))
    assert "boom.bt:3" in str(e) and "out of bounds" in str(e), e


if __name__ == "__main__":
    for group in sys.argv[1:]:
        globals()[group]()
