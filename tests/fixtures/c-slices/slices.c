/* numeric arrays passed zero-copy from buffers (array.array, memoryview, NumPy). */
#include <stddef.h>
#include <stdint.h>

double total(const double *xs, size_t n) {
    double s = 0;
    for (size_t i = 0; i < n; i++) s += xs[i];
    return s;
}

/* Where the array lives, to prove no copy was made. */
uint64_t addr(const double *xs, size_t n) {
    (void)n;
    return (uint64_t)(uintptr_t)xs;
}

int64_t sum_i32(const int32_t *xs, size_t n) {
    int64_t s = 0;
    for (size_t i = 0; i < n; i++) s += xs[i];
    return s;
}

float total_f32(const float *xs, int n) {
    float s = 0;
    for (int i = 0; i < n; i++) s += xs[i];
    return s;
}
