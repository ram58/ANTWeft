import threading

import visit

print(visit.sum_mapped([1, 2, 3], lambda x: x * 10))
words = []
print(visit.count_words("the quick brown fox", words.append), words)
print(visit.fold([1.0, 2.0, 3.5], 0.5, lambda acc, x: acc + x))
print(repr(visit.flip(visit.Mood.CALM, lambda m: visit.Mood.LOUD)))
print(visit.moved(visit.Pt(1.0, 2.0), lambda p: visit.Pt(p.x + 1, p.y * 2)))
print(visit.any([1, 3, 6], lambda x: x % 2 == 0), visit.any([1, 3], lambda x: x % 2 == 0))

# C starts 4 threads; each calls Python.
seen = set()


def square(i):
    seen.add(threading.get_ident())
    return i * i


print(visit.par_sum(1000, square), sum(i * i for i in range(1000)))


# An exception stops Python being called again; it's raised when the C function returns.
class Boom(Exception):
    pass


calls = []


def bad(x):
    calls.append(x)
    if x == 2:
        raise Boom(f"no twos ({x})")
    return x


try:
    visit.sum_mapped([1, 2, 3, 4], bad)
except Boom as e:
    print("raised Boom:", e, "| Python called for", calls)
try:
    visit.par_sum(100, lambda i: 1 // (i - 50))
except ZeroDivisionError as e:
    print("from a C thread:", type(e).__name__)  # its message differs between Python versions
try:
    visit.fold([1.0], 0.0, lambda acc, x: "no")
except TypeError as e:
    print("TypeError:", e)
try:
    visit.flip(visit.Mood.CALM, lambda m: 7)
except ValueError as e:
    print("ValueError:", e)
print(visit.sum_mapped([5], lambda x: -x), "still works")
# A callback without a context is carried; one returning a
# pointer still isn't (nothing would own the text).
print(hasattr(visit, "no_context"), hasattr(visit, "returns_text"))
