# pyright: strict
"""Gate check 4: each line marked `# error` is a mistake both checkers must report."""

from array import array

import geo
import typed
from geo import Mark, Weight
from typed import Color, Point, Shape, Tally

typed.total(["1.0"])  # error
typed.counts([1, 2])  # error
typed.half("4")  # error
typed.greet(5)  # error
typed.next(Weight.THIN)  # error
Point("0", 0.0)  # error
Shape("tri", Color.Green, [(0.0, 0.0)], None)  # error
typed.checksum("text")  # error
geo.sum_x([Point(1.0, 2.0)])  # error
Mark(1.0, 2.0)  # error
name: str = typed.half(4)  # error
typed.total(array("d"), 1)  # error
Tally("1")  # error
Tally(1).add("2")  # error
typed.sum_tallies(Tally(1), 2)  # error
copy_count: int = Tally(1).copy()  # error
typed.word_counts({"a": 1})  # error
bad_counts: dict[str, str] = typed.word_counts(["a"])  # error
typed.tags_of(["x"])  # error
typed.mapped([1], 5)  # error
typed.mapped([1], lambda a, b: "x")  # error
bad_labels: list[int] = typed.mapped([1], str)  # error
