// A file read a line at a time with getline, which MSVC's C library does not have.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void) {
    FILE *f = fopen("data.txt", "rb");
    if (!f) return 1;
    char *line = NULL;
    size_t cap = 0;
    ssize_t got;
    long n = 0, bytes = 0, marked = 0;
    while ((got = getline(&line, &cap, f)) > 0) {
        long length = got;
        if (line[length - 1] == '\n') line[--length] = 0;
        n++;
        if (length == 0) continue;
        bytes += length;
        if (strstr(line, "ta")) marked++;
        if (line[0] == 't') break;
        printf("[%s] %ld\n", line, length);
    }
    fclose(f);
    free(line);
    printf("%ld %ld %ld\n", n, bytes, marked);
    FILE *missing = fopen("missing.txt", "r");
    if (missing == NULL) puts("no such file");
    return 0;
}
