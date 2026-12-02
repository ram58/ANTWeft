import struct
import threading
import time
import lob_engine
import risk_matcher
import fix_gateway


def pack_wire_frame(order_id: int, side: int, price_ticks: int, qty: int) -> bytes:
    return struct.pack("<Qiqq", order_id, side, price_ticks, qty)


def run_v4_enterprise_suite():
    print("=== ANTWEFT PROBLEM-V4 ENTERPRISE HFT/RISK TORTURE SUITE ===")

    # -------------------------------------------------------------------------
    # STAGE 1: Deeply Nested Structs + Fixed Arrays (`OrderBookSnapshot`)
    # -------------------------------------------------------------------------
    lob_engine.lob_reset()
    rc, snap = lob_engine.lob_get_snapshot()
    assert rc == 0, f"lob_get_snapshot failed: {rc}"
    assert snap.active_levels == 8, f"Expected 8 active levels, got {snap.active_levels}"
    assert len(snap.bids) == 8 and len(snap.asks) == 8, "Nested PriceLevel[8] array length mismatch"
    assert snap.bids[0].price_ticks == 10000 and snap.bids[7].price_ticks == 9993
    assert snap.asks[0].price_ticks == 10002 and snap.asks[7].price_ticks == 10009
    assert abs(snap.mid_price - 10001.0) < 1e-6
    print(f"[1/6] PASS: Nested OrderBookSnapshot(mid={snap.mid_price}, bid0={snap.bids[0].price_ticks}, ask7={snap.asks[7].price_ticks})")

    # -------------------------------------------------------------------------
    # STAGE 2: Non-Void Risk Veto Callback (`int32_t (*RiskFilterCb)(...)`)
    # -------------------------------------------------------------------------
    veto_log = []

    def risk_veto_policy(order_id: int, side: int, price_ticks: int, qty: int, venue: str) -> int:
        # Veto any order with qty > 500; approve <= 500
        approved = 1 if qty <= 500 else 0
        veto_log.append((order_id, qty, venue, approved))
        return approved

    assert lob_engine.lob_set_risk_filter(risk_veto_policy) == 1

    # Approved order (qty=250)
    ok_frame = pack_wire_frame(1001, 1, 10001, 250)
    assert risk_matcher.rust_match_and_route(ok_frame, None) == 0

    # Vetoed order (qty=900 -> callback returns 0 -> C returns -5)
    bad_frame = pack_wire_frame(1002, 2, 10002, 900)
    rc_veto = risk_matcher.rust_match_and_route(bad_frame, None)
    assert rc_veto == -5, f"Expected -5 (vetoed), got {rc_veto}"
    assert lob_engine.lob_get_executed_volume() == 250
    assert lob_engine.lob_get_rejected_count() == 1
    print(f"[2/6] PASS: Non-void Python risk callback approved qty=250 and vetoed qty=900 (rc={rc_veto})")

    # -------------------------------------------------------------------------
    # STAGE 3: C Thread-Local `const char*` Error String & Out-Buffer Audit
    # -------------------------------------------------------------------------
    err_str = lob_engine.lob_last_error()
    assert err_str == "ERR_VETOED_BY_RISK_FILTER", f"Unexpected thread-local error: {err_str!r}"
    print(f"[3/6] PASS: Thread-local C error string retrieved cleanly: {err_str!r}")

    # -------------------------------------------------------------------------
    # STAGE 4: Rust Panic Containment Across FFI (`catch_unwind` -> -99)
    # -------------------------------------------------------------------------
    panic_rc = risk_matcher.rust_match_and_route(b"PANIC!!!_TRIGGER_UNWIND_GUARD", None)
    assert panic_rc == -99, f"Expected -99 from caught Rust panic, got {panic_rc}"
    print("[4/6] PASS: Rust panic contained cleanly across FFI boundary without aborting process (rc=-99)")

    # -------------------------------------------------------------------------
    # STAGE 5: Rust Inspection of Nested C Structs (`rust_compute_book_imbalance`)
    # -------------------------------------------------------------------------
    imb = risk_matcher.rust_compute_book_imbalance()
    assert -1.0 <= imb <= 1.0, f"Invalid imbalance value: {imb}"
    print(f"[5/6] PASS: Cross-language nested struct imbalance computed in Rust: {imb:.6f}")

    # -------------------------------------------------------------------------
    # STAGE 6: 6,400 Concurrent Cross-Language Orders (Python -> Go -> Rust -> C -> Python)
    # -------------------------------------------------------------------------
    lob_engine.lob_reset()
    lob_engine.lob_set_risk_filter(None)

    inline_approvals = [0]
    lock = threading.Lock()

    def fast_inline_gate(order_id: int, side: int, price_ticks: int, qty: int, venue: str) -> int:
        with lock:
            inline_approvals[0] += 1
        return 1

    t0 = time.perf_counter()
    threads = []
    for _ in range(4):
        th = threading.Thread(
            target=lambda: fix_gateway.GoStreamFixOrders(16, 100, 10, fast_inline_gate)
        )
        threads.append(th)
        th.start()

    for th in threads:
        th.join()

    elapsed = time.perf_counter() - t0
    expected_vol = 4 * 16 * 100 * 10  # 64,000 units across 6,400 orders
    c_vol = lob_engine.lob_get_executed_volume()
    r_vol = risk_matcher.rust_observed_volume()
    split_ok = fix_gateway.GoVerifyCrossLangBook()

    assert c_vol == expected_vol == r_vol, f"Volume mismatch: expected={expected_vol}, c={c_vol}, r={r_vol}"
    assert split_ok == 1, "Split-brain detected across Go/Rust/C!"
    assert inline_approvals[0] == 6400, f"Expected 6400 inline callback approvals, got {inline_approvals[0]}"
    print(f"[6/6] PASS: 6,400 concurrent orders ({expected_vol:,} vol, 6,400 non-void callbacks) in {elapsed:.3f}s")
    print("=== ALL 6 STAGES OF PROBLEM-V4 PASSED — ENTERPRISE READY ===")


if __name__ == "__main__":
    run_v4_enterprise_suite()
