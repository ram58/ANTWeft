#ifndef CORE_RING_H
#define CORE_RING_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint64_t packet_id;
    uint32_t crc32;
    uint32_t payload_len;
    double   risk_score;
} PacketMeta;

typedef void (*AnomalyCallback)(uint64_t packet_id, double risk_score, const char *source);

uint64_t core_get_total_bytes(void);
void     core_reset_metrics(void);

/* Previously skipped in v2 due to out-parameter `PacketMeta *out_meta` */
int      core_process_chunk(const uint8_t *buf, size_t len, PacketMeta *out_meta);

/* Heap-allocated buffer return + out-length + explicit C destructor */
uint8_t* core_build_digest_packet(const uint8_t *buf, size_t len, size_t *out_len);
void     core_free_buffer(uint8_t *ptr);

/* Persistent global hook */
int      core_register_global_hook(AnomalyCallback cb);
void     core_fire_hook_if_high_risk(PacketMeta meta, const char *tag);

#ifdef __cplusplus
}
#endif

#endif /* CORE_RING_H */
