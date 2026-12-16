#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(void) {
    FILE *f = fopen("big.txt", "rb");
    char *line = NULL;
    size_t cap = 0;
    ssize_t got;
    long n = 0, bytes = 0, longest = 0, hits = 0;
    while ((got = getline(&line, &cap, f)) > 0) {
        long len = got;
        if (line[len - 1] == '\n') line[--len] = 0;
        n++;
        bytes += len + 1;
        if (len > longest) longest = len;
        if (strstr(line, "the")) hits++;
    }
    printf("%ld %ld %ld %ld\n", n, bytes, longest, hits);
    return 0;
}
