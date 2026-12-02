#include <stdlib.h>
#include <string.h>
#include "textc.h"

int64_t add(int64_t a, int64_t b) { return a + b; }

int8_t small(int8_t a, int16_t b, uint32_t c) { return (int8_t)(a + b + (int32_t)c); }

double mean(float a, double b) { return (a + b) / 2; }

bool both(bool a, bool b) { return a && b; }

void nothing(int x) { (void)x; }

/* Counts UTF-8 characters: bytes that don't start with 0b10. */
size_t count_chars(const char *s) {
    size_t n = 0;
    for (; *s; s++) n += ((unsigned char)*s & 0xC0) != 0x80;
    return n;
}

size_t count_text(const char *text, size_t len) {
    size_t n = 0;
    for (size_t i = 0; i < len; i++) n += ((unsigned char)text[i] & 0xC0) != 0x80;
    return n;
}

uint64_t checksum(const uint8_t *data, size_t len) {
    uint64_t sum = 0;
    for (size_t i = 0; i < len; i++) sum += data[i];
    return sum;
}

int32_t first_byte(const void *buf, int n) { return n > 0 ? ((const uint8_t *)buf)[0] : -1; }

const char *version(void) { return "c-1.0"; }

char *greet(const char *name) {
    const char *pre = "héllo, ";
    char *out = malloc(strlen(pre) + strlen(name) + 1);
    strcpy(out, pre);
    strcat(out, name);
    return out;
}

int check_positive(int64_t x) { return x > 0 ? 0 : 7; }

char *maybe(bool give) { return give ? "here" : NULL; }

long legacy(long x) { return x * 2; }

/* Not in the header, so not exported. */
int helper(int x) { return x; }

static int hidden(void) { return 0; }
