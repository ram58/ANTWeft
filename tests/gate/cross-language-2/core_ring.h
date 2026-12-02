#ifndef CORE_RING_H
#define CORE_RING_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint64_t timestamp_ns;
    uint32_t packet_id;
    uint32_t flags;
    double   risk_score;
} PacketMeta;

// Context-free callback (tests Gap #4: trampoline without void* user_data)
typedef void (*AnomalyCallback)(uint32_t packet_id, double entropy, const char *tag);

// Shared C core functions used by Rust, Go, and Python directly via `import core_ring`
uint32_t core_process_chunk(const uint8_t *data, size_t len, PacketMeta *out_meta);
uint64_t core_get_total_bytes(void);
void     core_reset_metrics(void);
int32_t  core_register_global_hook(AnomalyCallback cb);
void     core_fire_hook_if_high_risk(const PacketMeta *meta, const char *tag);

#ifdef __cplusplus
}
#endif

#endif // CORE_RING_H
