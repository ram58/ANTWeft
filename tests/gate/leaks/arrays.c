/* Leak check: C list parameters and returned arrays, owned and not. */
#include <stdint.h>
#include <stdlib.h>

double total(const double *xs, size_t n) {
    double s = 0;
    for (size_t i = 0; i < n; i++) s += xs[i];
    return s;
}

/* antweft: owned */
double *evens(size_t n, size_t *out_len) {
    double *r = malloc(sizeof(double) * (n ? n : 1));
    for (size_t i = 0; i < n; i++) r[i] = 2.0 * (double)i;
    *out_len = n;
    return r;
}

/* enums. */
typedef enum { RED, GREEN = 5 } Color;

Color other(Color c) {
    return c == RED ? GREEN : RED;
}

/* structs. */
typedef struct {
    double x, y;
} Point;

typedef struct {
    Point lo, hi;
    Color color;
} Box;

Box shift(const Box *b, double by) {
    Box r = *b;
    r.lo.x += by;
    r.hi.x += by;
    return r;
}

/* antweft: owned */
Point *corner(Box b) {
    Point *p = malloc(sizeof *p);
    *p = b.hi;
    return p;
}

/* M4: a callback receiving text, and one returning numbers. */
size_t each_part(const char *text, void (*f)(const char *part, void *ctx), void *ctx) {
    char buf[32];
    size_t n = 0, len = 0;
    for (const char *p = text;; p++) {
        if (*p == ',' || *p == '\0') {
            buf[len] = '\0';
            f(buf, ctx);
            n++;
            len = 0;
            if (*p == '\0') break;
        } else if (len < sizeof buf - 1) {
            buf[len++] = *p;
        }
    }
    return n;
}

int64_t sum_mapped(const int64_t *xs, size_t n, int64_t (*f)(int64_t x, void *ctx), void *ctx) {
    int64_t s = 0;
    for (size_t i = 0; i < n; i++) s += f(xs[i], ctx);
    return s;
}
