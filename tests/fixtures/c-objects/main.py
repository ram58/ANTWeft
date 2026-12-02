import gc

import antweft
import buffer
from buffer import Buffer


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


b = Buffer(2)
print(b.push(1.5), b.push(2.5), b.push(3), b.sum(), b.len())
b.extend([10, 20])
other = Buffer(capacity=1)
other.push(100)
print(b.len(), b.absorb(other), buffer.total(b, other))
c = b.clone()
c.push(1)
print(c.len(), b.len(), type(c).__name__)
print(Buffer.from_csv("1,2,3.5").sum(), Buffer.from_csv(""))
print("live:", buffer.live_buffers())
del c
gc.collect()
print("after del:", buffer.live_buffers())
with Buffer(1) as w:
    w.push(1)
print("after with:", buffer.live_buffers())
expect(ValueError, w.sum)
expect(ValueError, b.absorb, b)
expect(TypeError, b.push, "x")
expect(TypeError, buffer.total, b, 1)
expect(AttributeError, getattr, buffer, "buffer_free")
expect(AttributeError, getattr, buffer, "buffer_shared")
print("still works:", Buffer(1).push(5))
