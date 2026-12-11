#!/usr/bin/env python3
"""Differential test of the decompiler: random C programs, run as compiled and as translated.

usage: python3 -I tests/fuzz_c.py [FIRST [COUNT]]     (macOS; needs cc; BT picks the bt binary,
ARCH=x86_64 tests Intel programs, which run under Rosetta)
A translation that stops with a message is counted apart: only different output is a failure.
"""
import os
import random
import subprocess
import sys
import tempfile
from pathlib import Path

BT = os.environ.get("BT", str(Path(__file__).resolve().parent.parent / "target/release/bt"))
TYPES = ["int8_t", "uint8_t", "int16_t", "uint16_t", "int32_t", "uint32_t", "int64_t", "uint64_t"]
LEVELS = ["-O0", "-O1", "-O2", "-Os"]
ARCH = os.environ.get("ARCH", "arm64")


def constant(r):
    return r.choice([
        str(r.randrange(-8, 9)), str(r.randrange(-100000, 100000)), "0x%xULL" % (1 << r.randrange(64)),
        "0x%xULL" % ((1 << r.randrange(1, 64)) - 1), "0x%xULL" % r.getrandbits(64), "0x00ff00ff00ff00ffULL",
    ])


def expression(r, names, depth):
    if depth <= 0 or r.random() < 0.25:
        return r.choice(names) if r.random() < 0.7 else constant(r)
    a = expression(r, names, depth - 1)
    b = expression(r, names, depth - 1)
    t = r.choice(TYPES)
    wide = "uint64_t" if "64" in t else "uint32_t"
    bits = 64 if "64" in t else 32
    kind = r.randrange(12)
    if kind < 3:
        return f"(({t})(({wide})({a}) {r.choice(['+', '-', '*'])} ({wide})({b})))"
    if kind == 3:
        return f"(({t})(({a}) {r.choice(['&', '|', '^'])} ({b})))"
    if kind == 4:
        return f"(({t})(({a}) {r.choice(['&', '|', '^'])} ~({b})))"
    if kind == 5:
        shift = r.choice([f"(({b}) & {bits - 1})", str(r.randrange(bits))])
        if r.random() < 0.5:
            return f"(({t})(({wide})({a}) << {shift}))"
        return f"(({t})(({t if bits == 64 or '32' in t else 'int32_t'})({a}) >> {shift}))"
    if kind == 6:
        divisor = f"(({t})(({b}) | 1))"
        return f"(({t})(({t})({a}) == ({t})((({wide})1) << {bits - 1}) ? 1 : ({t})({a}) {r.choice(['/', '%'])} {divisor}))"
    if kind == 7:
        c = r.choice(["<", "<=", ">", ">=", "==", "!="])
        return f"((({t})({a}) {c} ({t})({b})) ? ({expression(r, names, depth - 1)}) : ({expression(r, names, depth - 1)}))"
    if kind == 8:
        c = r.choice(["<", "<=", ">", ">=", "==", "!="])
        d = r.choice(["<", "<=", ">", ">=", "==", "!="])
        join = r.choice(["&&", "||"])
        return f"((({t})({a}) {c} ({t})({b})) {join} (({t})({expression(r, names, depth - 1)}) {d} ({t})({constant(r)})))"
    if kind == 9:
        return f"(({t})({a}))"
    if kind == 10:
        return f"(({t})__builtin_{r.choice(['clzll', 'bswap64'])}((uint64_t)({a}) | 1))"
    n = r.randrange(bits)
    return f"(({t})((({wide})({a}) >> {n}) | (({wide})({b}) << {(bits - n) % bits})))"


