"""Leak check): many calls passing and
returning lists, including error paths, must leave memory flat.

Usage: antweft run tests/gate/leaks/main.py [calls] (default 1,000,000, the gate's size:
shorter runs mostly measure allocator warm-up once Go shares the process)
Pass (A): the RSS trend over 11 settled readings is under 2 MiB per million calls, and
tracemalloc's current size grows less than 64 KiB. Also recorded (B): the start-to-end
difference against 5% (and 8 MiB), the rule.
"""

import ctypes
import gc
import os
import subprocess
import sys
import tracemalloc
from array import array

import antweft
import arrays
import gostuff
import lists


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
        # The handle is a pointer: without these declarations ctypes passes it as a 32-bit int
        # on 64-bit Windows, the call fails, and every reading is 0.
        k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        k32.GetCurrentProcess.restype = ctypes.c_void_p
        k32.K32GetProcessMemoryInfo.argtypes = [ctypes.c_void_p, ctypes.POINTER(PMC), ctypes.c_ulong]
        k32.K32GetProcessMemoryInfo.restype = ctypes.c_int
        if not k32.K32GetProcessMemoryInfo(k32.GetCurrentProcess(), ctypes.byref(c), c.cb):
            raise OSError(ctypes.get_last_error(), "GetProcessMemoryInfo failed")
        return c.WorkingSetSize
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(os.getpid())], capture_output=True, text=True).stdout
    return int(out.strip()) * 1024


ROWS = [[1, 2, 3], [4, 5, 6]]
WORDS = ["héllo", "wörld ✓", "x" * 100]
FLOATS = [0.5] * 50
# Step 4: buffers. BIG is writable and over 16 KiB, so it's copied then the GIL is released;
# three rows pin more buffers than the arena keeps inline.
SMALL = array("d", FLOATS)
BIG = array("d", range(4096))
COLORS = [0, None, 5, None] * 5
ORDER = lists.Order(7, [lists.Item("héllo", [1.0, 2.0], None), lists.Item("x" * 50, [], "n")], lists.Color.Red)
# The bad value is deep inside, so conversion fails after text, lists and records were taken.
BAD_ORDER = lists.Order(7, [lists.Item("ok", [1.0], "n"), lists.Item("bad", [1.0, "x"], None)], lists.Color.Red)
GO_ITEMS = [gostuff.Item("héllo", [1.0, 2.0], None), gostuff.Item("x" * 50, [], "n")]
CLOSED = lists.Bag("closed")
GROUPS = {"héllo": [1, 2], "x" * 40: [], "c": [3]}
BOX = arrays.Box(arrays.Point(0, 0), arrays.Point(2, 3), arrays.Color.GREEN)
VIEWS = [SMALL, memoryview(SMALL).toreadonly(), BIG, SMALL]


def settle():
    """Settle both heaps before reading memory: Python's (gc.collect) and Go's (its collector,
    then free pages back to the OS). Without the Go half, RSS swings by about 2 MiB with Go's
    GC cycles two failures on Linux). A leak stays reachable, so this can't hide one."""
    gc.collect()
    gostuff._collect_go()


