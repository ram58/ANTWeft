import colors
from colors import Color, sign


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(list(Color), list(sign))
print(repr(colors.next(Color.RED)), colors.next(5) is Color.BLUE, colors.value(Color.BLUE), colors.value(0))
print(repr(colors.sign_of(-3.0)), colors.sign_of(0.0).name, colors.flip(sign.MINUS), colors.flip(1))
print(colors.count_red([Color.RED, 0, Color.BLUE, 5]), colors.count_red([]))
expect(ValueError, colors.next, 1)
expect(TypeError, colors.next, None)
expect(ValueError, colors.flip, 2)
expect(ValueError, colors.count_red, [0, 9])
expect(ValueError, colors.broken)
print("still works:", colors.next(Color.BLUE).name)
