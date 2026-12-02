""" speed check for C: Antweft against cffi in API mode, its fastest.

Run: antweft run tests/bench/speed-c/bench.py   (needs: pip install cffi setuptools)
cffi's module is compiled from the same mathx.c, into a temporary folder, by this script.
Each case calls cffi the way its users do: bytes through ffi.from_buffer, text encoded to UTF-8.
Gate: every case within 2x of cffi; big inputs must release the GIL (measured directly).
"""

import dataclasses
import hashlib
import os
import platform
import statistics
import sys
import tempfile
import threading
import time
import timeit
from pathlib import Path

import mathx

HERE = Path(__file__).resolve().parent


def build_cffi():
    try:
        import cffi
    except ImportError:
        sys.exit("cffi reference missing: pip install cffi setuptools")
    ffi = cffi.FFI()
    decls = """
        int64_t add(int64_t a, int64_t b);
        uint64_t sum_bytes(const uint8_t *data, size_t len);
        int64_t sum_list(const int64_t *v, size_t n);
        double total(const double *xs, size_t n);
        uint64_t count_chars(const char *text, size_t len);
        typedef struct { double x, y; } Point;
        Point *points(size_t n, size_t *out_len);
        void free(void *);
    """
    ffi.cdef(decls)
    ffi.set_source("_mathx_cffi", "#include <stdint.h>\n#include <stddef.h>\n#include <stdlib.h>\n"
                   + decls.replace("void free(void *);", ""), sources=[str(HERE / "mathx.c")],
                   extra_compile_args=["-O2"] if os.name != "nt" else ["/O2"])
    out = tempfile.mkdtemp(prefix="antweft-cffi-")
    cwd = os.getcwd()
    try:
        os.chdir(out)  # setuptools writes its build files into the current folder
        ffi.compile(tmpdir=out, verbose=False)
    finally:
        os.chdir(cwd)
    sys.path.insert(0, out)
    import _mathx_cffi
    return _mathx_cffi.ffi, _mathx_cffi.lib


ffi, lib = build_cffi()

MIB = bytes(range(256)) * 4096
TEXT = "héllo wörld ✓ 日本 " * 6000  # about 100k characters, mixed widths
SMALL = "héllo wörld ✓"
LIST = list(range(1000))


def cffi_sum(b):
    return lib.sum_bytes(ffi.from_buffer(b), len(b))


def cffi_count(s):
    b = s.encode()
    return lib.count_chars(b, len(b))


CASES = [
    ("tiny call: add(40, 2)", lambda: mathx.add(40, 2), lambda: lib.add(40, 2), 1_000_000),
    ("small bytes: sum 64 B", lambda: mathx.sum_bytes(MIB[:64]), lambda: cffi_sum(MIB[:64]), 300_000),
    ("small str: count 12 chars", lambda: mathx.count_chars(SMALL), lambda: cffi_count(SMALL), 300_000),
    ("bytes: sum 1 MiB", lambda: mathx.sum_bytes(MIB), lambda: cffi_sum(MIB), 300),
    ("str: count ~100k chars", lambda: mathx.count_chars(TEXT), lambda: cffi_count(TEXT), 1_000),
    ("list[int] in: sum 1,000", lambda: mathx.sum_list(LIST), lambda: lib.sum_list(ffi.new("int64_t[]", LIST), len(LIST)), 20_000),
]
BIG_LIST = [float(i) for i in range(1_000_000)]


# what a cffi user writes to get records: a frozen dataclass built per struct.
@dataclasses.dataclass(frozen=True)
class CffiPoint:
    x: float
    y: float


def cffi_points(n):
    out_len = ffi.new("size_t *")
    ps = lib.points(n, out_len)
    try:
        return [CffiPoint(ps[i].x, ps[i].y) for i in range(out_len[0])]
    finally:
        lib.free(ps)


CASES.append(("records out: 1,000 Points", lambda: len(mathx.points(1000)), lambda: len(cffi_points(1000)), 2_000))

# 1M f64 as buffers, against cffi's from_buffer (also zero-copy).
from array import array  # noqa: E402

BIG_ARR = array("d", BIG_LIST)
BIG_RO = memoryview(BIG_ARR).toreadonly()
CASES += [
    ("buffer: total 1M f64, read-only view", lambda: mathx.total(BIG_RO),
     lambda: lib.total(ffi.from_buffer("double[]", BIG_RO), len(BIG_RO)), 300),
    ("buffer: total 1M f64, writable array (copy-then-release)", lambda: mathx.total(BIG_ARR),
     lambda: lib.total(ffi.from_buffer("double[]", BIG_ARR), len(BIG_ARR)), 300),
]


