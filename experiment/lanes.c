// Is it worth it to work on four numbers at a time (AVX2) instead of two (SSE2)?
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <time.h>
#include <immintrin.h>
#include <cpuid.h>
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1e3 + t.tv_nsec / 1e6; }
#define A2 __attribute__((target("avx2"), noinline))
#define S2 __attribute__((noinline))
typedef int64_t I;

S2 void f1(double *d, double *a, double *b, I n) { for (I i = 0; i < n; i++) { d[i] = a[i] * b[i] + 0.5; __asm__ volatile("" ::: "memory"); } }
#define FL(NAME, ATTR, T, W, LOAD, STORE, MUL, ADD, SET) \
ATTR void NAME(double *d, double *a, double *b, I n) { T h = SET(0.5); I i = 0; \
  for (; i + 4 * W <= n; i += 4 * W) for (int k = 0; k < 4; k++) STORE(d + i + k * W, ADD(MUL(LOAD(a + i + k * W), LOAD(b + i + k * W)), h)); \
  for (; i < n; i++) d[i] = a[i] * b[i] + 0.5; }
FL(f2, S2, __m128d, 2, _mm_loadu_pd, _mm_storeu_pd, _mm_mul_pd, _mm_add_pd, _mm_set1_pd)
FL(f4, A2, __m256d, 4, _mm256_loadu_pd, _mm256_storeu_pd, _mm256_mul_pd, _mm256_add_pd, _mm256_set1_pd)

S2 void i1(I *d, I *a, I *b, I n) { for (I i = 0; i < n; i++) { if (__builtin_add_overflow(a[i], b[i], &d[i])) abort(); __asm__ volatile("" ::: "memory"); } }
// Whole numbers: a batch is stored only when nothing in it overflowed.
#define WH(NAME, ATTR, T, W, LOAD, STORE, ADD, XOR, AND, OR, SIGN, ZERO) \
ATTR void NAME(I *d, I *a, I *b, I n) { I i = 0; \
  for (; i + 4 * W <= n; i += 4 * W) { T r[4], bad = ZERO(); \
    for (int k = 0; k < 4; k++) { T x = LOAD((void *)(a + i + k * W)), y = LOAD((void *)(b + i + k * W)); r[k] = ADD(x, y); bad = OR(bad, AND(XOR(x, r[k]), XOR(y, r[k]))); } \
    if (SIGN) break; \
    for (int k = 0; k < 4; k++) STORE((void *)(d + i + k * W), r[k]); } \
  for (; i < n; i++) if (__builtin_add_overflow(a[i], b[i], &d[i])) abort(); }
WH(i2, S2, __m128i, 2, _mm_loadu_si128, _mm_storeu_si128, _mm_add_epi64, _mm_xor_si128, _mm_and_si128, _mm_or_si128, _mm_movemask_pd(_mm_castsi128_pd(bad)), _mm_setzero_si128)
WH(i4, A2, __m256i, 4, _mm256_loadu_si256, _mm256_storeu_si256, _mm256_add_epi64, _mm256_xor_si256, _mm256_and_si256, _mm256_or_si256, _mm256_movemask_pd(_mm256_castsi256_pd(bad)), _mm256_setzero_si256)

S2 void c1(I *d, I *a, I *b, I n) { (void)b; for (I i = 0; i < n; i++) { d[i] = a[i]; __asm__ volatile("" ::: "memory"); } }
S2 void c2(I *d, I *a, I *b, I n) { (void)b; I i = 0; for (; i + 8 <= n; i += 8) { __m128i r[4]; for (int k = 0; k < 4; k++) r[k] = _mm_loadu_si128((void *)(a + i + 2 * k)); for (int k = 0; k < 4; k++) _mm_storeu_si128((void *)(d + i + 2 * k), r[k]); } for (; i < n; i++) d[i] = a[i]; }
A2 void c4(I *d, I *a, I *b, I n) { (void)b; I i = 0; for (; i + 16 <= n; i += 16) { __m256i r[4]; for (int k = 0; k < 4; k++) r[k] = _mm256_loadu_si256((void *)(a + i + 4 * k)); for (int k = 0; k < 4; k++) _mm256_storeu_si256((void *)(d + i + 4 * k), r[k]); } for (; i < n; i++) d[i] = a[i]; }

