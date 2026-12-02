/* Gate check 4: C structs, enums and arrays through the stubs. */
#include <stddef.h>

typedef enum { THIN = 1, THICK = 4 } Weight;

typedef struct {
    double x, y;
    Weight weight;
} Mark;

double sum_x(const Mark *marks, size_t n) {
    double s = 0;
    for (size_t i = 0; i < n; i++) s += marks[i].x;
    return s;
}

static Mark FIRST = {1.0, 2.0, THICK};

const Mark *first(int present) {
    return present ? &FIRST : NULL;
}
