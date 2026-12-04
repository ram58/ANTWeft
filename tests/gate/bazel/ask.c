#include <stdint.h>

/* A Python function, marked @antweft.export in main.py. */
int64_t py_triple(int64_t x);
int64_t ask(int64_t x) { return py_triple(x) + 1; }
