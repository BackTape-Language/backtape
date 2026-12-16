#include <stdio.h>
int main(void) {
    long total = 0;
    for (int py = 0; py < 800; py++)
        for (int px = 0; px < 800; px++) {
            double cx = px / 400.0 - 1.5, cy = py / 400.0 - 1.0, x = 0, y = 0;
            long i = 0;
            while (i < 200 && x * x + y * y <= 4.0) {
                double t = x * x - y * y + cx;
                y = 2.0 * x * y + cy;
                x = t;
                i++;
            }
            total += i;
        }
    printf("%ld\n", total);
    return 0;
}
