#include <stdint.h>

int64_t twice(int64_t x);
int64_t quad(int64_t x) { return twice(twice(x)); }
