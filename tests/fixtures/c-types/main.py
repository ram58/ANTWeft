import antweft
import textc

print(textc.add(40, 2), textc.add(a=1, b=2), textc.small(1, 2, 3), textc.mean(1.0, 2.0))
print(textc.both(True, False), textc.nothing(1), textc.legacy(21))
print(textc.count_chars("日本語 ✓"), textc.count_text("héllo"), textc.count_text("a\0b"))
print(textc.checksum(b"\x01\x02\x03"), textc.checksum(bytearray(b"ab")), textc.first_byte(b"A"), textc.first_byte(b""))
print(textc.version(), textc.greet("wörld"), textc.maybe(True), textc.maybe(False))
print(textc.check_positive(5))
print(textc.checksum(b"\xff" * 100_000), textc.count_text("ab" * 50_000))


def expect(exc, f, *args):
    try:
        f(*args)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


expect(antweft.NativeError, textc.check_positive, -1)
expect(ValueError, textc.count_chars, "a\0b")
expect(OverflowError, textc.small, 200, 0, 0)
expect(TypeError, textc.checksum, "str")
expect(TypeError, textc.count_chars, b"bytes")
expect(AttributeError, getattr, textc, "helper")
print(hasattr(textc, "hidden"))
