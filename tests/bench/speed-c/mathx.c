/* The same functions as the Rust speed check, in C. */
#include <stddef.h>
#include <stdint.h>

int64_t add(int64_t a, int64_t b) { return a + b; }

uint64_t sum_bytes(const uint8_t *data, size_t len) {
    uint64_t sum = 0;
    for (size_t i = 0; i < len; i++) sum += data[i];
    return sum;
}

/* UTF-8 characters: bytes that don't start with 0b10. */
uint64_t count_chars(const char *text, size_t len) {
    uint64_t n = 0;
    for (size_t i = 0; i < len; i++) n += ((unsigned char)text[i] & 0xC0) != 0x80;
    return n;
}

/* a list in (pointer + length). */
int64_t sum_list(const int64_t *v, size_t n) {
    int64_t s = 0;
    for (size_t i = 0; i < n; i++) s += v[i];
    return s;
}

double total(const double *xs, size_t n) {
    double s = 0;
    for (size_t i = 0; i < n; i++) s += xs[i];
    return s;
}

/* records (1,000 out). */
#include <stdlib.h>
typedef struct {
    double x, y;
} Point;

/* antweft: owned */
Point *points(size_t n, size_t *out_len) {
    Point *ps = malloc(sizeof(Point) * (n ? n : 1));
    for (size_t i = 0; i < n; i++) {
        ps[i].x = (double)i;
        ps[i].y = 0.5;
    }
    *out_len = n;
    return ps;
}
