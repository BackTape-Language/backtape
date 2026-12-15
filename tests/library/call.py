"""Loads a library `bt` built and calls it through ctypes: python call.py LIBRARY"""
import ctypes as c
import sys
import threading

lib = c.CDLL(sys.argv[1])
I, F, B, P = c.c_int64, c.c_double, c.c_bool, c.c_void_p


def of(name, ret, *args):
    f = getattr(lib, name)
    f.restype, f.argtypes = ret, list(args)
    return f


add, add2 = of("add", I, I, I), of("add2", I, I, I)
half, mix, flip = of("half", F, F), of("mix", F, I, F, I), of("flip", B, B)
many = of("many", F, I, I, I, I, I, I, F, I, I, F)
nine = of("nine", F, *[F] * 10)
prime, down = of("prime", I, I), of("down", I, I)
total = of("total", I, c.POINTER(I), I)
mean = of("mean", F, c.POINTER(F), I)
double_all = of("double_all", None, c.POINTER(I), I)
squares = of("squares", P, I, c.POINTER(I))
halves = of("halves", P, c.POINTER(F), I, c.POINTER(I))
shout = of("shout", P, c.c_char_p)
stop, say = of("stop", None), of("say", None, c.c_char_p)
name = sys.argv[2]
error, free = of(f"{name}_error", c.c_char_p), of(f"{name}_free", None, P)

assert add(2, 3) == 5 and add2(2, 3) == 10 and add(-7, 2**40) == 2**40 - 7
assert half(5.0) == 2.5 and mix(3, 1.5, 2) == 6.5
assert flip(True) is False and flip(False) is True
assert many(1, 1, 1, 1, 1, 1, 0.5, 1, 1, 0.25) == 36 + 50.0 + 0.25
assert nine(*[1.0] * 10) == 55.0 and nine(1, 0, 0, 0, 0, 0, 0, 0, 0, 2) == 21.0
assert [prime(i) for i in range(4)] == [2, 3, 4, 5]
assert error() is None

xs = (I * 3)(1, 2, 3)
assert total(xs, 3) == 6 and total(None, 0) == 0
double_all(xs, 3)
assert list(xs) == [2, 4, 6]  # the caller's own memory
assert mean((F * 2)(1.0, 4.0), 2) == 2.5

n = I(-1)
got = squares(5, c.byref(n))
assert n.value == 5 and list((I * 5).from_address(got)) == [0, 1, 4, 9, 16]
free(got)
got = halves((F * 2)(1.0, 3.0), 2, c.byref(n))
assert list((F * n.value).from_address(got)) == [0.5, 1.5]
free(got)
got = shout("hé".encode())
assert c.string_at(got).decode() == "Hé"
free(got)

# A failure comes back as a message and the next call works.
assert prime(100) == 0
assert b"index 100 is out of bounds" in error() and b"demo.bt:" in error()
assert add(1, 1) == 2 and error() is None
assert down(100_000) == 100_000
assert down(10**9) == 0 and b"recursion is too deep" in error()
assert down(10) == 10
stop()
assert error() == b"exit 3"
assert halves(None, 2, c.byref(n)) is None and n.value == 0 and b"an array is NULL" in error()

# Many threads at once: every answer and every error is the caller's own.
wrong = []


def work(k):
    for i in range(400):
        if add(k, i) != k + i or error() is not None:
            wrong.append((k, i, "answer"))
        if i % 7 == k:
            prime(1000 + k)
            if f"index {1000 + k} ".encode() not in (error() or b""):
                wrong.append((k, i, error()))


threads = [threading.Thread(target=work, args=(k,)) for k in range(4)]
[t.start() for t in threads]
[t.join() for t in threads]
assert not wrong, wrong[:5]

sys.stdout.flush()
say(b"hello")
