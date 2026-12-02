// antweft: edition = "2021"

use std::ffi::c_char;
use std::panic::{self, AssertUnwindSafe};
use std::slice;

pub const LOB_DEPTH: usize = 8;

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PriceLevel {
    pub price_ticks: i64,
    pub total_qty: u64,
    pub order_count: u32,
    pub _pad: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct OrderBookSnapshot {
    pub sequence_id: u64,
    pub bids: [PriceLevel; LOB_DEPTH],
    pub asks: [PriceLevel; LOB_DEPTH],
    pub mid_price: f64,
    pub active_levels: u32,
    pub halted: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub union OrderPayload {
    pub limit: LimitPayload,
    pub market: MarketPayload,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct LimitPayload {
    pub limit_price_ticks: i64,
    pub post_only: u8,
    pub _reserved: [u8; 7],
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct MarketPayload {
    pub max_slippage_bps: u64,
    pub min_fill_qty: u64,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct OrderRequest {
    pub order_id: u64,
    pub symbol_id: u32,
    pub side: i32,
    pub qty: u64,
    pub is_market: i32,
    pub _pad: i32,
    pub payload: OrderPayload,
}

pub type RiskFilterCb = extern "C" fn(u64, i32, i64, u64, *const c_char) -> i32;

extern "C" {
    fn lob_submit_order(req: *const OrderRequest) -> i32;
    fn lob_get_snapshot(out_snap: *mut OrderBookSnapshot) -> i32;
    fn lob_get_executed_volume() -> u64;
}

/// Parses an 24-byte binary wire frame:
/// [0..8]: order_id (u64 LE)
/// [8..12]: side (i32 LE)
/// [12..20]: price_ticks (i64 LE)
/// [20..28]: qty (u64 LE)
/// If magic header == b"PANIC!!!" triggers an intentional Rust panic caught at FFI boundary (-99).
#[no_mangle]
pub extern "C" fn rust_match_and_route(
    wire_frame: *const u8,
    len: usize,
    inline_cb: Option<RiskFilterCb>,
) -> i32 {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> i32 {
        if wire_frame.is_null() || len < 8 {
            return -10;
        }
        let buf = unsafe { slice::from_raw_parts(wire_frame, len) };

        if &buf[0..8] == b"PANIC!!!" {
            panic!("Simulated Rust risk engine invariant violation");
        }

        if len < 28 {
            return -11;
        }

        let order_id = u64::from_le_bytes(buf[0..8].try_into().unwrap());
        let side = i32::from_le_bytes(buf[8..12].try_into().unwrap());
        let price_ticks = i64::from_le_bytes(buf[12..20].try_into().unwrap());
        let qty = u64::from_le_bytes(buf[20..28].try_into().unwrap());

        if let Some(cb) = inline_cb {
            let venue = b"rust-risk-gate\0";
            let ok = cb(order_id, side, price_ticks, qty, venue.as_ptr() as *const c_char);
            if ok == 0 {
                return -20;
            }
        }

        let req = OrderRequest {
            order_id,
            symbol_id: 101,
            side,
            qty,
            is_market: 0,
            _pad: 0,
            payload: OrderPayload {
                limit: LimitPayload {
                    limit_price_ticks: price_ticks,
                    post_only: 1,
                    _reserved: [0; 7],
                },
            },
        };

        unsafe { lob_submit_order(&req) }
    }));

    match result {
        Ok(code) => code,
        Err(_) => -99,
    }
}

#[no_mangle]
pub extern "C" fn rust_compute_book_imbalance() -> f64 {
    let mut snap = OrderBookSnapshot {
        sequence_id: 0,
        bids: [PriceLevel::default(); LOB_DEPTH],
        asks: [PriceLevel::default(); LOB_DEPTH],
        mid_price: 0.0,
        active_levels: 0,
        halted: 0,
    };
    let rc = unsafe { lob_get_snapshot(&mut snap) };
    if rc != 0 {
        return -1.0;
    }
    let bid_sum: u64 = snap.bids.iter().map(|l| l.total_qty).sum();
    let ask_sum: u64 = snap.asks.iter().map(|l| l.total_qty).sum();
    let total = (bid_sum + ask_sum) as f64;
    if total == 0.0 {
        0.0
    } else {
        (bid_sum as f64 - ask_sum as f64) / total
    }
}

#[no_mangle]
pub extern "C" fn rust_observed_volume() -> u64 {
    unsafe { lob_get_executed_volume() }
}
