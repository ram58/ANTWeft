import antweft
import kinds
from kinds import Color, Sign


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(list(Color), list(Sign))
print(Color.__module__, Color.__qualname__, Color.Green == 5, isinstance(Color.Blue, int))
print(repr(kinds.next(Color.Red)), repr(kinds.next(5)), repr(kinds.next(c=Color.Blue)))
print(kinds.next(Color.Green) is Color.Blue, kinds.sign(-2.5) is Sign.Minus, repr(kinds.sign(0.0)))
print(kinds.value(Color.Blue), kinds.value(0), kinds.sign(3).name)
print(kinds.count_red([Color.Red, 0, Color.Blue]), kinds.palette())
print(kinds.half(10), kinds.half(3), kinds.or_zero(None), kinds.or_zero(7), kinds.or_zero(x=None))
print(kinds.greet(None), "|", kinds.greet("ada"), "|", kinds.shout(None), kinds.shout("ok"))
print(kinds.first_word("  hello world"), kinds.first_word("   "))
print(kinds.size(None), kinds.size(b"abc"), kinds.size(bytearray(5)), kinds.size(b""))
print(kinds.total(None), kinds.total([1.5, 2.5]), kinds.total([]))
print(kinds.words("a b c"), kinds.words(""))
print(kinds.present([1, None, 3, None]), kinds.present([]), kinds.holes(5))
print(kinds.colors([Color.Red, None, 5]), repr(kinds.maybe_color(5)), kinds.maybe_color(9))
print(repr(kinds.parse_color("red")), kinds.parse_color(""))
print(kinds.flag(True), kinds.flag(False), kinds.flag(None), kinds.small(255), kinds.small(None))
big = "x" * 40_000  # an option of text over 16 KiB releases the GIL; still correct
print(len(kinds.shout(big)), kinds.size(bytes(40_000)))

expect(ValueError, kinds.next, 7)
expect(ValueError, kinds.next, -1)
expect(TypeError, kinds.next, "Red")
expect(TypeError, kinds.next, True)
expect(TypeError, kinds.next, 5.0)
expect(TypeError, kinds.next, Sign.Plus)
expect(ValueError, kinds.count_red, [Color.Red, 3])
expect(ValueError, kinds.colors, [None, 1])
expect(TypeError, kinds.or_zero, "1")
expect(OverflowError, kinds.small, 256)
expect(TypeError, kinds.greet, 5)
expect(TypeError, kinds.size, "text")
expect(TypeError, kinds.present, [1, "x"])
expect(TypeError, kinds.flag, 1)
expect(antweft.NativeError, kinds.parse_color, "mauve")
print("still works:", kinds.next(Color.Red).name)
