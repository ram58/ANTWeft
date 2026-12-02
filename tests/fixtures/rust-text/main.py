import antweft
import text

print(text.greet("wörld"), text.shout("abc"), text.count_chars("日本語 ✓"))
print(text.version(), text.magic())
print(text.checksum(b"\x01\x02\x03"), text.checksum(bytearray(b"ab")), text.checksum(memoryview(b"xyz")[1:]))
print(text.reversed(b"abc"), text.reversed(b""), repr(text.greet("")))
big = "ab" * 50_000
print(len(text.repeat(big, 3)), text.count_chars(big), text.checksum(b"\xff" * 100_000))
print(text.parse_ratio("3/4"), text.check(200), text.decode(b"caf\xc3\xa9"))


def expect(exc, f, *args):
    try:
        f(*args)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
        return e
    print(f"no {exc.__name__}!")


expect(antweft.NativeError, text.parse_ratio, "3:4")
expect(antweft.NativeError, text.parse_ratio, "x/4")
expect(antweft.NativeError, text.check, 300)
expect(antweft.NativeError, text.decode, b"\xff")
e = expect(antweft.RustPanic, text.explode, "bad input")
print(e.message, e.file, e.line, isinstance(e, antweft.AntweftError))
expect(antweft.RustPanic, text.index, b"abc", 10)
print("still works after panics:", text.greet("again"))
expect(TypeError, text.greet, b"bytes")
expect(TypeError, text.checksum, "str")
expect(TypeError, text.checksum, 5)
expect(UnicodeEncodeError, text.greet, "\ud800")
expect(AttributeError, getattr, text, "words")
expect(AttributeError, getattr, text, "nope")
print(hasattr(text, "greet"), hasattr(text, "words"))
