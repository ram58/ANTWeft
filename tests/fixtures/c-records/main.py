import dataclasses
import pickle

import geom
from geom import Point, Weight, box


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


p = Point(3, 4)
print(p, dataclasses.fields(box)[2].name, box.__match_args__)
print(geom.norm(p), geom.norm_ptr(p), geom.mid(Point(0, 0), Point(2, 6)))
b = box(Point(0, 0), Point(2, 3), Weight.THIN, 7, False)
print(geom.area(b), b)
g = geom.grow(b, 1.0)
print(g, g.weight is Weight.THICK, b.layer)
print(geom.sum_x([Point(1, 0), Point(2, 0), Point(3.5, 0)]), geom.sum_x([]))
print(geom.origin(True), geom.origin(False), geom.make(1.5, -2))
print(pickle.loads(pickle.dumps(g)) == g, geom.line(3), geom.line(0))
expect(TypeError, geom.norm, None)
expect(TypeError, geom.area, box(Point(0, 0), "hi", Weight.THIN, 0, True))
expect(ValueError, geom.area, box(Point(0, 0), Point(1, 1), 2, 0, True))
expect(OverflowError, box, Point(0, 0), Point(1, 1), Weight.THIN, 256, True)
expect(TypeError, geom.sum_x, [Point(1, 1), (2, 2)])
print("still works:", geom.norm(Point(5, 12)))
