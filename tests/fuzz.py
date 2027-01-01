#!/usr/bin/env python3
"""Differential testing: random programs must print the same under the interpreter, every -O level, every native
target this machine can run, WebAssembly under Node, and a stripped binary translated back and rebuilt."""
import os, platform, random, shutil, subprocess, sys, tempfile, time

NODE = shutil.which("node")
WASM = os.path.join(os.path.dirname(os.path.abspath(__file__)), "wasm", "run.mjs")

BT = os.path.abspath(os.environ.get("BT", "target/release/bt" + (".exe" if os.name == "nt" else "")))
# BT_HYPO=1 also tests Hyper-O; BT must then be a bt with the hypo feature.
HYPO = os.environ.get("BT_HYPO") == "1"
# Two Macs can share the Hyper-O programs. "intel": only those for this computer's own processor. "arm": all others, and
# of those for Intel only what Rosetta alone can do, which is to hide AVX2 from a program.
HALF = os.environ.get("BT_HYPO_HALF")
INTS = ["+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>"]
CMPS = ["<", "<=", ">", ">=", "==", "!="]
EDGE = [0, 1, -1, 2, 3, 7, 8, 63, 255, 4095, 4096, 65535, 65536, 2147483647, -2147483648,
        4294967295, 4294967296, 9223372036854775807, -9223372036854775807, -4095, -4096]

class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed)

    def const(self):
        v = self.r.choice(EDGE) if self.r.random() < 0.4 else self.r.randrange(-1000, 1000)
        return f"({v})" if v < 0 else str(v)

    def iexpr(self, ints, floats, depth=0):
        r = self.r
        if depth > 3 or r.random() < 0.3:
            return r.choice(ints) if ints and r.random() < 0.75 else self.const()
        k = r.random()
        a, b = self.iexpr(ints, floats, depth + 1), self.iexpr(ints, floats, depth + 1)
        if k < 0.6:
            op = r.choice(INTS)
            if op in "/%":
                b = f"({b} | 1)"
            if op in ("<<", ">>"):
                b = f"({b} & 63)"
            return f"({a} {op} {b})"
        if k < 0.7:
            return f"(if {self.cond(ints, floats, depth + 1)} {{ {a} }} else {{ {b} }})"
        if k < 0.75:
            return f"{r.choice(['min', 'max'])}({a}, {b})"
        if k < 0.8:
            return f"(-{a})"
        if k < 0.85:
            return f"int({self.fexpr(ints, floats, depth + 1)})"
        if k < 0.9:
            return f"{r.choice(['mulh', 'umulh'])}({a}, {b})"
        if k < 0.95:
            return f"{r.choice(['udiv', 'urem'])}({a}, ({b} | 1))"
        return f"ushr({a}, {b} & 63)"

    def fexpr(self, ints, floats, depth=0):
        r = self.r
        if depth > 3 or r.random() < 0.35:
            if floats and r.random() < 0.7:
                return r.choice(floats)
            return r.choice(["0.0", "1.5", "(0.0 - 2.25)", "1.0e18", "1.0e300", "3.0"])
        k = r.random()
        a, b = self.fexpr(ints, floats, depth + 1), self.fexpr(ints, floats, depth + 1)
        if k < 0.65:
            return f"({a} {r.choice('+-*/')} {b})"
        if k < 0.75:
            return f"float({self.iexpr(ints, floats, depth + 1)})"
        if k < 0.82:
            return f"sqrt(abs({a}))"
        if k < 0.9:
            return f"floor({a})"
        return f"(-{a})"

    def cond(self, ints, floats, depth=0):
        r = self.r
        if r.random() < 0.65:
            a, b = self.iexpr(ints, floats, depth + 1), self.iexpr(ints, floats, depth + 1)
        else:
            a, b = self.fexpr(ints, floats, depth + 1), self.fexpr(ints, floats, depth + 1)
        c = f"{a} {r.choice(CMPS)} {b}"
        if depth < 2 and r.random() < 0.2:
            c = f"{c} {r.choice(['and', 'or'])} {self.cond(ints, floats, depth + 1)}"
        if r.random() < 0.1:
            c = f"not ({c})"
        return c

    def block(self, ints, floats, fns, depth, indent):
        r, out = self.r, []
        pad = "    " * indent
        for _ in range(r.randrange(2, 7)):
            k = r.random()
            if k < 0.4 or depth > 2:
                v = r.choice([x for x in ints if x.startswith("v")])
                out.append(f"{pad}{v} = {self.iexpr(ints, floats)}")
            elif k < 0.55:
                out.append(f"{pad}{r.choice(floats)} = {self.fexpr(ints, floats)}")
            elif k < 0.65:
                out.append(f"{pad}if {self.cond(ints, floats)} {{")
                out += self.block(ints, floats, fns, depth + 1, indent + 1)
                out.append(f"{pad}}} else {{")
                out += self.block(ints, floats, fns, depth + 1, indent + 1)
                out.append(f"{pad}}}")
            elif k < 0.73:
                i = f"i{depth}_{indent}_{r.randrange(10**6)}"
                out.append(f"{pad}for {i} in 0..{r.randrange(1, 8)} {{")
                out += self.block(ints + [i], floats, fns, depth + 1, indent + 1)
                out.append(f"{pad}}}")
            elif k < 0.8 and fns:
                name, n = r.choice(fns)
                args = ", ".join(self.iexpr(ints, floats, 2) for _ in range(n))
                v = r.choice([x for x in ints if x.startswith("v")])
                out.append(f"{pad}{v} ^= {name}({args})")
            elif k < 0.88:
                out.append(f"{pad}xs.push({self.iexpr(ints, floats)})")
                out.append(f"{pad}{r.choice([x for x in ints if x.startswith('v')])} += xs[udiv({self.iexpr(ints, floats)}, 3) % len(xs)]")
            elif k < 0.94:
                keys = r.sample(range(0, 12), r.randrange(1, 8))
                v = r.choice([x for x in ints if x.startswith("v")])
                out.append(f"{pad}match {self.iexpr(ints, floats)} & 15 {{")
                for key in keys:
                    out.append(f"{pad}    {key} => {v} = {self.iexpr(ints, floats, 2)}")
                out.append(f"{pad}    else => {v} += 1")
                out.append(f"{pad}}}")
            elif k < 0.97:
                # The forms of 2.2: slices, filled lists, two names, match on text, closures without types.
                v, i, x = r.choice([x for x in ints if x.startswith("v")]), f"p{depth}_{r.randrange(10**6)}", f"q{depth}_{r.randrange(10**6)}"
                e = self.iexpr(ints + [x], floats, 2)
                some = r.choice(["xs[..min(len(xs), 3)]", "xs[len(xs) / 2..][..1]", f"[{self.iexpr(ints, floats, 2)}; {r.randrange(0, 9)}]", f"[len(xs) + {r.randrange(9)} * {self.iexpr(ints, floats, 2)}; 3]",
                                 "reverse(xs[..1])", f"filter([1, 2, 3], fn({x}) {{ {x} > 1 }})"])
                out.append(f"{pad}[< for {i}, {x} in {some} {{ {v} += ({e}) ^ {i} }} >]")
                if r.random() < 0.5:
                    out.append(f"{pad}[< for {i}, {x} in {{str({self.iexpr(ints, floats, 2)} & 3): {self.iexpr(ints, floats, 2)}, \"7\": 5}} {{ {v} ^= match {i} {{ \"1\", \"2\" => {x}  \"7\" => {self.const()}  else => len({i}) }} }} >]")
            elif self.top:
                out.append(f'{pad}print! "{{{self.iexpr(ints, floats)}}}"')
        return out

    def program(self):
        r, out, fns = self.r, [], []
        self.top = False  # functions without '!' may not print
        for f in range(r.randrange(1, 5)):
            n = r.choice([0, 1, 2, 3, 6, 7, 9, 12])
            params = [f"p{i}" for i in range(n)]
            nv, nf = r.randrange(2, 14), r.randrange(1, 6)
            ints, floats = [f"v{i}" for i in range(nv)] + params, [f"f{i}" for i in range(nf)]
            out.append(f"fn fun{f}({', '.join(p + ': int' for p in params)}) -> int {{")
            out += [f"    v{i} := {self.iexpr(params, [], 2)}" for i in range(nv)]
            out += [f"    f{i} := {self.fexpr(params, [], 2)}" for i in range(nf)]
            out.append("    xs := [1, 2, 3]")
            out += self.block(ints, floats, fns, 0, 1)
            out.append("    " + " + ".join([f"v{i}" for i in range(nv)] + params) + " + " + " + ".join(f"int({x})" for x in floats))
            out.append("}")
            fns.append((f"fun{f}", n))
        self.top = True
        out.append("xs: [int] := [0]")
        nv, nf = r.randrange(3, 20), r.randrange(2, 24)
        ints, floats = [f"v{i}" for i in range(nv)], [f"g{i}" for i in range(nf)]
        out += [f"v{i} := {self.const()}" for i in range(nv)]
        out += [f"g{i} := {self.fexpr([], [], 2)}" for i in range(nf)]
        out += self.block(ints, floats, fns, 0, 0)
        for name, n in fns:
            out.append(f"print! {name}({', '.join(self.iexpr(ints, floats, 2) for _ in range(n))})" if n else f"print! {name}()")
        out.append('print! "' + " ".join("{%s}" % v for v in ints) + '"')
        out.append('print! "' + " ".join("{int(%s)} {bits(%s) == bits(%s)}" % (g, g, g) for g in floats) + '"')
        out.append("print! sum(xs)")
        # These programs test what the machine does when whole numbers wrap.
        return "// bt: wrapping\n" + "\n".join(out) + "\n"

