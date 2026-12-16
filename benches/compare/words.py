words = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"]
counts = {}
seed = 12345
for i in range(400000):
    seed = (seed * 1103515245 + 12345) % 2147483648
    w = words[seed % 8] + str(seed % 50)
    counts[w] = counts.get(w, 0) + 1
top = 0; top_w = ""; total = 0
for w, c in counts.items():
    total += c
    if c > top or (c == top and w < top_w):
        top = c; top_w = w
print(len(counts), total, top_w, top)
