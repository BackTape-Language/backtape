// Memory asked for and given back, text built in place, globals and strings walked by pointer.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int calls = 0;
static char names[4][12];
static long totals[4];

static unsigned hash(const char *s) {
    unsigned h = 0;
    for (const char *p = s; *p; p++) h = h * 31 + (unsigned char)*p;
    calls++;
    return h;
}

static void keep(int i, const char *s) {
    if (!names[i][0]) strcpy(names[i], s);
    totals[i] += (long)hash(s);
}

int main(void) {
    int *squares = malloc(10 * sizeof(int));
    long *seen = calloc(5, sizeof(long));
    for (int i = 0; i < 10; i++) squares[i] = i * i;
    printf("%d %d %ld\n", squares[3], squares[9], seen[4]);
    free(squares);
    free(seen);

    char *text = malloc(200);
    size_t len = 0;
    for (int i = 0; i < 4; i++) len += sprintf(text + len, i ? ";n%d" : "n%d", i);
    long parts = 1;
    for (size_t i = 0; i < len; i++) parts += text[i] == ';';
    printf("%zu %ld %d\n", len, parts, text[1]);
    free(text);

    char word[12];
    snprintf(word, sizeof word, "%s-%d", "abcdefghij", 42);
    printf("%s %zu\n", word, strlen(word));
    sprintf(word, "x%d", 7);
    word[0] = 'y';
    strcat(word, "z");
    printf("%s %d %d\n", word, strcmp(word, "y7z") == 0, word[3]);
    word[1] = 0;
    printf("[%s]\n", word);

    keep(1, "beta");
    keep(2, "gamma");
    keep(1, "other");
    printf("%s %s [%s] %ld %ld %d\n", names[1], names[2], names[0], totals[1], totals[2], calls);
    return 0;
}
