n = bytes_ = longest = hits = 0
with open("big.txt", "rb") as f:
    for line in f:
        line = line.rstrip(b"\n")
        n += 1
        bytes_ += len(line) + 1
        if len(line) > longest: longest = len(line)
        if b"the" in line: hits += 1
print(n, bytes_, longest, hits)
