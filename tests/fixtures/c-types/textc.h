/* The header narrows the exports: only what's declared here is importable. */
#ifndef TEXTC_H
#define TEXTC_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define API /* expands to nothing; scanning sees through macros */

API int64_t add(int64_t a, int64_t b);
int8_t small(int8_t a, int16_t b, uint32_t c);
double mean(float a, double b);
bool both(bool a, bool b);
void nothing(int x);
size_t count_chars(const char *s);
size_t count_text(const char *text, size_t len);
uint64_t checksum(const uint8_t *data, size_t len);
int32_t first_byte(const void *buf, int n);
const char *version(void);
char *greet(const char *name); /* antweft: owned */
/* antweft: status */
int check_positive(int64_t x);
char *maybe(bool give);
long legacy(long x);
#endif
