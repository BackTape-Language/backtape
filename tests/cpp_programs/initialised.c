#include <stdio.h>
#include <string.h>

int main(void) {
    char plain[32] = "hello";
    puts(plain);
    strcat(plain, " you");
    printf("%s %zu %zu\n", plain, strlen(plain), sizeof plain);

    char sized[] = "tape";
    printf("[%s] %zu %zu %c\n", sized, strlen(sized), sizeof sized, sized[2]);

    char cut[8] = "ab";
    cut[1] = 0;
    printf("%s %d %zu\n", cut, cut[0], strlen(cut));

    char zeroed[32] = {0};
    snprintf(zeroed, sizeof zeroed, "%d", 5);
    strcat(zeroed, "x");
    puts(zeroed);

    char empty[16] = "";
    strcat(empty, "a");
    strcat(empty, "b");
    printf("%s %d\n", empty, strcmp(empty, "ab") == 0);

    char *pointed = "literal";
    printf("%s %c %zu\n", pointed, pointed[1], strlen(pointed));

    char names[3][8] = {"a", "bb", "ccc"};
    for (int i = 0; i < 3; i++) printf("%s/", names[i]);
    puts("");

    // A fresh array every time round.
    for (int i = 0; i < 3; i++) {
        char again[8] = "a";
        strcat(again, "b");
        puts(again);
        again[0] = 0;
    }
    return 0;
}
