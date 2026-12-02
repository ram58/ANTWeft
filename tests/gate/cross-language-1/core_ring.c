#include "core_ring.h"
#include <stdatomic.h>

// Atomic global state: If the build tool statically links core_ring into BOTH
// Rust and Go separately instead of deduplicating or dynamically linking,
// Go and Rust will see different counters!
static _Atomic uint64_t g_processed_bytes = 0;

uint32_t core_process_chunk(const uint8_t* data, size_t len, uint32_t seed) {
    if (!data || len == 0) return seed;
    uint32_t hash = seed ^ 0x811C9DC5u;
    for (size_t i = 0; i < len; ++i) {
        hash ^= (uint32_t)data[i];
        hash *= 0x01000193u;
        hash = (hash << 13) | (hash >> 19);
    }
    atomic_fetch_add(&g_processed_bytes, (uint64_t)len);
    return hash;
}

uint64_t core_increment_global_counter(uint64_t delta) {
    return atomic_fetch_add(&g_processed_bytes, delta) + delta;
}

uint64_t core_get_global_counter(void) {
    return atomic_load(&g_processed_bytes);
}

void core_dispatch_alert(const PacketMeta* meta, const char* tag, AnomalyCallback cb) {
    if (cb && meta) {
        cb(meta, tag);
    }
}
