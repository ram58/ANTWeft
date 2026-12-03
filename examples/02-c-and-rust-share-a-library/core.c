#include <stdint.h>

/* One counter for every language that calls in. */
static int64_t calls;

int64_t bump(int64_t by) {
    calls += by;
    return calls;
}

int64_t total(void) { return calls; }
