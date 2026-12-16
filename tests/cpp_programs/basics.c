// Functions, loops, arrays, structs, enums, switch and printf.
#include <assert.h>
#include <stdio.h>
#include <string.h>

#define LIMIT 10

typedef struct {
    int x, y;
} Point;

struct Box {
    Point at;
    double weight;
    int tags[3];
};

enum Color { RED, GREEN = 5, BLUE };

static const int PRIMES[] = {2, 3, 5, 7, 11};

long long total(const int *values, int n);

int gcd(int a, int b) { return b == 0 ? a : gcd(b, a % b); }

void shift(Point *p, int by) {
    p->x += by;
    p->y -= by;
}

void fill(int *a, int n) {
    for (int i = 0; i < n; i++) a[i] = i * i;
}

long long total(const int *values, int n) {
    long long sum = 0;
    int i = 0;
    while (i < n) sum += values[i++];
    return sum;
}

const char *name(enum Color c) {
    switch (c) {
    case RED: return "red";
    case GREEN: return "green";
    default: return "blue";
    }
}

int main(void) {
    int squares[LIMIT];
    fill(squares, LIMIT);
    printf("sum of squares %lld\n", total(squares, LIMIT));
    printf("gcd %d %d\n", gcd(1071, 462), gcd(-48, 18));

    Point a = {3, 4};
    Point b = a;
    shift(&b, 10);
    printf("a=(%d,%d) b=(%d,%d)\n", a.x, a.y, b.x, b.y);
    b = a;
    b.x = 99;
    printf("after copy a.x=%d b.x=%d\n", a.x, b.x);

    struct Box box = {{1, 2}, 2.5, {7}};
    struct Box other = box;
    other.at.x = 50;
    other.tags[1] = 8;
    printf("box %d %d %d other %d %d\n", box.at.x, box.tags[0], box.tags[1], other.at.x, other.tags[1]);
    printf("weight %.3f %8.2f| %-6d| %06d %+d\n", box.weight, box.weight * -3, 42, -42, 7);

    int count = 0;
    for (int i = 0; i < 20; i++) {
        if (i % 3 == 0) continue;
        if (i > 15) break;
        count += i;
    }
    do {
        count--;
    } while (count > 60);
    printf("count %d\n", count);

    for (int i = 0; i < 5; ++i) printf("%d ", PRIMES[i]);
    printf("\n");
    printf("%s %s %s\n", name(RED), name(GREEN), name(BLUE));

    unsigned u = 1u - 2u;
    unsigned h = 2166136261u;
    const char *text = "tape";
    for (size_t i = 0; i < strlen(text); i++) {
        h ^= (unsigned char)text[i];
        h *= 16777619u;
    }
    printf("%u %u %x %08X\n", u, h, h, 255);
    char c = 'a';
    c += 2;
    signed char wrapped = (signed char)200;
    short s = 30000;
    s = (short)(s + 10000);
    printf("%c %d %d %d\n", c, c, wrapped, s);

    int grid[3][4] = {0};
    for (int r = 0; r < 3; r++)
        for (int k = 0; k < 4; k++) grid[r][k] = r * k;
    int big = grid[2][3];
    printf("%d %zu\n", big, sizeof(PRIMES) / sizeof(PRIMES[0]));
    printf("%.0f %.0f %.2f %g %g %g\n", 2.5, 3.5, 1.005, 0.1 + 0.2, 1e20, 1234567.0);
    assert(count < 100);
    puts("done");
    return 0;
}
