"""Wasm check: run with `antweft run main.py` and with `antweft run --wasm main.py`; the output is the same."""
import antweft
import fast

print("add", fast.add(2, 40))
print("count", fast.count("héllo ✓"))
print("shout", fast.shout("wasm"))
print("total", fast.total([1.5, 2.5, 3.0]))
print("checksum", fast.checksum(b"\x01\x02\x03"), fast.checksum(bytearray(b"\x05")))
print("mid", fast.mid(fast.Point(0.0, 0.0), fast.Point(4.0, 2.0)))
print("corners", fast.corners(3.0, 4.0))
print("summarise", fast.summarise(fast.Reading("t", [1.0, 2.0], 7)))
print("reading", fast.reading("r"))
print("half", fast.half(10), fast.half(3))
print("greet", fast.greet(None), fast.greet("Ada"))
print("flip", repr(fast.flip(fast.Shade.Light)), repr(fast.flip(1)))
print("parse", fast.parse(" 42 "))
try:
    fast.parse("x")
except antweft.NativeError as e:
    print("parse error:", e)
print("words", fast.words("one two  three"))
try:
    fast.pick([1, 2, 3], 9)
except antweft.RustPanic:
    print("pick panicked")
print("after the panic", fast.add(1, 1))
print("doc", fast.add.__doc__.splitlines()[-1])
