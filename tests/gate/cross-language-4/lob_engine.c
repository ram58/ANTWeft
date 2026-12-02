#include "lob_engine.h"
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>

static _Atomic uint64_t g_seq_id          = 1;
static _Atomic uint64_t g_executed_volume = 0;
static _Atomic uint64_t g_rejected_count  = 0;
static _Atomic int64_t  g_best_bid_ticks  = 10000;
static _Atomic int64_t  g_best_ask_ticks  = 10002;
static RiskFilterCb     g_risk_cb         = NULL;

#if defined(_MSC_VER)
static __declspec(thread) char tls_last_error[256] = "OK";
#else
static _Thread_local char tls_last_error[256] = "OK";
#endif

static void set_error(const char *msg) {
    snprintf(tls_last_error, sizeof(tls_last_error), "%s", msg);
}

void lob_reset(void) {
    atomic_store_explicit(&g_seq_id, 1, memory_order_seq_cst);
    atomic_store_explicit(&g_executed_volume, 0, memory_order_seq_cst);
    atomic_store_explicit(&g_rejected_count, 0, memory_order_seq_cst);
    atomic_store_explicit(&g_best_bid_ticks, 10000, memory_order_seq_cst);
    atomic_store_explicit(&g_best_ask_ticks, 10002, memory_order_seq_cst);
    set_error("OK");
}

int32_t lob_set_risk_filter(RiskFilterCb cb) {
    g_risk_cb = cb;
    return cb != NULL ? 1 : 0;
}

int32_t lob_evaluate_risk(uint64_t order_id, int32_t side, int64_t price_ticks, uint64_t qty, const char *venue) {
    if (g_risk_cb == NULL) {
        return 1;
    }
    return g_risk_cb(order_id, side, price_ticks, qty, venue ? venue : "lob-core");
}

int32_t lob_submit_order(const OrderRequest *req) {
    if (!req) {
        set_error("ERR_NULL_REQUEST");
        atomic_fetch_add_explicit(&g_rejected_count, 1, memory_order_seq_cst);
        return -1;
    }
    if (req->qty == 0 || req->qty > 1000000ULL) {
        set_error("ERR_INVALID_QTY");
        atomic_fetch_add_explicit(&g_rejected_count, 1, memory_order_seq_cst);
        return -2;
    }
    if (req->side != ORDER_SIDE_BUY && req->side != ORDER_SIDE_SELL) {
        set_error("ERR_INVALID_SIDE");
        atomic_fetch_add_explicit(&g_rejected_count, 1, memory_order_seq_cst);
        return -3;
    }

    int64_t eff_price = req->is_market
        ? (req->side == ORDER_SIDE_BUY
            ? atomic_load_explicit(&g_best_ask_ticks, memory_order_seq_cst)
            : atomic_load_explicit(&g_best_bid_ticks, memory_order_seq_cst))
        : req->payload.limit.limit_price_ticks;

    if (eff_price <= 0) {
        set_error("ERR_NON_POSITIVE_PRICE");
        atomic_fetch_add_explicit(&g_rejected_count, 1, memory_order_seq_cst);
        return -4;
    }

    int32_t approved = lob_evaluate_risk(req->order_id, req->side, eff_price, req->qty, "c-lob");
    if (approved == 0) {
        set_error("ERR_VETOED_BY_RISK_FILTER");
        atomic_fetch_add_explicit(&g_rejected_count, 1, memory_order_seq_cst);
        return -5;
    }

    atomic_fetch_add_explicit(&g_seq_id, 1, memory_order_seq_cst);
    atomic_fetch_add_explicit(&g_executed_volume, req->qty, memory_order_seq_cst);
    if (req->side == ORDER_SIDE_BUY) {
        atomic_store_explicit(&g_best_bid_ticks, eff_price, memory_order_seq_cst);
    } else {
        atomic_store_explicit(&g_best_ask_ticks, eff_price, memory_order_seq_cst);
    }
    set_error("OK");
    return 0;
}

int32_t lob_get_snapshot(OrderBookSnapshot *out_snap) {
    if (!out_snap) {
        set_error("ERR_NULL_SNAPSHOT");
        return -1;
    }
    memset(out_snap, 0, sizeof(OrderBookSnapshot));
    out_snap->sequence_id = atomic_load_explicit(&g_seq_id, memory_order_seq_cst);
    int64_t base_bid = atomic_load_explicit(&g_best_bid_ticks, memory_order_seq_cst);
    int64_t base_ask = atomic_load_explicit(&g_best_ask_ticks, memory_order_seq_cst);
    uint64_t vol = atomic_load_explicit(&g_executed_volume, memory_order_seq_cst);

    for (int i = 0; i < LOB_DEPTH; i++) {
        out_snap->bids[i].price_ticks = base_bid - i;
        out_snap->bids[i].total_qty   = (vol / (uint64_t)(i + 1)) + 100ULL;
        out_snap->bids[i].order_count = (uint32_t)(i + 1);

        out_snap->asks[i].price_ticks = base_ask + i;
        out_snap->asks[i].total_qty   = (vol / (uint64_t)(i + 1)) + 120ULL;
        out_snap->asks[i].order_count = (uint32_t)(i + 1);
    }

    out_snap->mid_price     = ((double)base_bid + (double)base_ask) * 0.5;
    out_snap->active_levels = LOB_DEPTH;
    out_snap->halted        = 0;
    return 0;
}

uint64_t lob_get_executed_volume(void) {
    return atomic_load_explicit(&g_executed_volume, memory_order_seq_cst);
}

uint64_t lob_get_rejected_count(void) {
    return atomic_load_explicit(&g_rejected_count, memory_order_seq_cst);
}

const char* lob_last_error(void) {
    return tls_last_error;
}

int32_t lob_format_audit_line(uint64_t order_id, char *out_buf, size_t out_cap) {
    if (!out_buf || out_cap == 0) {
        return -1;
    }
    uint64_t seq = atomic_load_explicit(&g_seq_id, memory_order_seq_cst);
    uint64_t vol = atomic_load_explicit(&g_executed_volume, memory_order_seq_cst);
    int written = snprintf(out_buf, out_cap, "AUDIT|oid=%llu|seq=%llu|vol=%llu",
                           (unsigned long long)order_id,
                           (unsigned long long)seq,
                           (unsigned long long)vol);
    return (written < 0 || (size_t)written >= out_cap) ? -2 : written;
}

EngineVTable lob_get_vtable(void) {
    EngineVTable vt;
    vt.submit          = lob_submit_order;
    vt.executed_volume = lob_get_executed_volume;
    return vt;
}