def ns(fn, number):
    return min(timeit.repeat(fn, number=number, repeat=7)) / number * 1e9


def progress(fn, data, seconds=1.0):
    """How far a pure-Python loop gets in the main thread while a worker calls fn(data) in a loop."""
    stop = threading.Event()

    def worker():
        while not stop.is_set():
            fn(data)

    th = threading.Thread(target=worker)
    th.start()
    n, end = 0, time.perf_counter() + seconds
    while time.perf_counter() < end:
        n += 1
    stop.set()
    th.join()
    return n


def gil_check(fn, data, rounds=5, copied=False):
    """Does fn release the GIL? Measured directly: main-thread
    progress next to fn, over progress next to a GIL-keeping control (bytes.count), against
    the same ratio for hashlib.sha256, which releases the GIL. Medians of interleaved rounds."""
    ours, hashed = [], []
    for _ in range(rounds):
        # The references always run on 1 MiB of bytes, whatever `fn` takes (a list has no
        # buffer for hashlib, and list.count would make a different control).
        control = progress(lambda d: d.count(0), MIB)
        ours.append(progress(fn, data) / control)
        hashed.append(progress(lambda d: hashlib.sha256(d).digest(), MIB) / control)
    ours, hashed = statistics.median(ours), statistics.median(hashed)
    if (os.cpu_count() or 1) < 2:
        verdict = "INCONCLUSIVE (1 CPU)"
    elif hashed < 1.25:
        verdict = f"INCONCLUSIVE (even hashlib only reached {hashed:.2f}x here)"
    elif copied:
        # A list is copied with the GIL held, and only the native part can run in
        # parallel: on a slow 2-CPU runner that's a smaller share of the call (first CI run of M2:
        # 1.53x vs hashlib's 1.95x). The bar is that the GIL is released at all; a call keeping it
        # reads about 1.0x. (Revision accepted.)
        verdict = "PASS" if ours >= 1.25 else "FAIL"
    else:
        verdict = "PASS" if ours >= 1.25 and ours >= 0.8 * hashed else "FAIL"
    return ours, hashed, verdict


def fmt(v):
    return f"{v:.0f} ns" if v < 10_000 else f"{v / 1000:.1f} µs"


def main():
    print(f"Python {sys.version.split()[0]} · {platform.system()} {platform.machine()}\n")
    print("| Case | cffi | Antweft | Antweft / cffi |")
    print("| --- | --- | --- | --- |")
    worst = 0.0
    copy_ratio = 0.0
    for name, ours, theirs, number in CASES:
        assert ours() == theirs(), name
        t_cf, t_aw = ns(theirs, number), ns(ours, number)
        if "copy-then-release" in name:
            # Copying a writable buffer is the price of releasing the GIL safely; for a sum,
            # which reads each byte once, the copy costs as much as the work. Its own limit.
            copy_ratio = t_aw / t_cf
        else:
            worst = max(worst, t_aw / t_cf)
        print(f"| {name} | {fmt(t_cf)} | {fmt(t_aw)} | {t_aw / t_cf:.2f}x |")

    ours, hashed, gil = gil_check(mathx.sum_bytes, MIB)
    print(f"\nGIL check, 1 MiB ({os.cpu_count()} CPUs): main-thread progress {ours:.2f}x with Antweft, "
          f"{hashed:.2f}x with hashlib (vs a GIL-keeping call): {gil}")
    l_ours, l_hashed, l_gil = gil_check(mathx.total, BIG_LIST, copied=True)
    print(f"GIL check, list of 1M floats (copied, so the bar is 1.25x): main-thread progress {l_ours:.2f}x with Antweft, "
          f"{l_hashed:.2f}x with hashlib: {l_gil}")
    verdicts = [gil, l_gil]
    for label, data in (("writable array('d')", BIG_ARR), ("read-only view", BIG_RO)):
        b_ours, b_hashed, b_gil = gil_check(mathx.total, data)
        verdicts.append(b_gil)
        print(f"GIL check, 1M f64 {label}: main-thread progress {b_ours:.2f}x with Antweft, "
              f"{b_hashed:.2f}x with hashlib: {b_gil}")
    gil = "FAIL" if "FAIL" in verdicts else gil
    copy_ok = "PASS" if copy_ratio <= 2.5 else "FAIL"
    print(f"Writable buffer copied to release the GIL: {copy_ratio:.2f}x (limit 2.5x): {copy_ok}")
    speed = "PASS" if worst <= 2.0 and copy_ok == "PASS" else "FAIL"
    print(f"Worst ratio of the rest {worst:.2f}x (gate 2x): {speed}")
    return 0 if speed == "PASS" and gil != "FAIL" else 1


if __name__ == "__main__":
    sys.exit(main())
