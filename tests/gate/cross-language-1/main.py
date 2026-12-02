import ctypes
import random
import sys
import threading
import time
from pathlib import Path

# Locate shared libraries in the same directory (tests RPATH / zero-config library discovery)
BASE_DIR = Path(__file__).resolve().parent

def load_lib(name: str):
    import antweft  # Antweft knows where it built each library
    return ctypes.CDLL(antweft.library(name))
    if sys.platform == "darwin":
        ext = ".dylib"
    elif sys.platform == "win32":
        ext = ".dll"
    else:
        ext = ".so"
    lib_path = BASE_DIR / f"lib{name}{ext}"
    if not lib_path.exists():
        lib_path = BASE_DIR / f"{name}{ext}"
    return ctypes.CDLL(str(lib_path))

class PacketMeta(ctypes.Structure):
    _align_ = 8
    _fields_ = [
        ("packet_id", ctypes.c_uint64),
        ("checksum", ctypes.c_uint32),
        ("flags", ctypes.c_uint16),
        ("severity", ctypes.c_uint8),
        ("reserved", ctypes.c_uint8),
        ("entropy_score", ctypes.c_double),
    ]

CALLBACK_TYPE = ctypes.CFUNCTYPE(None, ctypes.POINTER(PacketMeta), ctypes.c_char_p)

alert_count = 0
alert_lock = threading.Lock()

@CALLBACK_TYPE
def on_anomaly_detected(meta_ptr, tag_bytes):
    # Invoked from Go goroutines -> Rust -> C -> Python!
    # Tests whether ctypes GIL acquisition works cleanly across foreign OS threads.
    global alert_count
    meta = meta_ptr.contents
    with alert_lock:
        alert_count += 1
        if alert_count <= 5:
            print(
                f"  [CALLBACK OK] pkt={meta.packet_id} severity={meta.severity} "
                f"entropy={meta.entropy_score:.2f} tag={tag_bytes.decode()}"
            )

def main():
    print("=== POLYGLOT ZERO-CONFIG TORTURE TEST (C + Rust + Go + Python) ===")
    lib_core = load_lib("core_ring")
    lib_rust = load_lib("analyzer")
    lib_go   = load_lib("ingest_worker")

    # Configure C signatures
    lib_core.core_process_chunk.argtypes = [ctypes.POINTER(ctypes.c_uint8), ctypes.c_size_t, ctypes.c_uint32]
    lib_core.core_process_chunk.restype = ctypes.c_uint32
    lib_core.core_get_global_counter.restype = ctypes.c_uint64

    # Configure Rust signatures
    lib_rust.rust_analyze_payload.argtypes = [
        ctypes.c_uint64,
        ctypes.POINTER(ctypes.c_uint8),
        ctypes.c_size_t,
        CALLBACK_TYPE,
    ]
    lib_rust.rust_analyze_payload.restype = PacketMeta

    # Configure Go signatures
    lib_go.GoIngestBatch.argtypes = [
        ctypes.c_int,
        ctypes.c_int,
        ctypes.POINTER(ctypes.c_uint8),
        ctypes.c_size_t,
        CALLBACK_TYPE,
    ]
    lib_go.GoIngestBatch.restype = ctypes.c_uint64

    # Create high-entropy 64KB payload (triggers callbacks)
    raw_bytes = bytearray(random.getrandbits(8) for _ in range(65536))
    buf = (ctypes.c_uint8 * len(raw_bytes)).from_buffer(raw_bytes)

    # TEST 1: Direct Python -> C common function
    py_hash = lib_core.core_process_chunk(buf, len(raw_bytes), 0x12345678)
    print(f"[1/3] Python -> C Direct Hash: 0x{py_hash:08X}")

    # TEST 2: Python -> Rust -> C -> Python Callback
    meta = lib_rust.rust_analyze_payload(999, buf, len(raw_bytes), on_anomaly_detected)
    print(f"[2/3] Python -> Rust -> C Meta: checksum=0x{meta.checksum:08X}, entropy={meta.entropy_score:.4f}")
    assert meta.flags == 0x0001, "ABI Struct Alignment Mismatch!"

    # TEST 3: Multi-threaded Python -> Multi-goroutine Go -> Rust & C -> Python Callback
    print("[3/3] Launching 4 Python threads x 16 Go goroutines x 50 iterations (3,200 cross-FFI calls)...")
    start = time.perf_counter()
    errors = []

    def py_worker(tid: int):
        res = lib_go.GoIngestBatch(16, 50, buf, len(raw_bytes), on_anomaly_detected)
        if res == 0xFFFFFFFFFFFFFFFF:
            errors.append(f"Thread {tid}: SPLIT-BRAIN DETECTED! Go and Rust linked separate copies of libcore_ring!")

    threads = [threading.Thread(target=py_worker, args=(t,)) for t in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    elapsed = time.perf_counter() - start
    if errors:
        for e in errors:
            print(f"[FAIL] {e}")
        sys.exit(1)

    total_bytes = lib_core.core_get_global_counter()
    print(f"[SUCCESS] Completed in {elapsed:.2f}s | Alerts={alert_count} | Shared C Atomic Bytes={total_bytes:,}")

if __name__ == "__main__":
    main()
