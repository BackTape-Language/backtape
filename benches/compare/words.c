#include <stdio.h>
#include <string.h>
#define SIZE 4096
static char keys[SIZE][24];
static long counts[SIZE];
static unsigned slot(const char *s) {
    unsigned h = 5381;
    for (const char *p = s; *p; p++) h = h * 33 + (unsigned char)*p;
    h %= SIZE;
    while (keys[h][0] && strcmp(keys[h], s)) h = (h + 1) % SIZE;
    return h;
}
int main(void) {
    const char *words[] = {"alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"};
    long seed = 12345, distinct = 0;
    for (int i = 0; i < 400000; i++) {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        char w[24];
        snprintf(w, sizeof w, "%s%ld", words[seed % 8], seed % 50);
        unsigned h = slot(w);
        if (!keys[h][0]) { strcpy(keys[h], w); distinct++; }
        counts[h]++;
    }
    long top = 0, total = 0;
    const char *top_w = "";
    for (unsigned h = 0; h < SIZE; h++)
        if (keys[h][0]) {
            total += counts[h];
            if (counts[h] > top || (counts[h] == top && strcmp(keys[h], top_w) < 0)) { top = counts[h]; top_w = keys[h]; }
        }
    printf("%ld %ld %s %ld\n", distinct, total, top_w, top);
    return 0;
}
