#include <stdio.h>
#include <stdlib.h>

int main(void) {
    char *composite = calloc(100, 1);
    for (int i = 2; i < 100; i++) {
        if (composite[i]) continue;
        printf("%d ", i);
        for (int j = i * i; j < 100; j += i) composite[j] = 1;
    }
    printf("\n");
    free(composite);
    return 0;
}
