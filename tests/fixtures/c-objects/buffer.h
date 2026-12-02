/* a C object in the usual style: an opaque type and functions on it. */
#include <stddef.h>
#include <stdint.h>

typedef struct buffer Buffer;

Buffer *buffer_new(size_t capacity);
void buffer_free(Buffer *b);
size_t buffer_push(Buffer *b, double x);
double buffer_sum(const Buffer *b);
size_t buffer_len(const Buffer *b);
double buffer_at(const Buffer *b, size_t i, int *ok);
void buffer_extend(Buffer *b, const double *xs, size_t n);
size_t buffer_absorb(Buffer *b, const Buffer *other);
Buffer *buffer_clone(const Buffer *b);
/* antweft: owned */
Buffer *buffer_from_csv(const char *text);
const Buffer *buffer_shared(void);
int64_t live_buffers(void);
double total(const Buffer *a, const Buffer *b);