// Mandelbrot: the points of a row side by side until all have left.
S2 I m1(I n) { I t = 0; for (I y = 0; y < n; y++) for (I x = 0; x < n; x++) { double cr = 2.0 * x / n - 1.5, ci = 2.0 * y / n - 1.0, zr = 0, zi = 0; I k = 0; while (k < 200 && zr * zr + zi * zi <= 4.0) { double q = zr * zr - zi * zi + cr; zi = 2.0 * zr * zi + ci; zr = q; k++; } t += k; } return t; }
#define MA(NAME, ATTR, T, TI, W, P, LE, CASTI, SUBI, ANDP, STI) \
ATTR I NAME(I n) { I t = 0; for (I y = 0; y < n; y++) for (I x = 0; x < n; x += W) { double c[W]; for (int j = 0; j < W; j++) c[j] = 2.0 * (x + j) / n - 1.5; \
  T cr = P(loadu_pd)(c), ci = P(set1_pd)(2.0 * y / n - 1.0), zr = P(setzero_pd)(), zi = zr, two = P(set1_pd)(2.0), four = P(set1_pd)(4.0); TI cnt = CASTI(zr); T live = LE(zr, four); \
  for (int k = 0; k < 200; k++) { T a = P(mul_pd)(zr, zr), b = P(mul_pd)(zi, zi); live = ANDP(live, LE(P(add_pd)(a, b), four)); if (!P(movemask_pd)(live)) break; cnt = SUBI(cnt, CASTI(live)); \
    zi = P(add_pd)(P(mul_pd)(P(mul_pd)(two, zr), zi), ci); zr = P(add_pd)(P(sub_pd)(a, b), cr); } \
  I o[W]; STI((void *)o, cnt); for (int j = 0; j < W; j++) t += o[j]; } return t; }
#define P1(x) _mm_##x
#define P2(x) _mm256_##x
#define LE4(a, b) _mm256_cmp_pd(a, b, _CMP_LE_OQ)
MA(m2, S2, __m128d, __m128i, 2, P1, _mm_cmple_pd, _mm_castpd_si128, _mm_sub_epi64, _mm_and_pd, _mm_storeu_si128)
MA(m4, A2, __m256d, __m256i, 4, P2, LE4, _mm256_castpd_si256, _mm256_sub_epi64, _mm256_and_pd, _mm256_storeu_si256)

typedef void (*Fn)(void *, void *, void *, I);
static void three(const char *what, I n, Fn *f) {
  char *p[3]; for (int i = 0; i < 3; i++) p[i] = (char *)aligned_alloc(64, n * 8 + 64) + 16;  // lists start 16 past a 64
  for (I i = 0; i < n; i++) { if (what[0] == 'd') { ((double *)p[1])[i] = i * 0.25; ((double *)p[2])[i] = 1.0 / (i + 1); } else { ((I *)p[1])[i] = i * 7; ((I *)p[2])[i] = -i; } }
  I times = 60000000 / n; double best[3] = {1e9, 1e9, 1e9}; char *keep = malloc(n * 8);
  for (int r = 0; r < 12; r++) for (int v = 0; v < 3; v++) { double t = now(); for (I k = 0; k < times; k++) f[v](p[0], p[1], p[2], n); t = now() - t; if (t < best[v]) best[v] = t;
    if (v == 0) memcpy(keep, p[0], n * 8); else if (memcmp(keep, p[0], n * 8)) printf("DIFFERENT %s %d\n", what, v); }
  printf("%-22s %9lld  one %6.1f  two %6.1f  four %6.1f ms   four against two: %.2fx\n", what, (long long)n, best[0], best[1], best[2], best[1] / best[2]);
}
int main(void) {
  unsigned r[12] = {0}; for (int i = 0; i < 3; i++) __get_cpuid(0x80000002 + i, r + 4 * i, r + 4 * i + 1, r + 4 * i + 2, r + 4 * i + 3);
  printf("%.48s\n", (char *)r); if (!__builtin_cpu_supports("avx2")) { puts("no avx2"); return 0; }
  I sizes[] = {1000, 20000, 4000000};
  for (int s = 0; s < 3; s++) { three("decimals a*b+0.5", sizes[s], (Fn[]){(Fn)f1, (Fn)f2, (Fn)f4}); three("whole a+b, checked", sizes[s], (Fn[]){(Fn)i1, (Fn)i2, (Fn)i4}); three("copy", sizes[s], (Fn[]){(Fn)c1, (Fn)c2, (Fn)c4}); }
  double b[3] = {1e9, 1e9, 1e9}; I (*m[])(I) = {m1, m2, m4}; I o[3];
  for (int k = 0; k < 12; k++) for (int v = 0; v < 3; v++) { double t = now(); o[v] = m[v](400); t = now() - t; if (t < b[v]) b[v] = t; }
  printf("%-32s  one %6.1f  two %6.1f  four %6.1f ms   four against two: %.2fx %s\n", "mandel", b[0], b[1], b[2], b[1] / b[2], o[0] == o[1] && o[1] == o[2] ? "same" : "DIFFERENT");
}
