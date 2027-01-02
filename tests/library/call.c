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
    /* A result that may be none: false and nothing written, or NULL. */
    int64_t at = 80;
    CHECK(!place(xs, 3, 5, &at) && at == 80 && demo_error() == NULL);
    CHECK(place(xs, 3, 6, &at) && at == 2 && place(xs, 3, 6, NULL));
    double r = 0;
    CHECK(root(9.0, &r) && r == 3.0 && !root(-1.0, &r) && r == 3.0);
    bool yes[3] = {true, true, true};
    CHECK(positive(-4, &yes[1]) && yes[0] && !yes[1] && yes[2] && !positive(0, yes));
    char *name = nick("ADA"), *empty = nick("");
    CHECK(strcmp(name, "ada") == 0 && empty && !*empty && nick("nobody") == NULL && demo_error() == NULL);
    demo_free(name);
    demo_free(empty);
    int64_t *few = below(3, &n);
    CHECK(few && n == 3 && few[2] == 2);
    demo_free(few);
    few = below(0, &n);
    CHECK(few && n == 0);
    demo_free(few);
    n = 7;
    CHECK(below(-1, &n) == NULL && n == 0 && demo_error() == NULL);
    double *half_steps = steps(2, &n);
    CHECK(half_steps && n == 2 && half_steps[1] == 0.5);
    demo_free(half_steps);
    CHECK(maybe_prime(0, &at) && at == 2 && !maybe_prime(100, &at) && at == 2 && demo_error() != NULL);
    puts("ok");
    return 0;
}
