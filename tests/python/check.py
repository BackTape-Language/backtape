"""Imports the module `bt` built beside this file and checks the groups named on the command line."""
import sys

import fast


def raises(kind, call):
    try:
        call()
    except kind as e:
        return e
    raise AssertionError(f"expected {kind.__name__}")


def basics():
    assert fast.add(2, 3) == 5 and fast.half(5) == 2.5 and fast.flip(True) is False
    assert fast.quiet() is None and not hasattr(fast, "hidden")
    for bad in (lambda: fast.add(1.5, 1), lambda: fast.add(1), lambda: fast.flip(1), lambda: fast.half("x")):
        raises(TypeError, bad)
    raises(OverflowError, lambda: fast.add(2**64, 1))


if __name__ == "__main__":
    for group in sys.argv[1:]:
        globals()[group]()
