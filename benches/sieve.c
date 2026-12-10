#include <stdio.h>
#include <stdlib.h>
int main(void) {
    long n = 20000000, count = 0;
    long *composite = calloc(n, 8);
    for (long i = 2; i < n; i++)
        if (!composite[i]) { count++; for (long j = i * i; j < n; j += i) composite[j] = 1; }
    printf("%ld\n", count);
}
