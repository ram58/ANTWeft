import ctypes
import struct
import sys
from array import array

import slices


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


# Small writable buffers are shared while the GIL is held; free-threaded Python has no GIL to
# hold, so they're copied there. Either way this prints True.
SHARED_WHEN_WRITABLE = getattr(sys, "_is_gil_enabled", lambda: True)()

a = array("d", [1.5, 2.5, 3.0])
ro = memoryview(a).toreadonly()
print("array:", slices.total(a), (slices.addr(a) == a.buffer_info()[0]) == SHARED_WHEN_WRITABLE)
print("read-only view:", slices.total(ro), slices.addr(ro) == a.buffer_info()[0])
c = (ctypes.c_double * 3)(1, 2, 3)
print("ctypes:", slices.total(c), (slices.addr(c) == ctypes.addressof(c)) == SHARED_WHEN_WRITABLE)
print("empty:", slices.sum_i32(array("i")), slices.addr(array("d")) >= 0, slices.row_sums([]))
print("ints:", slices.sum_i32(array("i", [1, -2, 3])), slices.sum_u16(array("H", [65535, 1])))
print("owned:", slices.sum_i64(array("q", [1 << 40, 2])), slices.total_f32(array("f", [0.5, 0.25])))
print("nested:", slices.row_sums([array("d", [1, 2]), memoryview(array("d", [3])), [4.0, 5.0]]))
print("lists still copy:", slices.total([1, 2.5]), slices.sum_i32((4, 5)))

# Writable and big enough to release the GIL: copied first (copy-then-release).
big = array("d", range(10_000))
big_ro = memoryview(big).toreadonly()
print("big writable copied:", slices.total(big), slices.addr(big) != big.buffer_info()[0])
print("big read-only shared:", slices.total(big_ro), slices.addr(big_ro) == big.buffer_info()[0])
del big_ro
big.append(1.0)  # the buffer was released after each call
print("released:", len(big))

# Misaligned view: copied into aligned memory, right answer.
raw = bytearray(17)
struct.pack_into("=d", raw, 1, 7.0)
mis = memoryview(raw)[1:].cast("d")
print("misaligned:", slices.total(mis), slices.addr(mis) % 8 == 0)
del mis

# Never reinterpreted.
expect(TypeError, slices.total, array("f", [1.0]))
expect(TypeError, slices.total, array("q", [1]))
expect(TypeError, slices.sum_i32, array("h", [1]))
expect(TypeError, slices.sum_u16, array("h", [1]))
expect(TypeError, slices.total, memoryview(a)[::2])
expect(TypeError, slices.total, memoryview(bytes(32)).cast("d", (2, 2)))
expect(TypeError, slices.total, (ctypes.c_double.__ctype_be__ * 2)())
expect(TypeError, slices.total, b"12345678")
expect(TypeError, slices.total, bytearray(8))
expect(TypeError, slices.row_sums, [array("d", [1]), array("f", [1])])
print("still works:", slices.total(a))
