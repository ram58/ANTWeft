""": Python, Rust, C and Go in one process, for an hour.

Usage: antweft run tests/gate/stress/main.py [seconds]      (default 3600)

8 threads call the three native modules in random order, checking every answer against plain
Python. Objects of each language are shared between threads and also made and dropped per
thread. Errors and panics happen on purpose. Memory is sampled with both heaps settled.
Pass: no crash, no hang, no wrong answer, no lost update, and (for runs of 10 minutes or more)
memory flat after the first sixth of the run: (A) the RSS trend under 2 MiB per million calls is
the verdict; (B) the worst sample within 5% of the first later one is recorded beside it.

On free-threaded Python the GIL must stay off with all three modules loaded, and
shared lists are changed by one thread while others pass them in (op 25).
"""

import array
import ctypes
import gc
import os
import random
import subprocess
import sys
import threading
import time
import tracemalloc

import antweft
import cc
import gg
import rs

THREADS = 8


def _malloc_trim():
    if not sys.platform.startswith("linux"):
        return None
    try:
        return ctypes.CDLL(None).malloc_trim  # glibc only; musl has no such function
    except (OSError, AttributeError):
        return None


LIBC_TRIM = _malloc_trim()


def rss():
    """Resident memory of this process, in bytes."""
    if sys.platform.startswith("linux"):
        with open("/proc/self/statm") as f:
            return int(f.read().split()[1]) * os.sysconf("SC_PAGE_SIZE")
    if sys.platform == "win32":
        class PMC(ctypes.Structure):
            _fields_ = [("cb", ctypes.c_ulong), ("PageFaultCount", ctypes.c_ulong)] + [
                (n, ctypes.c_size_t) for n in ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
                                              "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage",
                                              "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage")]
        c = PMC()
        c.cb = ctypes.sizeof(c)
        k32 = ctypes.WinDLL("kernel32")
        k32.GetCurrentProcess.restype = ctypes.c_void_p
        k32.K32GetProcessMemoryInfo.argtypes = [ctypes.c_void_p, ctypes.POINTER(PMC), ctypes.c_ulong]
        k32.K32GetProcessMemoryInfo(k32.GetCurrentProcess(), ctypes.byref(c), c.cb)
        return c.WorkingSetSize
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(os.getpid())], capture_output=True, text=True).stdout
    return int(out.strip()) * 1024


def settle():
    """Both heaps collected, and on Linux the C heap's free memory given back: glibc keeps a
    malloc arena per thread and holds freed memory in them, which reads as growth without any
    leak ('s finding: capping arenas at 2 removed it)."""
    gc.collect()
    if LIBC_TRIM is not None:
        LIBC_TRIM(0)
    gg._collect_go()


class Failure(Exception):
    pass


def same(got, want, what):
    if got != want:
        raise Failure(f"{what}: got {got!r}, want {want!r}")


def expect(exc, f, *args):
    try:
        f(*args)
    except exc:
        return
    raise Failure(f"{f.__name__}{args}: no {exc.__name__}")


PROGRESS = [0] * THREADS  # calls made so far, per thread: the x axis of the memory trend
SHARED_RS = rs.Tally(0)
SHARED_CC = cc.Counter(0)
SHARED_GG = gg.Acct("shared")
# Op 25: lists other threads change while they're passed in. Swaps and equal-value replacements
# keep what a call must answer the same, so any answer but that one is a torn read.
SHARED_XS = [random.Random(7).randrange(-1000, 1000) for _ in range(300)]
SHARED_SUM = sum(SHARED_XS)
SHARED_SQUARES = sorted(x * x for x in SHARED_XS)
SHARED_WORDS = [random.Random(8).choice(["alpha", "beta", "gamma", "héllo", "✓"]) for _ in range(200)]
SHARED_COUNTS = {w: SHARED_WORDS.count(w) for w in set(SHARED_WORDS)}
FREE_THREADED = bool(getattr(sys, "_is_gil_enabled", lambda: True)() is False)


