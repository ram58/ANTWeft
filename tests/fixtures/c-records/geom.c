/* structs in C. */
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct {
    double x, y;
} Point;

typedef enum { THIN = 1, THICK = 4 } Weight;

struct box {
    Point lo;
    Point hi;
    Weight weight;
    uint8_t layer;
    bool filled;
};

double norm(Point p) {
    return sqrt(p.x * p.x + p.y * p.y);
}

double norm_ptr(const Point *p) {
    return hypot(p->x, p->y);
}

Point mid(Point a, Point b) {
    Point m = {(a.x + b.x) / 2, (a.y + b.y) / 2};
    return m;
}

double area(struct box b) {
    return (b.hi.x - b.lo.x) * (b.hi.y - b.lo.y);
}

struct box grow(const struct box *b, double by) {
    struct box r = *b;
    r.lo.x -= by;
    r.lo.y -= by;
    r.hi.x += by;
    r.hi.y += by;
    r.layer += 1;
    r.filled = !b->filled;
    r.weight = THICK;
    return r;
}

double sum_x(const Point *pts, size_t n) {
    double s = 0;
    for (size_t i = 0; i < n; i++) s += pts[i].x;
    return s;
}

static Point ORIGIN = {0.0, 0.0};

/* A pointer to static memory: copied, never freed. NULL becomes None. */
const Point *origin(bool present) {
    return present ? &ORIGIN : NULL;
}

/* antweft: owned */
Point *make(double x, double y) {
    Point *p = malloc(sizeof *p);
    p->x = x;
    p->y = y;
    return p;
}

/* An array of structs, its length written through the last parameter. */
/* antweft: owned */
Point *line(size_t n, size_t *out_len) {
    Point *ps = malloc(sizeof(Point) * (n ? n : 1));
    for (size_t i = 0; i < n; i++) {
        ps[i].x = (double)i;
        ps[i].y = 2.0 * (double)i;
    }
    *out_len = n;
    return ps;
}
