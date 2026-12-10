#include <stdio.h>
#include <stdlib.h>
static long collatz(long n) { long s = 0; while (n != 1) { n = n % 2 == 0 ? n / 2 : 3 * n + 1; s++; } return s; }
int main(void) {
    long n = 3000000, sum = 0;
    long *steps = malloc(n * 8);
    for (long i = 1; i < n; i++) steps[i] = collatz(i);
    for (long i = 1; i < n; i++) sum += steps[i];
    printf("%ld\n", sum);
}
