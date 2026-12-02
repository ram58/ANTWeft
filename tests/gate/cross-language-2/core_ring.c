#include "core_ring.h"
#include <stdatomic.h>

static _Atomic uint64_t g_total_bytes = 0;
static _Atomic uint32_t g_hook_fires = 0;
static AnomalyCallback g_global_cb = NULL;

uint32_t core_process_chunk(const uint8_t *data, size_t len, PacketMeta *out_meta) {
    if (!data || len == 0) {
        return 0;
    }

    atomic_fetch_add_explicit(&g_total_bytes, (uint64_t)len, memory_order_seq_cst);

    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0; i < len; ++i) {
        crc ^= (uint32_t)data[i];
        for (int bit = 0; bit < 8; ++bit) {
            uint32_t mask = -(crc & 1u);
            crc = (crc >> 1) ^ (0xEDB88320u & mask);
        }
    }
    crc = ~crc;

    if (out_meta) {
        out_meta->packet_id = crc;
        out_meta->flags = (len > 512) ? 0x02u : 0x01u;
        out_meta->risk_score = (double)(crc % 10000) / 10000.0;
    }

    return crc;
}

uint64_t core_get_total_bytes(void) {
    return atomic_load_explicit(&g_total_bytes, memory_order_seq_cst);
}

void core_reset_metrics(void) {
    atomic_store_explicit(&g_total_bytes, 0, memory_order_seq_cst);
    atomic_store_explicit(&g_hook_fires, 0, memory_order_seq_cst);
}

int32_t core_register_global_hook(AnomalyCallback cb) {
    g_global_cb = cb;
    return cb ? 1 : 0;
}

void core_fire_hook_if_high_risk(const PacketMeta *meta, const char *tag) {
    if (meta && meta->risk_score >= 0.75 && g_global_cb != NULL) {
        atomic_fetch_add_explicit(&g_hook_fires, 1, memory_order_seq_cst);
        g_global_cb(meta->packet_id, meta->risk_score, tag ? tag : "core-alert");
    }
}
