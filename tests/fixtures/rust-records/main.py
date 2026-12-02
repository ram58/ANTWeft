import copy
import dataclasses
import gc
import pickle
import weakref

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


p = Point(3.0, 4)
print(p, p == Point(3, 4), p != Point(4, 3), hash(p) == hash(Point(3.0, 4.0)))
print(dataclasses.is_dataclass(Point), [f.name for f in dataclasses.fields(Point)], Point.__match_args__)
print(all(f.default is dataclasses.MISSING for f in dataclasses.fields(Shape)), Point.__module__, Point.__qualname__)
print(dataclasses.asdict(p), dataclasses.astuple(p), dataclasses.replace(p, y=0.0))
match p:
    case Point(x, y):
        print("matched", x, y)
print(copy.copy(p), copy.deepcopy(p) == p, pickle.loads(pickle.dumps(p)) == p)
print(shapes.norm(p), shapes.norm_ref(p=p), shapes.mid(Point(0, 0), Point(2, 4)))
print(shapes.grid(3), shapes.sum_x(shapes.grid(4)), shapes.sum_x([]))
print(shapes.first([Point(1, 2), Point(3, 4)]), shapes.first([]))
print(shapes.maybe_norm(None), shapes.maybe_norm(Point(6, 8)))
print(shapes.parse(" 1.5, -2"))

s = shapes.square("sq", 2.0)
print(s)
print(type(s.kind).__name__, s.kind is Kind.Closed, type(s.points), type(s.tags[0]).__name__, s.data)
print(shapes.describe(s))
t = shapes.relabel(s, "moved")
print(t.label, t.origin, s.label, s.origin)
mine = Shape("mine", Kind.Open, [Point(1, 1)], [Tag("a", None), Tag("b", 255)], Point(5, 6), b"xy", 300, False)
print(shapes.describe(mine))
print(pickle.loads(pickle.dumps(mine)) == mine, copy.deepcopy(mine) == mine)
many = shapes.shapes(3)
print([m.label for m in many], many[2].points[2], len(shapes.grid(100_000)))

expect(dataclasses.FrozenInstanceError, setattr, p, "x", 1.0)
expect(AttributeError, delattr, p, "x")
expect(TypeError, Point, "a", 2.0)
expect(TypeError, Point, 1.0)
expect(TypeError, hash, Shape("x", Kind.Open, [], [], None, b"", 1, True))
expect(OverflowError, Shape, "x", Kind.Open, [], [], None, b"", 40_000, True)
expect(TypeError, shapes.norm, (3, 4))
expect(TypeError, shapes.norm, Tag("x", None))
expect(TypeError, shapes.sum_x, [Point(1, 1), None])
expect(TypeError, shapes.describe, Shape("x", Kind.Open, [Point(1, 1), "p"], [], None, b"", 1, True))
expect(TypeError, shapes.describe, Shape("x", Kind.Open, [], [Tag("t", "heavy")], None, b"", 1, True))
expect(ValueError, shapes.describe, Shape("x", 2, [], [], None, b"", 1, True))
expect(TypeError, shapes.describe, Shape(None, Kind.Open, [], [], None, b"", 1, True))
expect(OverflowError, shapes.describe, Shape("x", Kind.Open, [], [Tag("t", 256)], None, b"", 1, True))
expect(antweft.NativeError, shapes.parse, "nope")

# Garbage collection: a record reachable only from a cycle through its own list field is freed.
loop = Shape("loop", Kind.Open, [], [], None, b"", 1, True)
loop.points.append(loop)
ref = weakref.ref(loop)
del loop
gc.collect()
print("collected:", ref() is None)
print("still works:", shapes.norm(Point(5, 12)))
