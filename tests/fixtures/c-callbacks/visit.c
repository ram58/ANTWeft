/* Callbacks: C calling Python functions. A callback is a function pointer whose last
   parameter is `void *ctx`, followed by that `ctx`: the usual C way to carry state. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <pthread.h>
#endif

typedef enum { CALM, LOUD } Mood;
typedef struct { double x, y; } Pt;
typedef int64_t (*map_fn)(int64_t x, void *ctx);

int64_t sum_mapped(const int64_t *xs, size_t n, map_fn f, void *ctx) {
    int64_t total = 0;
    for (size_t i = 0; i < n; i++) total += f(xs[i], ctx);
    return total;
}

size_t count_words(const char *text, void (*on_word)(const char *word, void *ctx), void *ctx) {
    char buf[64];
    size_t count = 0, len = 0;
    for (const char *p = text;; p++) {
        if (*p == ' ' || *p == '\0') {
            if (len) {
                buf[len] = '\0';
                on_word(buf, ctx);
                count++;
                len = 0;
            }
            if (*p == '\0') break;
        } else if (len < sizeof buf - 1) {
            buf[len++] = *p;
        }
    }
    return count;
}

double fold(const double *xs, size_t n, double start, double (*f)(double acc, double x, void *ctx), void *ctx) {
    for (size_t i = 0; i < n; i++) start = f(start, xs[i], ctx);
    return start;
}

Mood flip(Mood m, Mood (*f)(Mood m, void *ctx), void *ctx) { return f(m, ctx); }

Pt moved(Pt p, Pt (*f)(Pt p, void *ctx), void *ctx) { return f(p, ctx); }

bool any(const int32_t *xs, size_t n, bool (*pred)(int32_t x, void *ctx), void *ctx) {
    for (size_t i = 0; i < n; i++)
        if (pred(xs[i], ctx)) return true;
    return false;
}

/* 4 threads, each calling back for its quarter of 0..n-1; joined before returning. */
struct job {
    map_fn f;
    void *ctx;
    int64_t from, to, sum;
};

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

/* Not carried: no context to hold a Python function, and a returned pointer nobody owns. */
void no_context(int (*f)(int)) { (void)f; }
void returns_text(const char *(*f)(void *ctx), void *ctx) { (void)f; (void)ctx; }
