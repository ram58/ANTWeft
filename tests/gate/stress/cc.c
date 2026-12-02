/* the C side of the four-language stress test. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <pthread.h>
#endif

typedef struct { double x, y; } Vec2;

typedef struct counter Counter;
struct counter { int64_t n; };

Counter *counter_new(int64_t start) {
    Counter *c = malloc(sizeof *c);
    c->n = start;
    return c;
}
void counter_free(Counter *c) { free(c); }
int64_t counter_bump(Counter *c, int64_t by) { return c->n += by; }
int64_t counter_get(const Counter *c) { return c->n; }

int64_t mul(int64_t a, int64_t b) { return a * b; }

double dot(const double *a, size_t a_len, const double *b, size_t b_len) {
    double s = 0;
    for (size_t i = 0; i < a_len && i < b_len; i++) s += a[i] * b[i];
    return s;
}

size_t vowels(const char *s, size_t len) {
    size_t k = 0;
    for (size_t i = 0; i < len; i++) k += strchr("aeiou", s[i]) && s[i] != 0;
    return k;
}

Vec2 scale(Vec2 v, double k) {
    Vec2 r = {v.x * k, v.y * k};
    return r;
}

/* antweft: status */
int check(int64_t x) { return x < 0; }

/* M4: Python called back from 4 C threads (joined), and from this one. */
typedef int64_t (*map_fn)(int64_t x, void *ctx);
struct job { map_fn f; void *ctx; int64_t from, to, sum; };

#ifdef _WIN32
static DWORD WINAPI run(LPVOID p) {
#else
static void *run(void *p) {
#endif
    struct job *j = p;
    for (int64_t i = j->from; i < j->to; i++) j->sum += j->f(i, j->ctx);
    return 0;
}

int64_t par_sum(int64_t n, map_fn f, void *ctx) {
    struct job jobs[4];
#ifdef _WIN32
    HANDLE t[4];
#else
    pthread_t t[4];
#endif
    for (int k = 0; k < 4; k++) {
        jobs[k] = (struct job){f, ctx, n * k / 4, n * (k + 1) / 4, 0};
#ifdef _WIN32
        t[k] = CreateThread(NULL, 0, run, &jobs[k], 0, NULL);
#else
        pthread_create(&t[k], NULL, run, &jobs[k]);
#endif
    }
    int64_t total = 0;
    for (int k = 0; k < 4; k++) {
#ifdef _WIN32
        WaitForSingleObject(t[k], INFINITE);
        CloseHandle(t[k]);
#else
        pthread_join(t[k], NULL);
#endif
        total += jobs[k].sum;
    }
    return total;
}

int64_t each_sum(const int64_t *xs, size_t n, map_fn f, void *ctx) {
    int64_t s = 0;
    for (size_t i = 0; i < n; i++) s += f(xs[i], ctx);
    return s;
}
