import os
import threading
import time

# Pure Antweft native imports — NO ctypes.CDLL anywhere!
import core_ring
import libanalyzer
import ingest_worker


def run_torture_suite():
    print("=== ANTWEFT NATIVE-IMPORT TORTURE SUITE (GAPS 1–5) ===")

    # Reset atomic counter in the Shared Native Core
    core_ring.core_reset_metrics()
    assert core_ring.core_get_total_bytes() == 0, "Failed to reset C core counter"

    # High-entropy payload (all 256 byte values repeated 4x = 1024 bytes, ~8.0 bits entropy)
    payload = bytes(range(256)) * 4
    payload_len = len(payload)

    # Track callbacks triggered across C, Rust, and Go OS threads
    cb_lock = threading.Lock()
    cb_events = []

    def on_anomaly(packet_id: int, entropy: float, tag: str):
        # Must safely hold the Python GIL even when invoked from Go's M:N thread pool
        with cb_lock:
            cb_events.append((packet_id, round(entropy, 3), tag))

    # -------------------------------------------------------------------------
    # STAGE 1: Direct Python -> Rust (*const u8, usize) + Context-Free Callback
    # -------------------------------------------------------------------------
    print("[1/4] Testing Rust (*const u8, usize) slice binding & context-free callback...")
    entropy = libanalyzer.rust_analyze_buffer(payload, 7.0, on_anomaly)
    assert entropy > 7.9, f"Expected ~8.0 entropy, got {entropy}"
    assert len(cb_events) >= 1, "Rust failed to invoke context-free Python callback"
    assert core_ring.core_get_total_bytes() == payload_len, (
        f"Split-brain detected! Python sees {core_ring.core_get_total_bytes()}, expected {payload_len}"
    )
    print(f"      PASS: entropy={entropy:.4f}, callbacks={len(cb_events)}, shared_bytes={core_ring.core_get_total_bytes()}")

    # -------------------------------------------------------------------------
    # STAGE 2: Persistent Global C Callback Stored Across FFI Calls
    # -------------------------------------------------------------------------
    print("[2/4] Testing persistent C global callback registration (trampoline lifetime)...")
    global_hits = []

    def on_global_core_hook(packet_id: int, risk: float, tag: str):
        with cb_lock:
            global_hits.append((packet_id, round(risk, 3), tag))

    registered = core_ring.core_register_global_hook(on_global_core_hook)
    assert registered == 1, "Failed to register global C callback"

    # Trigger Rust -> C escalation path
    libanalyzer.rust_analyze_buffer(payload, 7.0, on_anomaly)
    assert len(global_hits) >= 1, (
        "Global C callback trampoline died or was garbage-collected after registration call!"
    )
    print(f"      PASS: persistent global hook fired {len(global_hits)} time(s)")

    # -------------------------------------------------------------------------
    # STAGE 3: Multi-Threaded Python x Go Goroutines x Rust x C Diamond Torture
    # -------------------------------------------------------------------------
    print("[3/4] Running 4 Python threads x 16 Go goroutines x 50 iterations (6,400 C+Rust FFI calls)...")
    core_ring.core_reset_metrics()
    cb_events.clear()
    global_hits.clear()

    py_threads = 4
    go_workers = 16
    go_iters = 50
    errors = []

    def python_worker(tid: int):
        try:
            ingest_worker.GoConcurrentIngest(payload, go_workers, go_iters, on_anomaly)
        except Exception as exc:
            errors.append((tid, exc))

    t0 = time.perf_counter()
    threads = [threading.Thread(target=python_worker, args=(i,)) for i in range(py_threads)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    elapsed = time.perf_counter() - t0

    assert not errors, f"Python worker exceptions: {errors}"

    # Every iteration calls core_process_chunk TWICE (once from Go, once from Rust)
    expected_bytes = py_threads * go_workers * go_iters * 2 * payload_len
    py_observed = core_ring.core_get_total_bytes()
    rust_observed = libanalyzer.rust_observe_core_bytes()
    no_split_brain = ingest_worker.GoCheckSplitBrain()

    assert no_split_brain == 1, (
        f"SPLIT-BRAIN FAILURE: Go and Rust see different C global counters! "
        f"(py={py_observed}, rust={rust_observed})"
    )
    assert py_observed == expected_bytes and rust_observed == expected_bytes, (
        f"Atomic counter mismatch! expected={expected_bytes}, py={py_observed}, rust={rust_observed}"
    )

    print(
        f"      PASS: {expected_bytes:,} bytes verified identically across Python, Go, Rust, and C "
        f"in {elapsed:.3f}s ({len(cb_events)} direct callbacks, {len(global_hits)} global hooks)"
    )

    # -------------------------------------------------------------------------
    # STAGE 4: Unregister & Clean Shutdown
    # -------------------------------------------------------------------------
    print("[4/4] Cleaning up global hook...")
    core_ring.core_register_global_hook(None)
    print("=== ALL 4 STAGES PASSED — ANTWEFT IS PRODUCTION-HARDENED ===")


if __name__ == "__main__":
    run_torture_suite()
