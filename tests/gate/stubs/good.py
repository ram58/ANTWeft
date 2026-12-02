# pyright: strict
"""Gate check 4: every new type, used correctly. Both checkers must report nothing."""

from array import array

import geo
import typed
from geo import Mark, Weight
from typed import Color, Point, Shape, Tally

total: float = typed.total([1.0, 2.5]) + typed.total(array("d", [1.0])) + typed.total(memoryview(b""))
lengths: list[int] = typed.counts(["a", "bb"]) + typed.counts(("tuple", "ok"))
maybe: int | None = typed.half(4)
hello: str = typed.greet(None) + typed.greet("ada")
color: Color = typed.next(Color.Red)
shape = Shape("tri", Color.Green, [Point(0.0, 0.0), Point(3.0, 0.0)], None)
middle: Point | None = typed.centroid(shape)
check: int = typed.checksum(b"abc") + typed.checksum(bytearray(3))
numbers: list[float] = typed.parse("1, 2.5")
marks = [Mark(1.0, 2.0, Weight.THIN), Mark(3.0, 4.0, Weight.THICK)]
xs: float = geo.sum_x(marks)
mark: Mark | None = geo.first(1)
counts: dict[str, int] = typed.word_counts(["a", "b"])
ntags: int = typed.tags_of({"x"}) + typed.tags_of(frozenset({"y"}))
tally = Tally(1)
after: int = tally.add(2)
copied: Tally | None = tally.copy()
with Tally(5) as t:
    both: int = typed.sum_tallies(tally, t)
labels: list[str] = typed.mapped([1, 2], lambda x: f"#{x}") + typed.mapped([3], str)
if middle is not None and mark is not None and copied is not None:
    print(total, lengths, maybe, hello, color.name, middle.x, check, numbers, xs, mark.weight.name)
