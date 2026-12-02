import antweft
import basics
import tool


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(basics.Add(40, 2), basics.AddInt(a=-1, b=1), basics.Small(-128, 255), basics.Wide(2**64 - 1))
print(basics.Half(3.0), basics.Mean(1, 2), basics.Not(False), basics.Runes("héllo ✓ 日本"))
print(basics.Shout("héllo"), repr(basics.Empty()), basics.Sum(b"abc"), basics.Sum(b""))
print(basics.Reverse(b"abc"), basics.Reverse(bytearray(b"xy")), basics.Reverse(b""))
print(basics.Keep("one"), basics.Keep("two"), basics.Kept(0), basics.Kept(1))
print(basics.Parse("42"), basics.Check(True), basics.Tick(), tool.Twice(21))
expect(antweft.NativeError, basics.Parse, "x")
expect(antweft.NativeError, basics.Check, False)
expect(antweft.GoPanic, basics.Boom, 5)
expect(OverflowError, basics.Small, 200, 0)
expect(TypeError, basics.Shout, b"bytes")
expect(TypeError, basics.Not, 1)
expect(AttributeError, getattr, basics, "Pair")
try:
    basics.Boom(9)
except antweft.GoPanic as e:
    print("panic at", e.file, e.line)
print("still works:", basics.Add(1, 2))
