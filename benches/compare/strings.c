#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(void) {
    char *text = malloc(8000000);
    size_t len = 0;
    for (int i = 0; i < 300000; i++) len += sprintf(text + len, i ? ",item %d" : "item %d", i);
    long parts = 1;
    for (size_t i = 0; i < len; i++) parts += text[i] == ',';
    printf("%zu\n%ld\n", len, parts);
    return 0;
}
