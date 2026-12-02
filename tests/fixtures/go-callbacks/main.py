import walk

print(walk.Apply([1, 2, 3], lambda x: x * 10))
words = []
print(walk.Words("the quick brown fox", words.append), words)
print(walk.Fold([1.0, 2.0, 3.5], 0.5, lambda acc, x: acc + x))
print(repr(walk.Flip(walk.Mood.Calm, lambda m: walk.Mood.Loud)))
print(walk.Moved(walk.Pt(1.0, 2.0), lambda p: walk.Pt(p.X + 1, p.Y * 2)))
print(walk.Lists(lambda xs: [x * x for x in reversed(xs)]))
print(walk.Maybe(lambda v: None if v is None else f"got {v}"))
print(sorted(walk.Counts(lambda d: {**d, "b": 2}).items()))
print(walk.ParSum(1000, lambda i: i * i), sum(i * i for i in range(1000)))
got = []
walk.Bag([5, 6, 7]).Each(got.append)
print(got)


class Boom(Exception):
    pass


calls = []


def bad(x):
    calls.append(x)
    if x == 2:
        raise Boom(f"no twos ({x})")
    return x


try:
    walk.Apply([1, 2, 3, 4], bad)
except Boom as e:
    print("raised Boom:", e, "| Python called for", calls)
try:
    walk.ParSum(100, lambda i: 1 // (i - 50))
except ZeroDivisionError as e:
    print("from a goroutine:", type(e).__name__)  # its message differs between Python versions
try:
    walk.Fold([1.0], 0.0, lambda acc, x: "no")
except TypeError as e:
    print("TypeError:", e)
print(walk.Apply([5], lambda x: -x), "still works")
print(hasattr(walk, "Fallible"))
