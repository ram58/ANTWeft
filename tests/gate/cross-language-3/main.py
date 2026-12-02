import threading
import time
import core_ring
import libanalyzer
import ingest_worker


def run_v3_torture_suite():
    print("=== ANTWEFT PROBLEM-V3 TORTURE SUITE (OUT-PARAMS, HEAP LIFETIMES, POOL STRESS) ===")

    core_ring.core_reset_metrics()
    high_risk_payload = bytes([(i * 131 + 210) % 256 for i in range(512)])

    rc, meta = core_ring.core_process_chunk(high_risk_payload)
    assert rc == 0, f"core_process_chunk failed with rc={rc}"
    assert meta.payload_len == 512, f"Struct alignment corruption: payload_len={meta.payload_len}"
    assert meta.risk_score >= 0.15, f"Unexpected risk_score={meta.risk_score}"

    hook_hits = []

    def on_hook(pkt_id: int, score: float, src: str):
        hook_hits.append((pkt_id, round(score, 4), src))

    assert core_ring.core_register_global_hook(on_hook) == 1
    core_ring.core_fire_hook_if_high_risk(meta, "py-out-param-test")
    assert len(hook_hits) == 1 and hook_hits[0][2] == "py-out-param-test"
    print(f"[1/5] PASS: Out-param PacketMeta(id={meta.packet_id}, crc={hex(meta.crc32)}, risk={meta.risk_score:.3f}) round-tripped")

    pkt_bytes = core_ring.core_build_digest_packet(high_risk_payload)
    assert pkt_bytes is not None and len(pkt_bytes) == 28, f"Expected 28-byte digest packet, got {pkt_bytes}"
    assert bytes(pkt_bytes[:4]) == b"AWV3", f"Magic header mismatch: {pkt_bytes[:4]}"
    print(f"[2/5] PASS: C heap-allocated 28-byte digest packet marshaled cleanly (magic={bytes(pkt_bytes[:4])})")

    report_ptr = libanalyzer.rust_create_report(high_risk_payload, 7.0)
    assert report_ptr is not None, "rust_create_report returned NULL"
    libanalyzer.rust_free_report(report_ptr)
    print("[3/5] PASS: Rust heap AnalysisReport created and freed cleanly across FFI")

    pool_hits = []
    pool_lock = threading.Lock()

    for idx in range(96):
        def make_cb(cb_id: int):
            def cb(pkt_id: int, score: float, src: str):
                with pool_lock:
                    pool_hits.append(cb_id)
            return cb

        ent = libanalyzer.rust_analyze_buffer(high_risk_payload, 7.0, make_cb(idx))
        assert ent > 7.5

    assert len(pool_hits) == 96, f"Expected 96 callback invocations, got {len(pool_hits)}"
    print("[4/5] PASS: 96 sequential distinct closures executed without exhausting 64-slot trampoline pool")

    core_ring.core_reset_metrics()
    core_ring.core_register_global_hook(None)

    threads = []
    t0 = time.perf_counter()

    def thread_worker(tid: int):
        def local_cb(pkt_id: int, score: float, src: str):
            pass

        res = ingest_worker.GoConcurrentIngest(high_risk_payload, 16, 40, local_cb)
        assert res == 0

    for t in range(4):
        th = threading.Thread(target=thread_worker, args=(t,))
        threads.append(th)
        th.start()

    for th in threads:
        th.join()

    elapsed = time.perf_counter() - t0
    expected_bytes = 4 * 16 * 40 * 3 * 512
    c_total = core_ring.core_get_total_bytes()
    r_total = libanalyzer.rust_observe_core_bytes()
    split_ok = ingest_worker.GoCheckSplitBrain()

    assert c_total == expected_bytes == r_total, f"Mismatch: expected={expected_bytes}, c={c_total}, r={r_total}"
    assert split_ok == 1, "Split-brain detected!"
    print(f"[5/5] PASS: {expected_bytes:,} bytes & 2,560 cross-FFI Rust heap allocations verified in {elapsed:.3f}s")
    print("=== ALL 5 STAGES OF PROBLEM-V3 PASSED ===")


if __name__ == "__main__":
    run_v3_torture_suite()
