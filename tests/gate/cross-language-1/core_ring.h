#ifndef CORE_RING_H
#define CORE_RING_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

// Packed + aligned struct to test ABI padding & alignment across C, Rust, Go, Python
typedef struct __attribute__((aligned(8))) {
    uint64_t packet_id;
    uint32_t checksum;
    uint16_t flags;
    uint8_t  severity;
    uint8_t  reserved;
    double   entropy_score;
} PacketMeta;

// Callback signature passed from Python -> Go -> Rust -> C
typedef void (*AnomalyCallback)(const PacketMeta* meta, const char* tag);

// Common function used by ALL 4 languages (C, Rust, Go, Python)
uint32_t core_process_chunk(const uint8_t* data, size_t len, uint32_t seed);

// Global state tracker to catch duplicate static linking (split-brain state bug)
uint64_t core_increment_global_counter(uint64_t delta);
uint64_t core_get_global_counter(void);

// Triggers callback from C layer
void core_dispatch_alert(const PacketMeta* meta, const char* tag, AnomalyCallback cb);

#ifdef __cplusplus
}
#endif

#endif // CORE_RING_H
