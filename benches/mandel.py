total = 0
for py in range(800):
    for px in range(800):
        cx = px / 400.0 - 1.5; cy = py / 400.0 - 1.0; x = y = 0.0; i = 0
        while i < 200 and x * x + y * y <= 4.0:
            x, y = x * x - y * y + cx, 2.0 * x * y + cy
            i += 1
        total += i
print(total)