def program(seed):
    r = random.Random(seed)
    names = [f"v{i}" for i in range(6)]
    out = ["#include <stdio.h>", "#include <stdint.h>", "#include <stdlib.h>", "#include <string.h>",
           "struct pair { int32_t a; int64_t b; int16_t c; uint8_t d; };",
           "static int64_t table[16];", 'static const char *words[] = {"alpha", "beta", "gamma", "delta"};']
    for f in range(3):
        params = ", ".join(f"{r.choice(TYPES)} {n}" for n in names[:4])
        out.append(f"__attribute__((noinline)) static {r.choice(TYPES)} f{f}({params}) {{")
        out.append(f"    uint64_t v4 = {expression(r, names[:4], 3)}, v5 = {expression(r, names[:4], 3)};")
        for _ in range(r.randrange(2, 6)):
            out.append(f"    v{r.randrange(6)} = {expression(r, names, 3)};")
        cases = r.sample(range(12), r.randrange(4, 10))
        out.append(f"    switch (({names[r.randrange(6)]}) & 15) {{")
        for c in cases:
            out.append(f"    case {c}: v4 += {expression(r, names, 2)}; {r.choice(['break;', 'break;', ''])}")
        out.append(f"    default: v5 ^= {constant(r)}; }}")
        out.append(f"    return v4 ^ (v5 * 31) ^ {expression(r, names, 2)};\n}}")
    out.append("int main(int argc, char **argv) {")
    out.append(f"    uint64_t seed = argc > 1 ? strtoull(argv[1], 0, 10) : {r.getrandbits(32)}ULL;")
    out.append("    struct pair p[8]; char text[64]; uint64_t h = 1469598103934665603ULL;")
    out.append("    for (int i = 0; i < 16; i++) table[i] = (int64_t)(seed * (i + 1) * 2654435761ULL);")
    out.append("    for (int i = 0; i < 8; i++) { p[i].a = (int32_t)table[i]; p[i].b = table[i + 8]; p[i].c = i * 7919; p[i].d = i * 37; }")
    out.append("    for (int i = 0; i < 40; i++) {")
    out.append("        uint64_t x = table[i & 15], y = table[(i * 7 + 3) & 15];")
    for f in range(3):
        out.append(f"        h = (h ^ (uint64_t)f{f}(x, y, h, i)) * 1099511628211ULL;")
    out.append("        table[(h >> 7) & 15] += p[h & 7].a + p[(h >> 3) & 7].b + p[i & 7].c - p[(i + 1) & 7].d;")
    out.append('        snprintf(text, sizeof text, "%s-%d-%llx", words[h & 3], (int)(h >> 40), (unsigned long long)h);')
    out.append("        h += strlen(text) + (unsigned char)text[h % strlen(text)];")
    out.append('        if (i % 8 == 0) printf("%d %s %lld %u\\n", i, text, (long long)p[i / 8].b, (unsigned)h);')
    out.append('    }\n    printf("%llu\\n", (unsigned long long)h);\n    fprintf(stderr, "done %s\\n", words[h % 4]);')
    out.append("    return (int)(h % 7);\n}")
    return "\n".join(out) + "\n"


def run(args):
    p = subprocess.run(args, capture_output=True, text=True, timeout=120)
    return p.returncode, p.stdout, p.stderr


def main():
    first = int(sys.argv[1]) if len(sys.argv) > 1 else 0
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 40
    failures, stops = [], {}
    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        for seed in range(first, first + count):
            level = LEVELS[seed % len(LEVELS)]
            (d / "p.c").write_text(program(seed))
            subprocess.run(["cc", "-arch", ARCH, level, "-w", "-fno-vectorize", "-fno-slp-vectorize", d / "p.c", "-o", d / "orig"], check=True)
            made = run([BT, "decompile", d / "orig", "-o", d / "p.bt"])
            target = "macos-arm64" if ARCH == "arm64" else "macos-x64"
            built = run([BT, "build", d / "p.bt", "--target", target, "-o", d / "again"]) if made[0] == 0 else made
            if built[0] != 0:
                failures.append((seed, level, "did not translate: " + built[2][:300]))
                continue
            for argument in ([], [str(seed * 97 + 3)]):
                want = run([d / "orig", *argument])
                got = run([d / "again", *argument])
                if got[0] == 70 and "translated program stopped" in got[2]:
                    why = got[2].split("stopped: ")[1].strip()
                    stops[why] = stops.get(why, 0) + 1
                elif got != want:
                    failures.append((seed, level, f"want {want[:2]!r:.200}\n  got {got!r:.300}"))
                    break
    for why, n in sorted(stops.items(), key=lambda s: -s[1])[:15]:
        print(f"stopped {n}x: {why}")
    for f in failures[:5]:
        print("FAIL seed %d %s: %s" % f)
    print(f"{count} programs, {len(failures)} failing, {sum(stops.values())} runs stopped")
    sys.exit(1 if failures else 0)


main()
