import antweft
import shapes
from shapes import Kind, Point, Shape, Tag


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(list(Kind), Point(1, 2), shapes.Total([1.5, 2.5]), shapes.Total([]))
print(shapes.Evens(7), shapes.Evens(0), shapes.Upper(["héllo", "x"]), shapes.Upper([]))
print(shapes.Transpose([[1, 2, 3], [4, 5, 6]]), shapes.Chunks(b"abcdefg", 3))
print(shapes.Half(10), shapes.Half(3), shapes.OrZero(None), shapes.OrZero(7))
print(shapes.Greet(None), "|", shapes.Greet("ada"))
print(repr(shapes.Next(Kind.Open)), shapes.Next(1) is Kind.Dashed, repr(shapes.Next(Kind.Back)))
print(shapes.Mid(Point(0, 0), Point(2, 4)), shapes.Grid(3), shapes.First([]), shapes.First(shapes.Grid(2)))
s = shapes.Square("sq", 2.0)
print(s)
print(shapes.Describe(s), "|", shapes.Describe(Shape("mine", Kind.Open, [], [Tag("t", 3)], Point(1, 1), b"", 0, False)))
print([repr(k) for k in shapes.Kinds([Kind.Open, 1, Kind.Back])], shapes.Parse("abc"))
print(len(shapes.Grid(100_000)), sum(shapes.Evens(100_000)))
expect(antweft.NativeError, shapes.Parse, "")
expect(ValueError, shapes.Next, 3)
expect(TypeError, shapes.Total, ["x"])
expect(TypeError, shapes.Mid, Point(0, 0), (1, 2))
expect(TypeError, shapes.Describe, Shape("x", Kind.Open, [Point(1, 1), "p"], [], None, b"", 0, True))
expect(OverflowError, shapes.Describe, Shape("x", Kind.Open, [], [Tag("t", 300)], None, b"", 0, True))
print("still works:", shapes.Total([1, 2]))
