parts = [f"item {i}" for i in range(300000)]
text = ",".join(parts)
print(len(text))
print(len(text.split(",")))
