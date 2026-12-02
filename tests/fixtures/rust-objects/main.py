import gc
import threading
import time
import weakref

import antweft
import store
from store import Counter, Inventory


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


c = Counter(10)
print(c.add(5), c.add(by=1), c.get(), c.name(), Counter.version())
c.rename("mine")
print(c.name(), Counter.zero().get(), Counter.parse(" 42 ").get(), Counter(start=3).get())
d = Counter(4)
print(c.absorb(d), store.total(c, d), d.get())
store.transfer(c, d, 6)
print(c.get(), d.get())
half = d.split()
print(type(half).__name__, half.get(), Counter(1).split())
print(c.checked(100))
inv = store.empty_inventory()
inv.add("pear", 2)
print(inv.add("apple", 1), inv.add("pear", 1), inv.names(), type(inv).__name__)

# Freed exactly once: by del, by close, by `with`.
before = store.drops()
x = Counter(1)
ref = weakref.ref(x)
del x
gc.collect()
print("del frees:", store.drops() - before, ref() is None)
with Counter(2) as w:
    w.add(1)
print("with frees:", store.drops() - before)
w.close()
y = Counter(3)
y.close()
y.close()
del y
print("close twice, then del:", store.drops() - before)

# One writer at a time: 8 threads x 20,000 add() calls.
shared = Counter(0)
threads = [threading.Thread(target=lambda: [shared.add(1) for _ in range(20_000)]) for _ in range(8)]
for t in threads:
    t.start()
for t in threads:
    t.join()
print("threads:", shared.get())

# close() from another thread while a GIL-releasing method runs: freed when it returns.
busy = Counter(5)
before = store.drops()
t = threading.Thread(target=busy.spin, args=(1_500_000_000,))
t.start()
while not store.spinning():  # wait until the thread is inside spin(), which releases the GIL
    time.sleep(0.001)
busy.close()
print("closed while running, freed yet:", store.drops() - before)
t.join()
print("freed after it returned:", store.drops() - before)

expect(antweft.NativeError, Counter.parse, "x")
expect(antweft.NativeError, c.checked, 0)
expect(antweft.RustPanic, c.crash)
print("after a panic:", c.get())
expect(ValueError, w.get)
expect(ValueError, store.total, c, w)
expect(ValueError, c.absorb, c)
expect(ValueError, store.transfer, c, c, 1)
expect(TypeError, store.total, c, 5)
expect(TypeError, c.absorb, inv)
expect(TypeError, Counter, "x")
expect(TypeError, Inventory)
expect(AttributeError, getattr, c, "consume")
print("same object read twice is fine:", store.total(c, c))
print("still works:", Counter(7).get())