def list_loops(seed):
    """A program of loops over lists whose limits and steps are often wrong, so that some of them stop."""
    r = random.Random(seed)
    out = ["xs: [int] := []", "ys: [int] := []", "bs: [bool] := []"]
    out.append(f"for i in 0..{r.choice([0, 1, 9, 12, 13, 14])} {{ xs.push(i * 7 - 20) }}")
    out.append(f"for i in 0..{r.choice([5, 9, 12, 13, 14])} {{ ys.push(i) }}")
    out.append(f"for i in 0..{r.choice([5, 9, 12, 13, 14])} {{ bs.push(i % 3 == 0) }}")
    out += ["zs := xs", "s := 0", "k := 0"]
    def index():
        return r.choice(["i"] * 30 + ["i + 1", "i - 1", "i % 5", "k"])
    def body():
        lines = []
        for _ in range(r.randrange(1, 4)):
            a, b, c = r.choice(["xs", "ys", "zs"]), r.choice(["xs", "ys", "zs"]), r.choice(["s", "i", "k", "3"])
            line = r.choice([
                f"{a}[{index()}] = {c}", f"{a}[{index()}] += {b}[{index()}] % 100", f"s += {a}[{index()}] % 1000",
                f"bs[{index()}] = {a}[{index()}] > {c}", f"if bs[{index()}] {{ s += 1 }}", f"{a}[{index()}] = {b}[{index()}]",
                f"if s % 3 == 1 {{ {a}[{index()}] = {c} }}", "k = (k + 1) % 7", f"if s > {r.randrange(5, 5000)} {{ break }}"])
            lines.append(line)
        if r.random() < 0.08:
            lines.append(f"if len(xs) < 20 {{ xs.push(s) }}")
        return lines
    # Loops that only push. The value may read the list that grows, or stop halfway.
    def value(depth=0):
        if depth > 1 or r.random() < 0.4:
            return r.choice(["i", "i", "s", "k", "3", "xs[i]", "ys[i]", "zs[i % 5]", "xs[0]", "9223372036854775000", "0"])
        return f"({value(depth + 1)} {r.choice(['+', '-', '*', '/', '%', '&', '^'])} {value(depth + 1)})"
    for n in range(r.randrange(0, 4)):
        to = r.choice(["xs", "ys", "zs", "bs"])
        v = value() if to != "bs" else r.choice(["true", "false", "i % 3 == 0", "bs[i]", "bs[0]", "xs[i] > 3 and i > 2", f"{value()} < {value()}", "not bs[k]"])
        out.append(f"for i in {r.choice(['0', '0', '-3', 'k', '9223372036854775800', '(-9223372036854775807)'])}..{r.choice(['0', '3', '40', '100', 'len(xs)', 's', '9223372036854775807']) if r.random() < 0.9 else '7'} {{ {to}.push({v}) }}")
        # A range over nearly every number would never end.
        if "9223372036854775807)" in out[-1] or "..9223372036854775807" in out[-1] and " 9223372036854775800.." not in out[-1] or "..s" in out[-1]:
            out[-1] = out[-1].replace("(-9223372036854775807)..", "0..").replace("..9223372036854775807", "..70").replace("..s ", "..70 ")
        out.append("print! len(xs), len(ys), len(bs)")
    for n in range(r.randrange(2, 5)):
        limit = r.choice([f"len({r.choice(['xs', 'ys', 'bs'])})", str(r.randrange(0, 16))] + ["min(min(len(xs), len(ys)), len(bs))"] * 4)
        if r.random() < 0.4:
            out.append(f"for i in {r.choice(['0'] * 9 + ['1', '-1'])}..{limit} {{")
            out += body() + ["}"]
        elif r.random() < 0.3:
            out += [f"for i in {r.choice(['xs', 'ys'])} {{", "s += i % 50", f"if s > {r.randrange(5, 5000)} {{ s -= {r.choice(['xs', 'zs'])}[0] }}", "}"]
        else:
            step = r.choice(["1", "1", "2", "3", "7"] * 3 + ["len(ys) - 5", "9223372036854775000"])
            out += [f"n{n} := {limit}", f"d{n} := {step}", f"t{n} := 0", f"i{n} := {r.choice(['0'] * 9 + ['1', '-1'])}",
                    f"while i{n} {r.choice(['<'] * 7 + ['<='])} {r.choice([f'n{n}', limit])} {{", f"i := i{n}"]
            out += body() + [f"i{n} += d{n}", f"t{n} += 1", f"if t{n} > 40 {{ break }}", "}"]
        out.append("print! xs, ys, bs, s, k")
    return "\n".join(out) + "\n"

