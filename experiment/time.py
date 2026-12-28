import subprocess, time, sys
BT = "./target/release/bt"
WAYS = {"O3": ["-O3"], "simd": ["--hypo", "4"], "cpu": ["--hypo", "8"]}
for name in ["mandel", "short", "half", "wrong", "wrong_short"]:
    best, said = {}, set()
    for way, flags in WAYS.items():
        subprocess.run([BT, "build", *flags, f"experiment/{name}.bt", "-o", f"{name}-{way}"], check=True)
    for _ in range(15):
        for way in WAYS:
            t = time.perf_counter()
            said.add(subprocess.run([f"./{name}-{way}"], capture_output=True).stdout)
            best[way] = min(best.get(way, 1e9), (time.perf_counter() - t) * 1000)
    print("RESULT", name, " ".join(f"{w} {b:.1f}" for w, b in best.items()), "same" if len(said) == 1 else "DIFFERENT")
