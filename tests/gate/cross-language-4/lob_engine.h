#ifndef LOB_ENGINE_H
#define LOB_ENGINE_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LOB_DEPTH 8

typedef struct {
    int64_t  price_ticks;
    uint64_t total_qty;
    uint32_t order_count;
    uint32_t _pad;
} PriceLevel;

typedef struct {
    uint64_t   sequence_id;
    PriceLevel bids[LOB_DEPTH];
    PriceLevel asks[LOB_DEPTH];
    double     mid_price;
    uint32_t   active_levels;
    uint32_t   halted;
} OrderBookSnapshot;

typedef enum {
    ORDER_SIDE_BUY  = 1,
    ORDER_SIDE_SELL = 2
} OrderSide;

typedef union {
    struct {
        int64_t limit_price_ticks;
        uint8_t post_only;
        uint8_t _reserved[7];
    } limit;
    struct {
        uint64_t max_slippage_bps;
        uint64_t min_fill_qty;
    } market;
} OrderPayload;

typedef struct {
    uint64_t     order_id;
    uint32_t     symbol_id;
    int32_t      side;
    uint64_t     qty;
    int32_t      is_market;
    int32_t      _pad;
    OrderPayload payload;
} OrderRequest;

/* Non-void callback: returns 1 to approve order, 0 to veto/reject */
typedef int32_t (*RiskFilterCb)(uint64_t order_id, int32_t side, int64_t price_ticks, uint64_t qty, const char *venue);

typedef struct {
    int32_t (*submit)(const OrderRequest *req);
    uint64_t (*executed_volume)(void);
} EngineVTable;

void         lob_reset(void);
int32_t      lob_submit_order(const OrderRequest *req);
int32_t      lob_get_snapshot(OrderBookSnapshot *out_snap);
uint64_t     lob_get_executed_volume(void);
uint64_t     lob_get_rejected_count(void);

int32_t      lob_set_risk_filter(RiskFilterCb cb);
int32_t      lob_evaluate_risk(uint64_t order_id, int32_t side, int64_t price_ticks, uint64_t qty, const char *venue);

/* String ownership & out-buffer tests */
const char*  lob_last_error(void);
int32_t      lob_format_audit_line(uint64_t order_id, char *out_buf, size_t out_cap);

/* VTable struct containing function pointers */
EngineVTable lob_get_vtable(void);

#ifdef __cplusplus
}
#endif

#endif /* LOB_ENGINE_H */