def lane_loops(seed):
    """Loops that calculate each element by itself: around the size of a batch, with overflows and odd decimals anywhere."""
    r = random.Random(seed)
    big = 9223372036854775807
    out = []
    n = r.choice([0, 1, 2, 7, 8, 9, 15, 16, 17, 31, 33, 40])
    whole = [0, 1, -1, 5, 1000, -77, big, -big, big - 1, big // 2]
    odd = r.random() < 0.5
    for name in ("xs", "ys", "zs"):
        size = max(0, n + r.choice([0] * 12 + [1, 5, -1]))
        out.append(f"{name}: [int] := [{', '.join(str(r.choice(whole) if odd and r.random() < 0.1 else r.randrange(-99, 99)) for _ in range(size))}]")
    out += ["inf := 1.0 / 0.0", "nan := inf - inf"]
    for name in ("fs", "gs"):
        size = max(0, n + r.choice([0] * 12 + [1, -1]))
        out.append(f"{name}: [float] := [{', '.join(r.choice(['inf', 'nan', '-inf', '-0.0', '1.0e308', '1.0e-310']) if r.random() < 0.1 else str(r.randrange(-99, 99) / 8) for _ in range(size))}]")
    out += [f"a := {r.choice(whole if odd else [3, -8, 0])}", f"b := {r.randrange(-50, 50)}", "h := 0.1", "k := 3.5"]
    def ints(names, depth=0):
        if depth > 2 or r.random() < 0.35:
            return r.choice([f"{x}[i]" for x in names] * 2 + ["a", "b", "7", "-3"])
        x, y = ints(names, depth + 1), ints(names, depth + 1)
        return r.choice([f"({x} + {y})", f"({x} - {y})", f"({x} & {y})", f"({x} | {y})", f"({x} ^ {y})", f"({x} << {r.randrange(1, 9)})", f"ushr({x}, {r.randrange(1, 60)})", f"(~{x})", f"({x} * 2)"])
    def decimals(names, depth=0):
        if depth > 2 or r.random() < 0.3:
            return r.choice([f"{x}[i]" for x in names] * 2 + ["h", "k", "2.0"])
        x, y = decimals(names, depth + 1), decimals(names, depth + 1)
        return r.choice([f"({x} + {y})", f"({x} - {y})", f"({x} * {y})", f"({x} / {y})", f"sqrt({x})", f"abs({x})", f"(-{x})"])
    # In a function a list may have two names, and the compiler cannot know.
    out.append("fn work(xs: [int], ys: [int], zs: [int], fs: [float], gs: [float], a: int, b: int, h: float, k: float, from: int, to: int) {")
    for _ in range(r.randrange(1, 4)):
        out.append(f"for i in from..{r.choice(['to', 'to', 'len(xs)', 'len(fs)'])} {{")
        for _ in range(r.randrange(1, 4)):
            if r.random() < 0.6:
                out.append(f"{r.choice(['xs', 'ys', 'zs'])}[i] = {ints(['xs', 'ys', 'zs'])}")
            else:
                out.append(f"{r.choice(['fs', 'gs'])}[i] = {decimals(['fs', 'gs'])}")
        out.append("}")
    out.append("}")
    show = "print! xs, ys, zs, each f in fs -> if f == f { bits(f) } else { 1 }, each f in gs -> if f == f { bits(f) } else { 1 }"
    for _ in range(r.randrange(1, 4)):
        lists = ", ".join([r.choice(["xs", "ys", "zs"]) if r.random() < 0.3 else x for x in ("xs", "ys", "zs")] + [r.choice(["fs", "gs"]) if r.random() < 0.3 else x for x in ("fs", "gs")])
        out += [f"work({lists}, a, b, h, k, {r.choice(['0', '0', '0', '1', '3'])}, {r.choice([str(n)] * 6 + ['5', str(n + 1), 'len(ys)'])})", show]
    return ("// bt: wrapping\n" if r.random() < 0.3 else "") + "\n".join(out) + "\n"

def total_loops(seed):
    """Loops that add up, count, look for the most, choose or fill, with stops and odd numbers anywhere."""
    r = random.Random(seed)
    big = 9223372036854775807
    n = r.choice([0, 1, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 40, 70])
    odd = r.random() < 0.4
    whole = [0, 1, -1, 1 << 40, (1 << 40) - 1, -(1 << 40), -(1 << 40) - 1, 1 << 62, big, -big, big // 2]
    out = ["inf := 1.0 / 0.0", "nan := inf - inf"]
    near = r.choice([9, 99, 1 << 34])
    for name in ("xs", "ys"):
        out.append(f"{name}: [int] := [{', '.join(str(r.choice(whole) if odd and r.random() < 0.08 else r.randrange(-near, near)) for _ in range(n + r.choice([0] * 6 + [1, 3])))}]")
    few = r.random() < 0.5
    for name in ("fs", "gs"):
        out.append(f"{name}: [float] := [{', '.join(r.choice(['inf', 'nan', '-inf', '-0.0', '0.0', '1.0e-310']) if r.random() < 0.15 else r.choice(['0.0', '-0.0', '-1.0']) if few else str(r.randrange(-99, 99) / 8) for _ in range(n + r.choice([0] * 6 + [2])))}]")
    def value(depth=0):
        if depth > 1 or r.random() < 0.5:
            return r.choice(["xs[i]", "xs[i]", "ys[i]", "a", "b", "i", "i * 3", "(i * 5 - 7)", "7", "1"])
        return r.choice([f"({value(depth + 1)} {r.choice(['+', '-', '&', '|', '^'])} {value(depth + 1)})", f"({value(depth + 1)} << {r.randrange(1, 4)})", f"ushr({value(depth + 1)}, {r.randrange(1, 60)})"])
    def decimal():
        return r.choice(["fs[i]", "fs[i]", "gs[i]", "h", "(fs[i] + gs[i])", "(fs[i] * h)", "abs(fs[i])", "(-gs[i])"])
    def test(depth=0):
        if depth < 1 and r.random() < 0.3:
            return f"{test(1)} {r.choice(['and', 'or'])} {test(1)}"
        if r.random() < 0.3:
            return f"{decimal()} {r.choice(['<', '<=', '>', '>=', '==', '!='])} {decimal()}"
        return f"{value(1)} {r.choice(['<', '<=', '>', '>=', '==', '!='])} {value(1)}"
    def grow(v):
        return f"{v} = {v} {r.choice(['+', '+', '+', '-', '&', '|', '^'])} {r.choice([value(), '1', '1'])}"
    def line():
        v = r.choice(["t", "u"])
        k = r.random()
        if k < 0.25:
            return [grow(v)]
        if k < 0.45:
            return [f"if {test()} {{ {grow(v)} }}" + (f" else {{ {grow(v)} }}" if r.random() < 0.3 else "")]
        if k < 0.65:
            x = value(1)
            return [f"if {x} {r.choice(['<', '>', '>', '<=', '>='])} {v} {{ {v} = {x} }}"]
        if k < 0.8:
            x = decimal()
            return [f"if {x} {r.choice(['<', '>', '>', '<='])} m {{ m = {x} }}"]
        if k < 0.9:
            return [f"zs[i] = if {test()} {{ {value()} }} else {{ {value()} }}"]
        return [f"zs.push({value()})"] if r.random() < 0.6 else [f"hs[i] = if {test()} {{ {decimal()} }} else {{ {decimal()} }}"]
    for f in range(r.randrange(1, 4)):
        out.append(f"fn work{f}!(xs: [int], ys: [int], zs: [int], fs: [float], gs: [float], hs: [float], a: int, b: int, h: float, from: int, to: int, t0: int, u0: int, m0: float) {{")
        out += ["t := t0", "u := u0", "m := m0", f"for i in from..{r.choice(['to', 'to', 'len(xs)', 'len(fs)'])} {{"]
        for _ in range(r.choice([1, 1, 1, 2, 2, 3])):
            out += line()
        out += ["}", "print! t, u, if m == m { bits(m) } else { 1 }, len(zs)", "}"]
    for f in range(r.randrange(2, 6)):
        start = lambda: r.choice([0, 0, 0, 5, -big] + ([big, big - 40, -big - 1 + 40, (1 << 62) - 3, 1 << 62] if odd else []))
        whole_start = lambda: str(start()).replace("-9223372036854775808", "(-9223372036854775807 - 1)")
        k = r.randrange(sum(l.startswith("fn work") for l in out))
        z, hh = r.choice(["[]", "xs", "ys", "xs[..]", "ys[..]", "xs[..]"]), r.choice(["fs", "gs", "fs[..]", "fs[..]"])
        out += [f"z{f} := {z}" if z != "[]" else f"z{f}: [int] := []", f"h{f} := {hh}"]
        out.append(f"work{k}!(xs, {r.choice(['ys', 'ys', 'xs'])}, z{f}, fs, {r.choice(['gs', 'gs', 'fs'])}, h{f}, {r.choice(whole if odd else [3, -8, 0])}, {r.randrange(-50, 50)}, {r.choice(['0.5', '-0.0', 'nan', '2.0'])}, {r.choice([0, 0, 0, 1, -2])}, {r.choice([n] * 6 + [n + 1, 5])}, {whole_start()}, {whole_start()}, {r.choice(['0.0', '-0.0', '-9.0', '-inf', 'inf', 'nan'])})")
        out.append(f"print! z{f}, each x in h{f} -> if x == x {{ bits(x) }} else {{ 1 }}")
    return ("// bt: wrapping\n" if r.random() < 0.2 else "") + "\n".join(out) + "\n"

def recursions(seed):
    """Functions that only calculate and call themselves: some stop, some never repeat, some run on several cores."""
    r = random.Random(seed)
    out = []
    names = []
    for f in range(r.randrange(1, 4)):
        n = r.randrange(1, 7)
        ps = [f"p{i}" for i in range(n)]
        def value(depth=0):
            if depth > 1 or r.random() < 0.4:
                return r.choice(ps + ["1", "3", "-2"] + (["4611686018427387904"] if r.random() < 0.05 else []))
            return f"({value(depth + 1)} {r.choice(['+', '-', '*', '%', '&', '^'])} {value(depth + 1)})"
        def call():
            down = r.choice(["p0 - 1", "p0 - 1", "p0 - 2", "p0 / 2"])
            return f"f{f}({', '.join([down] + [r.choice([p, p, value(), f'({value()}) % 5']) for p in ps[1:]])})"
        out.append(f"fn f{f}({', '.join(p + ': int' for p in ps)}) -> int {{")
        out.append(f"if p0 < {r.randrange(1, 4)} {{ return {value()} }}")
        if r.random() < 0.3:
            out.append(f"if {value()} == {r.randrange(9)} {{ return {call()} }}")
        if r.random() < 0.3:
            out.append(f"p0 = p0 - 1" if r.random() < 0.3 else f"t := 0\nfor i in 0..2 {{ t = (t + {call()}) % 1000 }}\nif t == 5 {{ return t }}")
        join = r.choice(["+", "-", "^", "*"])
        out.append(f"({call()} % {r.choice(['1000', '7', '4611686018427387904'])}) {join} {call()}")
        out.append("}")
        names.append((f"f{f}", n))
    for _ in range(r.randrange(2, 6)):
        name, n = r.choice(names)
        rest = "".join(f", {r.randrange(-9, 30)}" for _ in range(n - 1))
        out.append(f"print! {name}({r.randrange(0, 13)}{rest})" if r.random() < 0.7 else f"print! each i in 0..{r.choice([5, 200])} -> {name}(i % 12{rest})")
    return ("// bt: wrapping\n" if r.random() < 0.3 else "") + "\n".join(out) + "\n"

def pair_loops(seed):
    """Inner loops with decimals that run for several trips at once: guesses that are wrong, never end or would stop."""
    r = random.Random(seed)
    big = 9223372036854775807
    out = ["fn show(x: float) -> int { if x == x { bits(x) } else { 1 } }"]
    # Most of a loop has to be ordinary, or it ends at once and tests nothing.
    odd_one = lambda usual, others: r.choice(others) if r.random() < 0.12 else r.choice(usual)
    for f in range(r.randrange(1, 3)):
        out.append(f"fn go{f}!(n: int, most: int, h: float, k: float, xs: [float]) {{")
        out += ["t := 0", "s := 0.0", "last := 0", "z := 0.5", "w := 3", "c0 := 0.1", "g := 0"]
        rows = r.random() < 0.6
        # Changes by the same amount, but not on every trip: a guess that is sometimes wrong.
        odd = r.random() < 0.5
        if rows:
            out.append("for q in 0..4 {")
        style = r.randrange(4)
        if style == 0:
            out += ["p := 0", "while p < n {"]
        else:
            out.append(f"for p in {r.choice(['0', '0', '0', '1', '-5'])}..n {{")
        a = odd_one(["float(p) / 40.0 - 1.5", "float(p) / 90.0 - 0.6", "float(p % 7) * 0.3 - 1.0", "h * float(p) * 0.03"], ["h", "h * float(p)", "1.0 / float(p - 9)", "sqrt(float(p) - 5.0)", "xs[(p % 20 + 20) % 20]"])
        if odd:
            a = r.choice(["float(g % 9) * 0.1 - 0.4", "float(g) * 0.01", "float(p % 3) * 0.2 + float(g % 4) * 0.1"])
        row = ["float(q) * 0.2 - 0.3"] * 3 if rows else []
        out += [f"cx := {a}", f"cy := {odd_one(['k', 'k', 'float(p) / 150.0'] + row, ['h - k', 'z', '0.0 / 0.0'])}"]
        out.append(f"x := {odd_one(['0.0', '0.0', 'cx', 'float(p % 3) * 0.1'], ['h', 'z', 's'])}")
        out.append(f"y := {odd_one(['0.0', '0.0', 'cy'], ['-0.0', '1.0e308'])}")
        start = odd_one(["0", "0", "0", "p % 5"] + (["g % 6"] if odd else []), ["-1", "p", str(big - 40), "last", f"{big - 9}", "g"])
        out += [f"i := {start}", "u := 0"]
        limit = odd_one(["most", "most", "200", "50", "20 + p % 30", "p * 3"], ["13 - p % 5", "3"])
        body = [
            r.choice(["v := x * x - y * y + cx", "v := x * x - y * y + cx", "v := x * 0.5 + cx - y * 0.25", "v := (x + cx) / (y + 1.5) - h"]),
            r.choice(["y = 2.0 * x * y + cy", "y = 2.0 * x * y + cy", "y = y * 0.9 + cy * x", "y = -y * x + abs(cy)", "y = sqrt(y * y + cy) - x"]),
            "x = v",
        ]
        if r.random() < 0.3:
            body.insert(2, "v = v * 0.75 + y")
        if r.random() < 0.15:
            body.append("x = y\ny = v")
        r.random() < 0.3 and body.insert(r.randrange(len(body) + 1), r.choice(["u += i & 3", "u = u ^ i", "u = (u << 1) ^ i", f"u += {big // 60}", "u = ushr(u, 1) + 7", "u -= 5"]))
        plus = odd_one(["i += 1", "i += 1", "i += 2", "i = i + 3"], [f"i += {big // 100}", "i -= 1"])
        body.insert(r.choice([len(body), len(body), 0]), plus)
        inside = r.choice(["x * x + y * y <= 4.0"] * 3 + ["x * x + y * y < 1.0e300", "not (x * x + y * y > 9.0)", "x != y or x * y < 3.0", "abs(x) < 50.0", "x + y * h != 0.25"])
        test = f"i < {limit}"
        kind = r.randrange(6)
        if kind < 3:
            head = r.choice([f"{test} and {inside}", f"{inside} and {test}"])
        elif kind == 3:
            head = test
            body.insert(r.randrange(len(body) + 1), f"if {r.choice(['x > 2.0', 'y * y > 3.0', 'x * y == 0.75', 'x != x', 'u > 40'])} {{ break }}")
        elif kind == 4:
            head = f"{test} and {inside}"
            body.insert(r.randrange(len(body) + 1), r.choice(["if y > 1.5 { break }", "if i == 11 { break }", "if u == 6 { break }", "if x < -1.9 { u = 9\n break }"]))
        else:
            # Some of these never end, but only on trips that are not reached.
            head = inside
            body.insert(0, f"if i >= {r.choice(['400', 'most * 2'])} and p < {r.randrange(5, 60)} {{ break }}")
            out.insert(len(out) - 0, f"if p >= {r.randrange(1, 9)} and p % 5 == 4 {{ break }}" if r.random() < 0.5 else "if p > 4 { break }")
            if style == 0:
                out[-1] = "if p > 4 { break }"
        out += [f"while {head} {{"] + body + ["}"]
        after = ["t += i % 1000", "t = (t * 31 + u % 1000) % 1000003", "s = s * 0.5 + x", "last = i % 9", "z = y * 0.1", "w = w ^ i", "if i == 7 { print! p, i }", "print! p, i, show(x), show(y)",
                 "h = h + 0.01", "if p == 23 { t += int(xs[i % 40]) }", "if i > 45 and p > 30 { break }", "c0 = x", "if p % 11 == 3 { p2 := p\n t += p2 }"]
        if odd:
            out.append(r.choice(["if p % 3 != 1 { g += 1 }", "if i > 5 { g += 2 }", "if (t + i) % 4 != 0 { g += 1 }", "if t % 9 == 2 { g += 5 }", "if u != 3 { g -= 1 }"]))
        out += r.sample(after, r.randrange(1, 5)) + ["t = (t + i % 100 + u % 100) % 1000000"]
        if r.random() < 0.4:
            out.append("s = s * 0.5 + x + y")
        if style == 0:
            out.append(r.choice(["p += 1", "p += 1", "p += 2", "if i % 3 == 0 { p += 1 } else { p += 2 }"]))
        out.append("}")
        if rows:
            out.append("print! q, t")
            out.append("}")
        out += ["print! t, show(s), last, show(z), w, show(h), show(c0)", "}"]
        out.append(f"go{f}!(60, {r.choice(['200', '90'])}, 0.3, {r.choice(['0.25', '-0.1'])}, each j in 0..40 -> float(j) * 0.1 - 1.0)")
        for _ in range(r.randrange(0, 3)):
            out.append(f"go{f}!({r.choice(['60', '41', '9', '2', '1', '0', '150'])}, {r.choice(['200', '30', '7', '1', '0', '1500'])}, {r.choice(['0.3', '-0.7', '0.0', '0.0 / 0.0'])}, {r.choice(['0.25', '-0.1', '1.0e200', '0.0'])}, each j in 0..{r.choice(['20', '40'])} -> float(j) * 0.1 - 1.0)")
    return ("// bt: wrapping\n" if r.random() < 0.3 else "") + "\n".join(out) + "\n"

def core_loops(seed):
    """Loops long enough for all cores: totals, the best so far, stops, and one odd thing in some of them."""
    r = random.Random(seed)
    big = 9223372036854775807
    half = 1 << 62
    out = ["xs: [int] := []", "for i in 0..1000 { xs.push((i * 7919) % 1000 - 300) }"]
    for f in range(r.randrange(1, 3)):
        trips, inner = r.choice([(300000, 12), (60000, 60), (90, 40000), (2, 3000000), (3000000, 0)])
        lo = r.choice([1, -trips // 2, big - trips - 1]) if r.random() < 0.3 else 0
        start = {v: r.choice(["0", "-1", "7", "k"]) for v in ("t0", "t1", "t2", "b0", "b1", "w0", "w1", "u0")}
        def number(depth=0):
            if depth > 1 or r.random() < 0.35:
                return r.choice(["n", "v", "v", "i % 1000", "3", "-7", "k", "xs[v % 1000]"])
            return f"(({number(depth + 1)}) % 1009 {r.choice(['+', '-', '*', '&', '^'])} {number(depth + 1)})"
        def add(t):
            if r.random() < 0.15:
                start[t] = str(r.choice([half, half - 5, -half, half // 2]))
                return f"if n > {r.choice([trips // 2, trips - 9])} {{ {t} += {half} - (n + {r.randrange(2)}) % 2 * {half - 1} * 2 }}"
            if r.random() < 0.15:
                start[t] = str(r.choice([big - r.randrange(10**10), r.randrange(10**10) - big]))
            if r.random() < 0.1:
                start[t] = str(r.choice([half, half + 5]))
                return f"{t} += {number()}\n if n > {trips // 2} {{ {t} += {half}\n {t} -= {half} }}"
            return r.choice([f"{t} += {number()}", f"{t} -= {number()}", f"{t} = {t} + {number()}", f"if {number()} > 300 {{ {t} += 1 }}"])
        def best(b, w):
            part = r.choice(["v", "v", "v % 50", "0 - v", "v % 50 - 60", "v / 1000"])
            more = "" if r.random() < 0.3 else f"\n {w} = {r.choice(['i', 'n', number()])}"
            if b == "b0" and more: more += r.choice(["", f"\n u0 = {number()}"])
            test = r.choice([f"x > {b}", f"x > {b}", f"{b} < x", f"x < {b}", f"not (x <= {b})", f"x >= {b}"])
            return f"if true {{ x := {part}\n if {test} {{ {b} = x{more} }} }}"
        body = [add("t0"), add("t1"), best("b0", "w0")] + [add("t0"), best("b1", "w1"), add("t2")][:r.randrange(4)]
        within = [f"t2 += {r.choice(['1', 'v % 3', 'j'])}"] if r.random() < 0.4 else []
        if r.random() < 0.3:
            body.append(r.choice([
                "d0 = d0 + float(v) / 3.0", "if float(v) * 0.5 > d1 { d1 = float(v) * 0.5\n w1 = i }", "w0 = i", "t0 = t0 + t1", "t1 = t1 ^ v",
                "if v > 5 { q := t1 + 1\n t1 += v\n if v % 7 == 0 { t1 = q } }", "if t0 % 2 == 0 { t0 += 3 }", "t1 = v - t1", "t1 = t1 * 3 % 1000003",
                "if b0 > 3 { t1 += 1 }", "if w0 % 2 == 0 { t2 += 1 }", "b1 = max(b1, v)", "b0 = min(b0, v % 77)", "t2 += t1 & 1", "t1 += t1 & 3", "t1 += v\n t1 += t1 & 3", "t1 = t1 + v + t1 % 2",
                "xs[v % 1000] = n",
                "if v % 10007 == 5 { print! n }", "v = v + t1 % 2\n t2 += v",
            ]))
        if r.random() < 0.35:
            when = r.choice([r.randrange(trips), trips - 1, trips // 2, 1])
            body.insert(r.randrange(len(body) + 1), r.choice([
                f"if n >= {when} {{ t0 += xs[n + 1000] }}", f"t1 += 1000 / (n - {when})", f"if n >= {when} {{ t2 += {big}\n t2 += {big} }}",
                f"if n > {when} {{ t0 += {big // 3} }}", f"if n == {when} {{ break }}",
                f"if n == {when} {{ v = v / (v - v) }}\n while n > {when} and v >= 0 {{ v = (v + 1) % 1000 }}",
            ]))
        out.append(f"fn go{f}!(xs: [int], lo: int, hi: int, k: int) {{")
        out += [f"{v} := {x}" for v, x in start.items()] + ["d0 := 0.5", "d1 := 0.0"]
        out.append("for i in lo..hi {\nn := i - lo\nv := n * 31 % 1009")
        if inner:
            out += [f"for j in 0..{inner} {{", f"v = (v * {r.choice([31, 17])} + j) % 100003"] + within + ["}"]
        out += body + ["}", f"print! {', '.join(start)}, d0, d1", "}"]
        out.append(f"go{f}!(xs, {lo}, {lo + trips}, {r.randrange(-5, 50)})")
    return ("// bt: wrapping\n" if r.random() < 0.25 else "") + "\n".join(out) + "\n"

def known_lists(seed):
    """Functions that read the same lists again and again, while names, indexes, lengths and rows change in between."""
    r = random.Random(seed)
    lists, ints = ["a", "b", "c"], ["i", "j", "k"]
    def index():
        return r.choice(ints * 6 + ["0", "2", "i + 1", "len(a) - 1", "(i + j) / 2", "k & 3"])
    def place():
        return r.choice([f"{r.choice(lists)}[{index()}]"] * 6 + [f"g[{r.choice(['0', '1', 'k & 1'])}][{index()}]"])
    def value():
        return r.choice([place(), place(), place(), "s", "i", str(r.randrange(-9, 9)), f"({place()} ^ {place()})"])
    def test():
        return r.choice([f"{place()} < {value()}", f"{index()} < len({r.choice(lists)})", f"{place()} & 1 == 0", "i <= j"])
    def block(depth):
        out = []
        for _ in range(r.randrange(1, 5)):
            x, y, v = r.choice(lists), r.choice(lists), r.choice(ints)
            move = r.choice([f"{v} += {r.choice([1, 1, 2, 5])}", f"{v} -= 1", f"{v} = {r.choice(ints)}", f"{v} = len({x}) - 1"])
            out += r.choice([
                [f"s = (s ^ {value()}) & 65535"], [f"{place()} = {value()}"], [f"{place()} = {value()}"],
                [f"{r.choice(ints)} = {r.choice(ints)}"], [f"{r.choice(ints)} += 1"], [f"{r.choice(ints)} -= 1"], [f"k = {place()} & 7"],
                # The same element again, after its index moved on every way or on one of them.
                [f"s += {x}[{v}] & 63", move, f"s += {x}[{v}] & 63"], [f"if {test()} {{", f"s += {x}[{v}] & 63", "}", f"s += {x}[{v}] & 63"],
                [f"s += {x}[{v}] & 63", f"if {test()} {{", move, "}", f"{x}[{v}] = s"],
                [f"t = {x}[i]", f"{x}[i] = {x}[j]", f"{x}[j] = t"], [f"q[{index()}] = {test()}"], [f"if q[{index()}] {{ s += 1 }}"],
                [r.choice([f"if len({x}) < 40 {{ {x}.push({value()}) }}", f"{x} = {y}", f"g[k & 1] = {x}", f"{x} = g[k & 1]", f"s = s ^ more({x})", f"{x} = [s, i, j, 4, 5, 6]"])],
            ])
        if depth < 3:
            for _ in range(r.randrange(0, 3)):
                inner = block(depth + 1)
                if r.random() < 0.5:
                    out += [f"if {test()} {{", *inner, "}" if r.random() < 0.5 else "} else {"]
                    if out[-1] != "}":
                        out += block(depth + 1) + ["}"]
                else:
                    # A counter for each depth, so that a loop that ran often does not cut the next one short.
                    out += [f"n{depth} = 0", f"while {test()} {{", f"n{depth} += 1", f"if n{depth} > {r.choice([3, 9, 20])} {{ {r.choice(['break', 'break', 'return s'])} }}", *inner, r.choice(["i += 1", "j -= 1", "k = (k + 1) & 3"]), "}"]
        return out
    out = ["fn more(xs: [int]) -> int {", "if len(xs) < 30 { xs.push(7) }", "xs[0]", "}"]
    out += ["fn work(a: [int], b: [int], c: [int], g: [[int]], q: [bool], i: int, j: int) -> int {", "s := 0", "k := 1", "n0 := 0", "n1 := 0", "n2 := 0", "t := 0", *block(0), "s", "}"]
    size = r.choice([6, 9, 14])
    out += [f"x := each i in 0..{size} -> (i * 7 - 20) ^ 5", f"y := each i in 0..{r.choice([size, 5])} -> i * 3", f"q := each i in 0..{size + 6} -> i % 3 == 0", "g := [x, y]"]
    for _ in range(3):
        out += [f"print! work({r.choice('xy')}, {r.choice('xy')}, {r.choice('xy')}, g, q, {r.randrange(0, 4)}, {r.randrange(2, 6)})", "print! x, y, g, q"]
    return "\n".join(out) + "\n"

def mixed_calls(seed):
    """Functions with one to nine parameters that call each other with those parameters in another order."""
    r = random.Random(seed)
    kinds = [["int"] + [("float" if r.random() < 0.15 else "int") for _ in range(r.randrange(9))] for _ in range(r.randrange(1, 4))]
    if r.random() < 0.7:
        kinds = [["int"] * len(k) for k in kinds]
    out = []
    for f, params in enumerate(kinds):
        ints = [f"p{i}" for i, k in enumerate(params) if k == "int"]
        kept = [f"k{i}" for i in range(r.choice([0, 0, 1, 3, 12]))]
        def argument(kind):
            if kind == "float":
                return r.choice([f"p{i}" for i, k in enumerate(params) if k == "float"] + ["0.5", f"float({r.choice(ints)})"])
            return r.choice([r.choice(ints)] * 6 + kept[:3] + [f"({r.choice(ints)} ^ {r.choice(ints)})", f"{r.choice(ints)} % 100 + {r.randrange(9)}", str(r.randrange(-9, 9)), str(1 << r.randrange(31, 62))])
        def call():
            g = r.randrange(len(kinds))
            args = [argument(k) for k in kinds[g][1:]]
            if r.random() < 0.4 and kinds[g] == params:
                args = [f"p{i}" for i in range(1, len(params))]
                for i, k in enumerate(params[1:]):
                    j = r.randrange(len(args))
                    if params[j + 1] == k:
                        args[i], args[j] = args[j], args[i]
            return f"f{g}({', '.join([r.choice(['p0 - 1', 'p0 - 1', 'p0 - 2'])] + args)})"
        mix = " ^ ".join(f"int({p} * 4.0) % 1000 * {i + 1}" if k == "float" else f"({p} % 100003) * {i + 1}" for i, (p, k) in enumerate((f"p{i}", k) for i, k in enumerate(params)))
        out += [f"fn f{f}({', '.join(f'p{i}: {k}' for i, k in enumerate(params))}) -> int {{", f"if p0 < 1 {{ return {mix} }}"]
        out += [f"{k} := {r.choice(ints)} % 1009 + {i}" for i, k in enumerate(kept)]
        out += [f"a := {call()}"] + ([f"b := {call()}"] if r.random() < 0.6 else ["b := 1"])
        out += [f"a % 100019 * 3 ^ b ^ {' ^ '.join([mix] + kept)}", "}"]
    for _ in range(5):
        f = r.randrange(len(kinds))
        out.append(f"print! f{f}({', '.join([str(r.randrange(9))] + [str(r.randrange(-99, 99)) if k == 'int' else str(r.randrange(99) / 4) for k in kinds[f][1:]])})")
    return "\n".join(out) + "\n"

def maps(seed):
    """Maps that grow, lose keys and are searched in loops, with keys that share a place in the table."""
    r = random.Random(seed)
    out = []
    for m in range(r.randrange(1, 4)):
        text = r.random() < 0.5
        key = (lambda e: f'"{r.choice(["", "k", "a longer key "])}{{{e}}}"') if text else (lambda e: e)
        step = r.choice(["1", "7", "1024", "4294967296", "-3"])
        some = lambda: key(f"(i * {r.choice(['1', '1', '5'])} + {r.randrange(9)}) % {r.choice([3, 40, 700])} * {step}")
        out.append(f"m{m}: {{{'str' if text else 'int'}: int}} := {{}}\nt{m} := 0")
        for _ in range(r.randrange(2, 6)):
            body = [r.choice([
                f"m{m}[{some()}] = (m{m}[{some()}] ?? {r.randrange(5)}) + i % 7",
                f"m{m}[{some()}] = i",
                f"t{m} += m{m}[{some()}] ?? -1",
                f"if (m{m}[{some()}] ?? 0) > 3 {{ t{m} += 1 }}",
                f"if i % 3 == 0 {{ remove(m{m}, {some()}) }}",
            ]) for _ in range(r.randrange(1, 4))]
            out.append(f"for i in 0..{r.choice([5, 60, 900])} {{\n" + "\n".join(body) + "\n}")
        out.append(f"s{m} := 0\nfor k in keys(m{m}) {{ s{m} = (s{m} * 31 + (m{m}[k] ?? 0)) % 1000003 }}\nprint! len(m{m}), t{m}, s{m}, keys(m{m})")
        if r.random() < 0.2:
            out.append(f"print! m{m}[{key('123456')}]")
    return "\n".join(out) + "\n"

def signs(seed):
    """Numbers that stay above zero, or almost do, and are divided by constants."""
    r = random.Random(seed)
    out = []
    by = lambda: r.choice(["2", "3", "7", "8", "10", "64", "100", "1000", "65536", "2147483648", "1000003", "4611686018427387904", "9223372036854775807"])
    for f in range(r.randrange(1, 4)):
        names = ["a", "b", "n"]
        some = lambda: r.choice(names)
        def value(depth=0):
            if depth > 1 or r.random() < 0.3:
                return r.choice([some(), some(), str(r.choice([0, 1, 2, 5, 255, 12345]))])
            k = r.choice(["+", "+", "*", "-", "%", "%", "/", "/", "&", ">>"])
            return f"({value(depth + 1)} {k} {by() if k in '%/' else r.randrange(1, 40) if k == '>>' else value(depth + 1)})"
        out.append(f"fn f{f}(n: int, b: int) -> int {{\na := {r.choice(['0', '1', '12345', 'n', '9223372036854775807', '-1'])}")
        if r.random() < 0.5:
            out.append(f"if {r.choice(['n', 'b'])} {r.choice(['<', '<='])} {r.choice(['0', '1', '-1'])} {{ return {value()} }}")
        loop = r.choice([f"for i in 0..{r.choice(['5', '40', 'n % 30'])} {{", "i := 0\nwhile i < 25 {\ni += 1", "i := 60\nwhile i > 0 {\ni = i / 2", "i := 20\nwhile i >= 0 {\ni = i - 3"])
        out.append(loop)
        names.append("i")
        for _ in range(r.randrange(1, 4)):
            x = r.choice(["a", "a", "b"])
            line = r.choice([f"{x} = {value()}", f"{x} = {value()} % {by()}", f"{x} = {some()} / {by()}", f"{x} += {some()} % {by()}", f"{x} = ({x} * {r.choice(['3', '1103515245', '31'])} + {some()}) % {by()}", f"{x} = {x} - {r.choice(['1', 'i', '100'])}", f"{x} = (({x} & 9223372036854775807) + ({some()} & 9223372036854775807)) {r.choice(['%', '/'])} {by()}", f"{x} += {x}"])
            out.append(f"if {some()} {r.choice(['>', '>=', '<', '=='])} {r.choice(['0', '1', '10', some()])} {{ {line} }}" if r.random() < 0.3 else line)
        out.append("}")
        names.pop()
        out.append(f"(a % {by()}) ^ (b / {by()}) ^ ({value()})\n}}")
        out += [f"print! f{f}({n}, {b})" for n, b in [(r.choice([0, 1, 7, 100, 1 << 40]), r.choice([0, 1, 9, 5000, 1 << 62])) for _ in range(3)] + [(r.randrange(-50, 50), r.randrange(-99, 99))]]
    return ("// bt: wrapping\n" if r.random() < 0.4 else "") + "\n".join(out) + "\n"

def tight_numbers(seed):
    """Products next to the largest number, tests of single bits, and halves of numbers that are even only on some ways."""
    r = random.Random(seed)
    big = 9223372036854775807
    names = ["x", "y", "z"]
    def number():
        c = r.choice([2, 3, 5, 7, 10, 1103515245])
        return r.choice([str(r.randrange(-40, 40))] * 3 + [str(big // c + r.randrange(-1, 2)), f"(-{big // c + r.randrange(-1, 2)})", str(big - r.randrange(3)), str(1 << r.randrange(40, 63))])
    def value():
        v = r.choice(names)
        return r.choice([v, f"{v} * {r.choice([2, 3, 3, 4, 5, 7, 10, 31, -3, 1103515245])}", f"{v} * {r.choice(names)}", f"{v} / {r.choice([2, 2, 4, 8, 3])}", f"{v} % {r.choice([2, 4, 1000])}", f"{v} >> 1", f"{v} + 1", f"{v} - {r.choice(names)}", str(r.randrange(-9, 9))])
    def test(v):
        m = r.choice([2, 2, 2, 4, 8])
        return r.choice([f"{v} % {m} == 0"] * 3 + [f"{v} % {m} != 0", f"{v} & {m - 1} == 0", f"{v} & {r.choice([1, 2, 5, 6, 64, 1 << 40, -8])} {r.choice(['==', '!='])} 0", f"{v} & {r.choice(names)} == 0", f"{v} < {r.choice(names)}"])
    def block(depth):
        out = []
        for _ in range(r.randrange(1, 4)):
            v, w, by = r.choice(names), r.choice(names), r.choice([2, 2, 4, 8])
            change = r.choice([[], [], [], [f"{v} += 1"], [f"{v} = {w}"], [f"if {test(w)} {{ {v} = {value()} }}"]])
            out += r.choice([[f"{v} = {value()}"], [f"h = h ^ ({value()})"], [f"if {test(v)} {{", *change, f"{r.choice([v, w])} = {v} / {by}", f"}} else {{ {r.choice([f'{v} = 3 * {v} + 1', f'h = h ^ {v} / 2'])} }}"]])
            if depth < 2 and r.random() < 0.5:
                out += [f"n{depth} = 0", f"while {test(v)} {{", f"n{depth} += 1", f"if n{depth} > {r.choice([3, 20])} {{ break }}", *block(depth + 1), "}"]
        return out
    out = ["fn work(x: int, y: int, z: int) -> int {", "h := 0", "n0 := 0", "n1 := 0", *block(0), "h ^ x ^ y * 0 ^ z", "}"]
    out += [f"print! work({number()}, {number()}, {number()})" for _ in range(6)]
    return "\n".join(out) + "\n"

def text_loops(seed):
    """Loops that make text, twice: as they are, and with a list of lists that grows, which keeps the text of each
    trip. Whether a trip frees its text may never show, so a program that prints DIFFERENT has found a mistake."""
    r = random.Random(seed)
    helpers = """fn tag(n: int) -> str { "<{n}>" }
fn stash(rows: [[int]], xs: [int]) { rows.push(xs) }
fn pick(words: [str], n: int) -> str {
for i, w in words { if len("{w}{i}") > n { return w } }
"none"
}
fn listed(n: int) -> [int] {
for i in 0..9 { if len("{i * n}") > 1 { return [i, n] } }
[]
}
"""
    def text():
        return r.choice(['"{i}"', '"t{n}"', 't', 't', 'last', 'tag(i)', 'tag(n % 7)', 'pick(seen, i)', 'pick(["ab", "abc"], n % 5)', '"{t}{t}"',
                         'str(n * i)', 'upper(t)', 'repeat(t, 2)', '(by[t] ?? "no")', 'join(["a", t], "-")', '"{xs}"', 't[0..1]'])
    def lines(depth):
        out = []
        for _ in range(r.randrange(1, 6)):
            pick = r.random()
            if pick < 0.45:
                out.append(r.choice([f"last = {text()}", f"seen.push({text()})", f"by[{text()}] = {text()}", f"box.name = {text()}", f"t = {text()}",
                                     f"n = (n + len({text()})) % 1000", f"if len({text()}) > 3 {{ last = t }}", "last, n = (t, n + 1)"]))
            elif pick < 0.6:
                out.append(r.choice([f"t += {text()}", f"if len(last) < 200 {{ last += {text()} }}", f"if len(last) < 200 {{ last = last + {text()} }}",
                                     "xs.push(i)", "n += sum(xs) % 7", "box.items.push(i)", f"n += [< len({text()}) >]", "n += len(seen)"]))
            elif pick < 0.8:
                out.append(f"if n % {r.randrange(2, 6)} == {r.randrange(3)} {{ {r.choice(['continue', 'break', 'return ' + text()])} }}")
            elif depth < 2:
                out += block(depth + 1)
        return out
    loops = iter(range(10**6))
    def block(depth):
        at = next(loops)
        j = f"j{at}"
        kind = r.randrange(4)
        head = [f"for {j} in 0..{r.randrange(1, 7)} {{", f"for {j}, w{at} in split(\"a,bb,ccc\", \",\") {{", f"{j} := 0\nwhile {j} < {r.randrange(1, 7)} {{\n{j} += 1", f"for {j} in [3, 1, 2] {{"][kind]
        # A list that is stored and then changes would show a copy. One such line, so that nothing else refuses the loop.
        store = r.choice(["rows.push(xs)", "stash(rows, xs)", "ys = xs", "box.items = xs", "ys, n = (xs, n)", "rows[0] = xs", "hold(xs)", "last = f(i)"]) + "\nxs.push(8)"
        return [head, f"i := {j}", f"xs := [{j}]", f"t := {r.choice(['tag(i)', chr(34) + '{i}' + chr(34), chr(34) + 'k' + chr(34)])}", "OFF"] + lines(depth) + ([store] if r.random() < 0.4 else []) + ["}"]
    out = [helpers, "type Box { name: str, items: [int] }"]
    for f in range(r.randrange(1, 4)):
        body = block(1) + (block(1) if r.random() < 0.5 else [])
        for name, off in ((f"a{f}", ""), (f"b{f}", "off.push([0])\noff[0] = [0]")):
            out += [f"fn {name}(n: int) -> str {{", 'i := 0', 't := "t"', 'last := ""', "xs := [n]", "ys := [n]", "seen := [\"s\"]", "by: {str: str} := {}", 'box := Box { name: "b", items: [] }',
                    "rows := [[n]]", "off: [[int]] := []", 'f := fn(k: int) -> str { "{k}" }', "hold := fn(xs: [int]) { rows.push(xs) }"]
            out += [off if x == "OFF" else x for x in body if x]
            out += ['"{n} {t} {last} {xs} {ys} {seen} {by} {box} {rows}"', "}"]
        for n in (0, r.randrange(1, 60)):
            out += [f"r{f}_{n} := a{f}({n})", f"print! r{f}_{n}", f"if r{f}_{n} != b{f}({n}) {{ print! \"DIFFERENT\" }}"]
    return "\n".join(out) + "\n"

def lanes_on_cores(seed):
    """Loops on all cores whose inner loops run for several trips at once: wrong guesses, stops, trips without an end."""
    r = random.Random(seed)
    rows, trips = r.choice([(300, 100), (90, 400), (1500, 20)])
    out = ["fn go!(k: int, h: float) {", f"t := {r.choice(['0', 'k', '-5', '4611686018427387000'])}", "u := 0", "best := -1", "at := 0", f"for p in 0..{rows} {{"]
    # The stops come late, so that later slices are already at work when an earlier one stops.
    when = r.choice([rows // 2, rows - 2, rows // 3, rows // 70 + 1])
    stop = r.randrange(6)
    if stop == 0: out.append(f"t += 100 / ({when} - p)")
    out += [f"step := if p > {when} and k == 3 {{ 0 }} else {{ 1 }}" if stop == 0 else f"step := {r.choice(['1', '1', '1 + p % 2', '3'])}"]
    out += [f"far := {f'p * p * {9223372036854775807 // (when * when * 150)}' if stop == 1 else 'p % 4'}", f"for q in 0..{trips} {{"]
    out += [f"cx := {r.choice([f'float(q) / {trips / 2} - 1.5', 'float(q % 9) * 0.1 - 0.4', 'h * float(q)', 'float(q * q % 17) * 0.05 - 0.5'])}",
            f"cy := {r.choice([f'float(p) / {rows / 2} - 1.0', 'h * 0.1', 'float(p % 5) * 0.1', 'float(p + q) * 0.0001'])}",
            f"x := {r.choice(['0.0', '0.0', 'cx'])}", f"y := {r.choice(['0.0', '0.0', 'cy'])}", f"i := {r.choice(['0', '0', 'q % 4'])}", "w := far"]
    body = ["v := x * x - y * y + cx", r.choice(["y = 2.0 * x * y + cy", "y = -y * x + abs(cy)", "y = 2.0 * x * y + cy * h"]), "x = v",
            f"w {r.choice(['+=', '+=', '^='])} {'far' if stop == 1 else r.choice(['i', '3', 'i & 5'])}"]
    body.insert(r.choice([0, len(body)]), "i += step")
    if r.random() < 0.3: body.insert(r.randrange(len(body) + 1), r.choice(["if x > 1.5 { break }", "if i == 77 { break }", "if y != y { break }"]))
    limit = r.choice(["400", "300", "200 + p % 50", "150 + q * 3"])
    out += [f"while {r.choice([f'i < {limit} and x * x + y * y <= 4.0', f'x * x + y * y <= 4.0 and i < {limit}', f'i < {limit}'])} {{"] + body + ["}"]
    out += r.sample(["t += i", "t += i % 7 * q", "u += w % 1000", "if i > best { best = i\n at = p * 1000 + q }", "if x > 0.1 { u += 1 }", "t -= w & 255"], r.randrange(1, 5))
    if stop == 2: out.append(f"if p == {when} and q == 7 {{ t += 1 / (p - {when}) }}")
    if stop == 3: out.append(f"if p > {when} {{ t += {(1 << 62) - 1}\n t -= {(1 << 62) - 1} }}")
    out += ["}", "}", "print! t, u, best, at", "}", f"go!({r.choice(['3', '3', '8'])}, {r.choice(['0.01', '0.003', '0.5'])})"]
    return "\n".join(out) + "\n"

def fuzz_lists(first, count, make=list_loops, target=None):
    """-O0 against Hyper-O: output, message and exit code."""
    from concurrent.futures import ThreadPoolExecutor
    began, spent = time.time(), {"building": [], "running": []}
    def timed(what, *args):
        start = time.time()
        try:
            return run(*args)
        finally:
            spent[what].append(time.time() - start)
    def one(seed):
        with tempfile.TemporaryDirectory() as d:
            src, text, want = os.path.join(d, "p.bt"), make(seed), None
            open(src, "w").write(text)
            def failed(why):
                print(f"seed {seed} of {make.__name__}: {' '.join(flags)} {why}", flush=True)  # now, as the next build may take long
                return seed, False, want[0] if want else 0
            ways = [(["-O0"], None), (["--hypo", "1"], None), (["--hypo", "deep+simd+threads+memo"], None), (["--hypo", "simd" if make is pair_loops else "ahead"], None)]
            if make in (lane_loops, pair_loops, total_loops) and (target or "").endswith("-x64"):
                # Rosetta can run AVX2, but says so only when told to. Without it the program takes its narrow loops.
                wide = "deep+simd+cpu" if make is total_loops else "cpu"
                ways += [(["--hypo", wide], "1")] + ([(["--hypo", wide], "0")] if target == "macos-x64" and HALF != "intel" else [])
                if HALF == "arm":
                    ways = [ways[0], ways[-1]]
            for flags, avx in ways:
                exe = os.path.join(d, flags[0].strip("-") + ".exe")
                try:
                    built = timed("building", [BT, "build", *flags, src, "-o", exe] + (["--target", target] if target else []), d, 900)
                except subprocess.TimeoutExpired:
                    return failed("is still building after 900 s")
                if built[0] != 0:
                    return failed(f"does not build: {built[2][:300]}")
                try:
                    got = timed("running", [exe], d, 3 if make is pair_loops and not want else 60, avx)
                except subprocess.TimeoutExpired:
                    if not want:
                        return seed, True, 0  # It never ends, so there is nothing to compare.
                    return failed("never ends")
                want = want or got
                # When several threads stop at once, their messages mix in another way each time.
                same = got[0] == want[0] if "each i in" in text and want[0] != 0 else got == want
                if not same or "DIFFERENT" in got[1]:
                    return failed("prints DIFFERENT" if same else f"differs from -O0 (exit {got[0]}; -O0 has {want[0]})")
            return seed, True, want[0]
    # macOS checks each new program for about 0.3 seconds before its first run, and only waits meanwhile.
    with ThreadPoolExecutor(12 if platform.system() == "Darwin" else 4) as pool:
        results = list(pool.map(one, range(first, first + count)))
    bad = [r[0] for r in results if not r[1]]
    print(f"{count} programs of {make.__name__}, {sum(r[2] != 0 for r in results)} of them stop, {len(bad)} failing" + (f": seeds {bad[:10]}" if bad else ""))
    each = ", ".join(f"{what} {sum(t) / max(len(t), 1) * 1000:.0f} ms (longest {max(t, default=0):.0f} s)" for what, t in spent.items())
    print(f"    {target or 'this computer'}, {time.time() - began:.0f} s; each program: {each}", flush=True)
    return len(bad)

# A busy Intel runner needs minutes for what takes seconds elsewhere; the time limit of the job catches what hangs.
def run(cmd, cwd, timeout=300, avx=None):
    env = {**os.environ, "ROSETTA_ADVERTISE_AVX": avx} if avx else None
    p = subprocess.run(cmd, capture_output=True, text=True, cwd=cwd, timeout=timeout, env=env)
    return p.returncode, p.stdout, p.stderr

def main():
    first, count = int(sys.argv[1]) if len(sys.argv) > 1 else 0, int(sys.argv[2]) if len(sys.argv) > 2 else 200
    host = {"Darwin": "macos", "Linux": "linux", "Windows": "windows"}[platform.system()]
    cpu = "arm64" if platform.machine().lower() in ("arm64", "aarch64") else "x64"
    targets = [f"{host}-{cpu}"]
    if host == "macos" and cpu == "arm64":
        if subprocess.run(["arch", "-x86_64", "/usr/bin/true"], stderr=subprocess.DEVNULL).returncode == 0:
            targets.append("macos-x64")
        else:
            print("skipped: programs for Intel Macs, which need Rosetta")
    targets += ["wasm"] if NODE else []
    failures = 0 if HALF == "intel" else fuzz_lists(first, count * 10) + fuzz_lists(first, count * 10, known_lists) + fuzz_lists(first, count * 10, maps) + fuzz_lists(first, count * 10, signs) + fuzz_lists(first, count * 5, text_loops) if HYPO else 0
    for t in (targets if HYPO else []):
        if t == "macos-x64" and HALF == "arm":
            failures += fuzz_lists(first, count * 5, lane_loops, t) + fuzz_lists(first, count * 8, total_loops, t) + fuzz_lists(first, count * 8, pair_loops, t)
        elif t != "wasm":
            failures += fuzz_lists(first, count * 10, tight_numbers, t) + fuzz_lists(first, count * 8, mixed_calls, t) + fuzz_lists(first, count * 5, lane_loops, t) + fuzz_lists(first, count * 8, total_loops, t) + fuzz_lists(first, count * 5, recursions, t) + fuzz_lists(first, count * 3, core_loops, t) + fuzz_lists(first, count * 3, lanes_on_cores, t) + fuzz_lists(first, count * 8, pair_loops, t)
    if HALF == "intel":
        sys.exit(1 if failures else 0)
    with tempfile.TemporaryDirectory() as d:
        for seed in range(first, first + count):
            problems = []
            def problem(what):
                problems.append(what)
                print(f"seed {seed}: {what}", flush=True)  # now, as the next build may take long
            def go(*args):
                try:
                    return run(*args)
                except subprocess.TimeoutExpired:
                    print(f"seed {seed}: took too long", flush=True)
                    raise
            src = os.path.join(d, "p.bt")
            open(src, "w").write(Gen(seed).program())
            want = go([BT, "run", "--interpret", src], d)
            if want[0] != 0:
                problem(f"interpreter failed: {want[2][:300]}")
            # A program that prints something else must never be called identical.
            import re
            text = open(src).read()
            at = [m for m in re.finditer(r"(?<![\w.])\d+(?![\w.])", text)]
            if at and want[0] == 0:
                m = at[len(at) // 2]
                mutant = os.path.join(d, "q.bt")
                open(mutant, "w").write(text[:m.start()] + str(int(m.group()) + 1) + text[m.end():])
                other = go([BT, "run", "--interpret", mutant], d)
                if other[:2] != want[:2] and go([BT, "same", src, mutant], d)[0] == 0:
                    problem("bt same called two programs that print different things identical")
            # No optimisation level may change a result.
            for level in ("-O0", "-O1", "-O3") + (("--hypo=deep+simd+threads+memo", "--hypo=ahead") if HYPO else ()):
                lexe = os.path.join(d, "level" + (".exe" if os.name == "nt" else ""))
                got = go([BT, "build", *level.split("="), src, "--target", targets[0], "--strip", "-o", lexe], d)
                if got[0] != 0:
                    problem(f"{level} build: {got[2][:300]}")
                    continue
                got = go([lexe], d)
                if got[:2] != want[:2]:
                    problem(f"{level} differs (exit {got[0]}) {got[2][:200]}")
            for t in targets:
                exe = os.path.join(d, t + (".exe" if os.name == "nt" else ""))
                how = [NODE, "--no-warnings", WASM] if t == "wasm" else []
                got = go([BT, "build", src, "--target", t, "--strip", "-o", exe], d)
                if got[0] != 0:
                    problem(f"{t} build: {got[2][:300]}")
                    continue
                got = go(how + [exe], d)
                if got[:2] != want[:2]:
                    problem(f"{t} differs (exit {got[0]}) {got[2][:200]}")
                back = os.path.join(d, "back.bt")
                step = go([BT, "decompile", exe, "-o", back], d)
                if step[0] == 0:
                    step = go([BT, "build", back, "--target", t, "-o", exe + "2"], d)
                if step[0] != 0:
                    problem(f"{t} round trip: {step[2][:300]}")
                    continue
                got = go(how + [exe + "2"], d)
                if got[:2] != want[:2]:
                    problem(f"{t} translated differs (exit {got[0]}) {got[1][-200:]!r}")
            if problems:
                failures += 1
                keep = os.path.abspath(f"fuzz-fail-{seed}.bt")
                open(keep, "w").write(open(src).read())
                print(f"seed {seed}: kept {keep}", flush=True)
                if failures >= 5:
                    break
    print(f"{count} programs, {failures} failing")
    sys.exit(1 if failures else 0)

if __name__ == "__main__":
    main()