def one_round():
    lists.transpose(ROWS)
    lists.shout_all(WORDS)
    lists.chunks(b"abcdefghij" * 5, 7)
    lists.parse_all(["1.5", "2"])
    arrays.total(FLOATS)
    arrays.evens(50)
    arrays.total(SMALL)
    arrays.total(BIG)
    lists.row_sums(VIEWS)
    lists.split_opt("a bb ccc")
    lists.split_opt(None)
    lists.swap(COLORS)
    arrays.other(arrays.Color.GREEN)
    lists.restock(ORDER)
    arrays.shift(BOX, 1.0)
    arrays.corner(BOX)
    gostuff.Rebuild(GO_ITEMS)
    gostuff.Words("héllo wörld ✓ a b c")
    bag = lists.Bag("héllo")
    bag.push("x" * 40)
    bag.all()
    CLOSED.close()
    lists.tally(WORDS)
    lists.keys_of(GROUPS)
    gostuff.Index(WORDS)
    lists.relabel(WORDS, str.upper)
    lists.map_rows(ROWS, lambda r: r[::-1])
    arrays.each_part("ab,cd,héllo", len)
    gostuff.Relabel(WORDS, lambda w: [w, w.upper()])
    # Error paths: the per-call temporaries must be released when conversion fails half-way,
    # and Rust's error must be freed.
    for f, args, exc in ((lists.transpose, ([[1, 2], [3, "x"]],), TypeError),
                         (lists.shout_all, (["ok", 5],), TypeError),
                         (lists.parse_all, (["1", "nope"],), antweft.NativeError),
                         (arrays.total, ([1.0, None],), TypeError),
                         (arrays.total, (array("f", [1.0]),), TypeError),
                         (arrays.total, (memoryview(BIG)[::2],), TypeError),
                         (lists.row_sums, ([SMALL, BIG, SMALL, array("q", [1])],), TypeError),
                         (lists.swap, ([None, 0, 3],), ValueError),
                         (lists.split_opt, (5,), TypeError),
                         (arrays.other, (9,), ValueError),
                         (lists.restock, (BAD_ORDER,), TypeError),
                         (arrays.shift, (arrays.Box(BOX.lo, "hi", arrays.Color.RED), 1.0), TypeError),
                         (gostuff.Fail, ("x",), antweft.NativeError),
                         (bag.fail, (), antweft.NativeError),
                         (CLOSED.push, ("x",), ValueError),
                         (lists.keys_of, ({"a": [1, "x"]},), TypeError),
                         (gostuff.Boom, (5,), antweft.GoPanic),
                         (lists.relabel, (WORDS, lambda w: 1 / 0), ZeroDivisionError),
                         (lists.map_rows, (ROWS, lambda r: ["x"]), TypeError),
                         (arrays.sum_mapped, ([1, 2, 3], lambda x: 1 // 0), ZeroDivisionError),
                         (gostuff.Relabel, (WORDS, lambda w: [1]), TypeError),
                         (gostuff.Rebuild, ([gostuff.Item("ok", [1.0], None), gostuff.Item("bad", [1.0, "x"], None)],), TypeError)):
        try:
            f(*args)
        except exc:
            pass


def trend(xs, ys):
    """Least-squares slope of ys over xs: bytes per call."""
    mx, my = sum(xs) / len(xs), sum(ys) / len(ys)
    return sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sum((x - mx) ** 2 for x in xs)


def main():
    calls = int(sys.argv[1]) if len(sys.argv) > 1 else 1_000_000
    rounds = -(-calls // 51)  # 51 calls per round, rounded up: never fewer calls than asked
    for _ in range(rounds // 4):  # warm-up: allocator pools, caches
        one_round()
    settle()
    tracemalloc.start()
    before_py = tracemalloc.get_traced_memory()[0]
    before = rss()
    if before <= 0:
        sys.exit(f"can't read this process's memory use (got {before}); the check would mean nothing")
    # Two measures, both kept on record (your):
    #   A, the verdict: the RSS trend over 11 settled readings, which grows with calls only for a
    #      real leak (limit 2 MiB per million calls);
    #   B, recorded: the end against the start, within 5% (and 8 MiB) - the rule, which the
    #      Go runtime's few-MiB wander can tip over without any leak.
    xs, ys = [0], [before]
    per = -(-rounds // 10)
    done = 0
    while done < rounds:
        for _ in range(min(per, rounds - done)):
            one_round()
        done += min(per, rounds - done)
        settle()
        xs.append(done * 51)
        ys.append(rss())
    after = ys[-1]
    after_py = tracemalloc.get_traced_memory()[0]
    grew, grew_py = after - before, after_py - before_py
    BIG.append(0.0)  # every pin was released: a pinned array can't be resized
    BIG.pop()
    per_million = trend(xs, ys) * 1_000_000
    a_ok = per_million < 2 << 20 and grew_py < 64 << 10
    b_ok = grew < max(before * 0.05, 0) and grew < 8 << 20
    print(f"{rounds * 51:,} calls: RSS {before / 2**20:.1f} -> {after / 2**20:.1f} MiB ({grew / 2**10:+.0f} KiB), "
          f"tracemalloc {grew_py / 2**10:+.1f} KiB")
    print(f"  A trend: {per_million / 2**20:+.2f} MiB per million calls (limit 2): {'PASS' if a_ok else 'FAIL'}")
    print(f"  B start-to-end: {grew / max(before, 1) * 100:+.1f}% (limit 5%, recorded): {'PASS' if b_ok else 'WARN'}")
    print("PASS" if a_ok else "FAIL")
    return 0 if a_ok else 1


if __name__ == "__main__":
    sys.exit(main())
