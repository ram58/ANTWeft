#include "buffer.h"
#include <stdlib.h>
#include <string.h>

struct buffer {
    double *xs;
    size_t len, cap;
};

static int64_t live;

Buffer *buffer_new(size_t capacity) {
    Buffer *b = malloc(sizeof *b);
    if (!b) return NULL;
    b->cap = capacity ? capacity : 4;
    b->len = 0;
    b->xs = malloc(sizeof(double) * b->cap);
    live++;
    return b;
}

void buffer_free(Buffer *b) {
    if (!b) return;
    free(b->xs);
    free(b);
    live--;
}

size_t buffer_push(Buffer *b, double x) {
    if (b->len == b->cap) {
        b->cap *= 2;
        b->xs = realloc(b->xs, sizeof(double) * b->cap);
    }
    b->xs[b->len++] = x;
    return b->len;
}

double buffer_sum(const Buffer *b) {
    double s = 0;
    for (size_t i = 0; i < b->len; i++) s += b->xs[i];
    return s;
}

size_t buffer_len(const Buffer *b) { return b->len; }

double buffer_at(const Buffer *b, size_t i, int *ok) {
    (void)ok;
    return i < b->len ? b->xs[i] : 0.0;
}

void buffer_extend(Buffer *b, const double *xs, size_t n) {
    for (size_t i = 0; i < n; i++) buffer_push(b, xs[i]);
}

size_t buffer_absorb(Buffer *b, const Buffer *other) {
    for (size_t i = 0; i < other->len; i++) buffer_push(b, other->xs[i]);
    return b->len;
}

Buffer *buffer_clone(const Buffer *b) {
    Buffer *c = buffer_new(b->len);
    buffer_extend(c, b->xs, b->len);
    return c;
}

Buffer *buffer_from_csv(const char *text) {
    if (!*text) return NULL;
    Buffer *b = buffer_new(4);
    while (*text) {
        char *end;
        double x = strtod(text, &end);
        if (end == text) { /* not a number: skip it (the fuzzer found this looping forever) */
            text++;
            continue;
        }
        buffer_push(b, x);
        text = end;
        if (*text == ',') text++;
    }
    return b;
}

static Buffer SHARED;

const Buffer *buffer_shared(void) { return &SHARED; }

int64_t live_buffers(void) { return live; }

double total(const Buffer *a, const Buffer *b) { return buffer_sum(a) + buffer_sum(b); }
