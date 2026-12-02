/* lists in C, as pointer + length parameters and returned arrays. */
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

double total(const double *xs, size_t n) {
    double s = 0;
    for (size_t i = 0; i < n; i++) s += xs[i];
    return s;
}

int64_t dot(const int32_t *a, size_t a_len, const int32_t *b, size_t b_len) {
    int64_t s = 0;
    for (size_t i = 0; i < a_len && i < b_len; i++) s += (int64_t)a[i] * b[i];
    return s;
}

int count_true(const bool *flags, int count) {
    int c = 0;
    for (int i = 0; i < count; i++) c += flags[i];
    return c;
}

/* antweft: owned */
double *evens(size_t n, size_t *out_len) {
    double *r = malloc(sizeof(double) * (n ? n : 1));
    for (size_t i = 0; i < n; i++) r[i] = 2.0 * (double)i;
    *out_len = n;
    return r;
}

/* antweft: owned */
uint16_t *squares(const uint16_t *xs, size_t n, size_t *len) {
    uint16_t *r = malloc(sizeof(uint16_t) * (n ? n : 1));
    for (size_t i = 0; i < n; i++) r[i] = (uint16_t)(xs[i] * xs[i]);
    *len = n;
    return r;
}

static const int32_t PRIMES[] = {2, 3, 5, 7, 11};

/* Not owned: a static table, copied and never freed. */
const int32_t *primes(size_t *count) {
    *count = sizeof PRIMES / sizeof PRIMES[0];
    return PRIMES;
}

int64_t *nothing(size_t *len) {
    *len = 0;
    return NULL;
}

int64_t *broken(size_t *len) {
    *len = 3;
    return NULL;
}
