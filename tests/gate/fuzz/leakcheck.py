"""Reference and memory leaks on every path, including errors.

Usage (from a built project's folder, like fuzz.py):
    antweft run leakcheck.py [seed]

For each function in typings/*.pyi it picks argument sets with fuzz.py's generator (valid and
hostile), calls each set 2,000 times, and compares `sys.getallocatedblocks()` before and after.
That counts Python objects and Antweft's own PyMem allocations, so a reference or buffer lost
on any path, including a conversion that fails halfway, shows up as growth.
"""
import gc
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fuzz  # noqa: E402

CALLS = 2000
LIMIT = 50  # blocks: allocator and interning noise stays well below this


def blocks():
    gc.collect()
    return sys.getallocatedblocks()


def main(seed):
    rng = random.Random(seed)
    stubs = fuzz.load_stubs("typings")
    leaks = 0
    checked = 0
    for mod_name, (mod, funcs, classes) in stubs.items():
        for name, node in funcs.items():
            fn = getattr(mod, name, None)
            if not callable(fn):
                continue
            params = node.args.args
            for _ in range(6):
                gen = fuzz.Gen(rng, mod, classes, {})
                args = [gen.value(a.annotation, count=fuzz.COUNT.search(a.arg) is not None)
                        if a.annotation is not None else gen.hostile() for a in params]

                def call():
                    try:
                        fn(*args)
                    except fuzz.ALLOWED:
                        pass
                    except Exception:
                        pass  # fuzz.py judges exceptions; this only measures memory

                for _ in range(50):  # warm up: caches, interned strings, slots
                    call()
                before = blocks()
                for _ in range(CALLS):
                    call()
                grew = blocks() - before
                checked += 1
                if grew > LIMIT:
                    leaks += 1
                    print(f"LEAK {mod_name}.{name}{tuple(args)!r:.200}: +{grew} blocks over {CALLS} calls")
    print(f"leakcheck: {checked} argument sets, {leaks} leaking")
    return leaks


if __name__ == "__main__":
    sys.exit(1 if main(int(sys.argv[1]) if len(sys.argv) > 1 else 1) else 0)
