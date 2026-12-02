#include "core_ring.h"
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

static _Atomic uint64_t g_total_bytes = 0;
static _Atomic uint64_t g_packet_seq  = 1;
static AnomalyCallback  g_global_cb   = NULL;

uint64_t core_get_total_bytes(void) {
    return atomic_load_explicit(&g_total_bytes, memory_order_seq_cst);
}

void core_reset_metrics(void) {
    atomic_store_explicit(&g_total_bytes, 0, memory_order_seq_cst);
    atomic_store_explicit(&g_packet_seq, 1, memory_order_seq_cst);
}

int core_process_chunk(const uint8_t *buf, size_t len, PacketMeta *out_meta) {
    if (!buf || !out_meta || len == 0) {
        return -1;
    }

    uint32_t crc = 0xFFFFFFFFu;
    uint32_t high_entropy_bytes = 0;
    for (size_t i = 0; i < len; i++) {
        crc ^= buf[i];
        for (int b = 0; b < 8; b++) {
            crc = (crc >> 1) ^ (0xEDB88320u & (-(int32_t)(crc & 1u)));
        }
        if (buf[i] > 200) {
            high_entropy_bytes++;
        }
    }

    uint64_t seq = atomic_fetch_add_explicit(&g_packet_seq, 1, memory_order_seq_cst);
    atomic_fetch_add_explicit(&g_total_bytes, (uint64_t)len, memory_order_seq_cst);

    out_meta->packet_id   = seq;
    out_meta->crc32       = ~crc;
    out_meta->payload_len = (uint32_t)len;
    out_meta->risk_score  = (double)high_entropy_bytes / (double)len;

    return 0;
}

uint8_t* core_build_digest_packet(const uint8_t *buf, size_t len, size_t *out_len) {
    if (!buf || !out_len || len == 0) {
        return NULL;
    }
    PacketMeta meta;
    if (core_process_chunk(buf, len, &meta) != 0) {
        return NULL;
    }

    size_t total = sizeof(PacketMeta) + 4;
    uint8_t *pkt = (uint8_t *)malloc(total);
    if (!pkt) {
        return NULL;
    }

    pkt[0] = 'A'; pkt[1] = 'W'; pkt[2] = 'V'; pkt[3] = '3';
    memcpy(pkt + 4, &meta, sizeof(PacketMeta));
    *out_len = total;
    return pkt;
}

void core_free_buffer(uint8_t *ptr) {
    free(ptr);
}

int core_register_global_hook(AnomalyCallback cb) {
    g_global_cb = cb;
    return cb != NULL ? 1 : 0;
}

void core_fire_hook_if_high_risk(PacketMeta meta, const char *tag) {
    if (g_global_cb != NULL && meta.risk_score >= 0.15) {
        g_global_cb(meta.packet_id, meta.risk_score, tag ? tag : "c-core");
    }
}
