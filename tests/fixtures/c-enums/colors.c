/* enums in C. */
#include <stddef.h>

typedef enum { RED, GREEN = 5, BLUE } Color;

enum sign { MINUS = -1, ZERO, PLUS };

Color next(Color c) {
    return c == RED ? GREEN : c == GREEN ? BLUE : RED;
}

int value(Color c) {
    return (int)c;
}

enum sign sign_of(double x) {
    return x < 0 ? MINUS : x > 0 ? PLUS : ZERO;
}

int flip(enum sign s) {
    return -(int)s;
}

size_t count_red(const Color *cs, size_t n) {
    size_t k = 0;
    for (size_t i = 0; i < n; i++) k += cs[i] == RED;
    return k;
}

/* A C function can return any int: Antweft must refuse values outside the enum. */
Color broken(void) {
    return (Color)7;
}