def worker(seed, stop, stats, errors):
    r = random.Random(seed)
    bumps = 0
    calls = 0
    words = ["alpha", "beta", "gamma", "héllo", "✓"]
    try:
        while not stop.is_set():
            op = r.randrange(26)
            a, b = r.randrange(-1000, 1000), r.randrange(-1000, 1000)
            if op == 0:
                same(rs.add(a, b), a + b, "rs.add")
            elif op == 1:
                s = "".join(r.choice(words) for _ in range(r.randrange(1, 50)))
                same(rs.upper(s), s.upper(), "rs.upper")
            elif op == 2:
                xs = [r.random() for _ in range(r.randrange(0, 3000))]
                if r.random() < 0.5:
                    xs = array.array("d", xs)
                same(round(rs.total(xs), 6), round(sum(xs), 6), "rs.total")
            elif op == 3:
                data = bytes(r.randrange(256) for _ in range(r.randrange(0, 40000)))
                same(rs.checksum(data), sum(data), "rs.checksum")
            elif op == 4:
                m = rs.mid(rs.Pt(a, b), rs.Pt(b, a))
                same((m.x, m.y), ((a + b) / 2, (a + b) / 2), "rs.mid")
            elif op == 5:
                same(rs.flip(rs.Shade.Light), rs.Shade.Dark, "rs.flip")
                same(rs.half(a), a // 2 if a % 2 == 0 else None, "rs.half")
            elif op == 6:
                ws = [r.choice(words) for _ in range(r.randrange(0, 200))]
                same(rs.count(ws), {w: ws.count(w) for w in set(ws)}, "rs.count")
            elif op == 7:
                SHARED_RS.bump(1)
                SHARED_CC.bump(1)
                SHARED_GG.Pay(1)
                bumps += 1
            elif op == 8:
                same(cc.mul(a, b), a * b, "cc.mul")
                same(cc.vowels("education"), 5, "cc.vowels")
            elif op == 9:
                xs, ys = [r.random() for _ in range(100)], [r.random() for _ in range(100)]
                same(round(cc.dot(xs, ys), 6), round(sum(x * y for x, y in zip(xs, ys)), 6), "cc.dot")
            elif op == 10:
                v = cc.scale(cc.Vec2(a, b), 2.0)
                same((v.x, v.y), (2.0 * a, 2.0 * b), "cc.scale")
            elif op == 11:
                parts = [r.choice(words) for _ in range(r.randrange(0, 20))]
                same(gg.Join(parts, "-"), "-".join(parts), "gg.Join")
            elif op == 12:
                xs = [r.randrange(-1000, 1000) for _ in range(r.randrange(0, 500))]
                same(gg.Square(xs), [x * x for x in xs], "gg.Square")
            elif op == 13:
                m = {w: i for i, w in enumerate(words)}
                same(gg.Invert(m), {i: w for w, i in m.items()}, "gg.Invert")
            elif op == 14:
                same(gg.Div(a, 7), int(a / 7), "gg.Div")
            elif op == 15:
                # Private objects of each language: made, used, dropped or closed.
                t = rs.Tally(a)
                same(t.bump(3), a + 3, "Tally.bump")
                c = cc.Counter(b)
                same(c.bump(2), b + 2, "Counter.bump")
                g = gg.Acct("mine")
                same(g.Pay(5), 5, "Acct.Pay")
                if r.random() < 0.5:
                    t.close()
                    c.close()
                    g.close()
                del t, c, g
            elif op == 16:
                expect(antweft.NativeError, rs.parse, "x")
                expect(antweft.NativeError, gg.Div, 1, 0)
                expect(antweft.NativeError, cc.check, -1)
            elif op == 17:
                expect(antweft.RustPanic, rs.boom, 9)
                expect(antweft.GoPanic, gg.Crash, 9)
            elif op in (20, 21, 22):
                # native threads (4 per call) calling Python back.
                n = r.randrange(0, 200)
                k = r.randrange(-50, 50)
                f = (rs.par_sum, cc.par_sum, gg.ParSum)[op - 20]
                same(f(n, lambda i: i * k), k * n * (n - 1) // 2, f.__name__)
            elif op in (23, 24):
                # A callback on the calling thread that raises a tenth of the time.
                xs = [r.randrange(-100, 100) for _ in range(r.randrange(0, 30))]
                which = r.choice((rs.each_sum, cc.each_sum, gg.EachSum))
                bad = r.random() < 0.1 and xs
                def cb(x, bad=bad, at=xs[len(xs) // 2] if xs else None):
                    if bad and x == at:
                        raise Failure.__base__(f"planned {at}")
                    return x * 3
                try:
                    got = which(xs, cb)
                except Exception as e:  # noqa: BLE001 - must be exactly the planned one
                    if not (bad and type(e) is Exception and str(e) == f"planned {xs[len(xs) // 2]}"):
                        raise Failure(f"{which.__name__}: unexpected {type(e).__name__}: {e}") from None
                else:
                    if bad:
                        raise Failure(f"{which.__name__}: the callback's exception was lost")
                    same(got, 3 * sum(xs), which.__name__)
            elif op == 25:
                k = r.randrange(5)
                if k == 0:  # change them: swap two items, and replace one with an equal new object
                    i, j = r.randrange(len(SHARED_XS)), r.randrange(len(SHARED_XS))
                    SHARED_XS[i], SHARED_XS[j] = SHARED_XS[j], SHARED_XS[i]
                    SHARED_XS[i] = int(str(SHARED_XS[i]))
                    i, j = r.randrange(len(SHARED_WORDS)), r.randrange(len(SHARED_WORDS))
                    SHARED_WORDS[i], SHARED_WORDS[j] = SHARED_WORDS[j], SHARED_WORDS[i]
                    SHARED_WORDS[i] = "".join(list(SHARED_WORDS[i]))
                elif k == 1:
                    same(rs.each_sum(SHARED_XS, lambda x: x), SHARED_SUM, "rs.each_sum(shared)")
                elif k == 2:
                    same(sorted(gg.Square(SHARED_XS)), SHARED_SQUARES, "gg.Square(shared)")
                elif k == 3:
                    same(rs.count(SHARED_WORDS), SHARED_COUNTS, "rs.count(shared)")
                else:
                    same(cc.each_sum(SHARED_XS, lambda x: x), SHARED_SUM, "cc.each_sum(shared)")
            elif op == 18:
                expect(TypeError, rs.add, "1", 2)
                expect(TypeError, gg.Square, ["x"])
            else:
                same(rs.parse(str(a)), a, "rs.parse")
            calls += 1
            PROGRESS[seed] = calls
    except Exception as e:  # noqa: BLE001 - every failure is reported
        errors.append(f"thread {seed}: {type(e).__name__}: {e}")
    stats[seed] = (calls, bumps)


def main():
    # Linux: judged with glibc's arenas capped. Native threads
    # started per call each get a glibc arena that keeps freed memory, which measure A would
    # read as a leak; the default allocator's runs are on record.
    # STRESS_DEFAULT_ALLOCATOR=1 runs without the cap.
    if (sys.platform.startswith("linux") and "MALLOC_ARENA_MAX" not in os.environ
            and os.environ.get("STRESS_DEFAULT_ALLOCATOR") != "1"):
        sys.stdout.flush()
        os.execve(sys.executable, [sys.executable, "-X", "faulthandler", *sys.argv],
                  {**os.environ, "MALLOC_ARENA_MAX": "2"})
    seconds = float(sys.argv[1]) if len(sys.argv) > 1 else 3600.0
    every = max(1.0, seconds / 60)
    stop = threading.Event()
    stats, errors = {}, []
    threads = [threading.Thread(target=worker, args=(i, stop, stats, errors)) for i in range(THREADS)]
    tracemalloc.start()
    start = time.monotonic()
    for t in threads:
        t.start()
    samples = []  # (seconds since start, rss, tracemalloc)
    while time.monotonic() - start < seconds and not errors:
        time.sleep(min(every, max(0.0, seconds - (time.monotonic() - start))))
        settle()
        samples.append((time.monotonic() - start, rss(), tracemalloc.get_traced_memory()[0], sum(PROGRESS)))
    stop.set()
    hung = []
    for t in threads:
        t.join(timeout=10)
        if t.is_alive():
            hung.append(t.name)
    calls = sum(c for c, _ in stats.values())
    bumps = sum(b for _, b in stats.values())
    lost = [
        (name, got)
        for name, got in (("rust", SHARED_RS.get()), ("c", SHARED_CC.get()), ("go", SHARED_GG.Cents()))
        if got != bumps
    ]
    # Memory: the second half of the run against its start (the first half is warm-up).
    if not samples:  # stopped early by a failure: one reading, so the report still prints
        samples.append((time.monotonic() - start, rss(), tracemalloc.get_traced_memory()[0], sum(PROGRESS)))
    later = [s for s in samples if s[0] >= seconds / 6]
    base = later[0] if later else samples[0]
    worst = max((s[1] - base[1] for s in later), default=0)
    worst_py = max((s[2] - base[2] for s in later), default=0)
    # Two measures, both kept on record (your): A, the verdict, the RSS
    # trend per million calls over the later samples (a leak grows with calls); B, recorded, the
    # worst sample against the first later one, within 5% (and 8 MiB).
    xs, ys = [s[3] for s in later], [s[1] for s in later]
    if len(xs) >= 2 and max(xs) > min(xs):
        mx, my = sum(xs) / len(xs), sum(ys) / len(ys)
        per_million = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sum((x - mx) ** 2 for x in xs) * 1e6
    else:
        per_million = 0.0
    flat = per_million < 2 << 20 and worst_py < 1 << 20
    b_ok = worst < max(base[1] * 0.05, 0) and worst < 8 << 20
    # Under 10 minutes, memory mostly shows allocators warming up ('s finding): it's
    # reported, not judged. Short runs check correctness; the hour judges memory.
    judged = seconds >= 600
    print(f"{seconds:.0f} s, {THREADS} threads, {calls:,} calls checked, {bumps:,} shared updates"
          + (f" (MALLOC_ARENA_MAX={os.environ['MALLOC_ARENA_MAX']})" if "MALLOC_ARENA_MAX" in os.environ else ""))
    print(f"memory from {base[0]:.0f} s: RSS {base[1] / 2**20:.1f} MiB, worst {worst / 2**10:+.0f} KiB; "
          f"tracemalloc worst {worst_py / 2**10:+.1f} KiB" + ("" if judged else " (not judged: under 10 minutes is warm-up)"))
    if judged:
        print(f"  A trend: {per_million / 2**20:+.2f} MiB per million calls (limit 2): {'PASS' if flat else 'FAIL'}")
        print(f"  B worst: {worst / max(base[1], 1) * 100:+.1f}% (limit 5%, recorded): {'PASS' if b_ok else 'WARN'}")
    for e in errors:
        print("wrong:", e)
    for name, got in lost:
        print(f"lost updates in {name}: {got:,} != {bumps:,}")
    for h in hung:
        print("hung:", h)
    # Free-threaded Python: loading the modules must not have turned the GIL back on.
    gil_back = FREE_THREADED and sys._is_gil_enabled()
    if FREE_THREADED:
        print(f"free-threaded Python: GIL {'re-enabled by a module (FAIL)' if gil_back else 'off'}")
    ok = not errors and not lost and not hung and (flat or not judged) and calls > 0 and not gil_back
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
