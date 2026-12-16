#include <stdio.h>
#define SIZE 4
static const int N = 3;
enum { MAX = 2 };
int main(void) {
    int A[SIZE] = {1, 2, 3, 4};
    int M = 0;
    while (M < N) M++;
    if (M == N && A[0] < MAX) printf("%d %d\n", M, A[N]);
    for (int i = 0; i < SIZE; ++i) if (i < MAX) M += i;
    printf("%d\n", M);
    return 0;
}
