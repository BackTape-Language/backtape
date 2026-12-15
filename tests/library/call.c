#include <stdio.h>
#include <string.h>
#include "demo.h"

#define CHECK(x) do { if (!(x)) { printf("failed: %s\n", #x); return 1; } } while (0)

int main(void) {
    CHECK(add(2, 3) == 5 && add2(2, 3) == 10);
    CHECK(half(5.0) == 2.5 && mix(3, 1.5, 2) == 6.5);
    CHECK(many(1, 1, 1, 1, 1, 1, 0.5, 1, 1, 0.25) == 86.25);
    CHECK(flip(false));
    int64_t xs[3] = {1, 2, 3}, n = 0;
    CHECK(total(xs, 3) == 6);
    double_all(xs, 3);
    CHECK(xs[2] == 6);
    int64_t *s = squares(4, &n);
    CHECK(n == 4 && s[3] == 9);
    demo_free(s);
    char *up = shout("tape");
    CHECK(strcmp(up, "TAPE") == 0);
    demo_free(up);
    CHECK(prime(100) == 0 && demo_error() != NULL);
    CHECK(add(1, 1) == 2 && demo_error() == NULL);
    puts("ok");
    return 0;
}
