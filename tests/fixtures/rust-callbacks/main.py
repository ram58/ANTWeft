import threading

import cb

print(cb.apply([1, 2, 3], lambda x: x * 10))
print(cb.keep(["apple", "kiwi", "avocado"], lambda w: w.startswith("a")))
print(cb.fold([1.0, 2.0, 3.5], 0.0, lambda acc, x: acc + x))
seen = []
cb.each(4, seen.append)
print(seen)
print(cb.shout(str.upper))
print(cb.moods(lambda m: cb.Mood.Loud if m == cb.Mood.Calm else cb.Mood.Calm))
print(cb.moved(cb.Pt(1.0, 2.0), lambda p: cb.Pt(p.x + 1, p.y * 2)))
print(cb.lists(lambda xs: [x * x for x in reversed(xs)]))
print(cb.maybe(lambda v: None if v is None else f"got {v}"))
print(cb.raw(lambda b: b.upper() + b"!"))

# Threads: Rust starts 4, each calls Python.
names = set()


def square(x):
    names.add(threading.current_thread().ident)
    return x * x


print(cb.par_apply(list(range(12)), square))

# Methods take callbacks too.
bag = cb.Bag([5, 6, 7, 8])
got = []
bag.visit(got.append)
print(got, bag.retain(lambda i: i % 2 == 0))


# An exception in the callback comes back unchanged, from any thread.
class Boom(Exception):
    pass


def bad(x):
    if x == 7:
        raise Boom(f"no sevens ({x})")
    return x


for f in (cb.apply, cb.par_apply):
    try:
        f(list(range(10)), bad)
    except Boom as e:
        print(f.__name__, "raised Boom:", e, "| traceback reaches bad():", e.__traceback__.tb_next is not None)

# A wrong result type is a TypeError, like a wrong argument.
try:
    cb.apply([1], lambda x: "one")
except TypeError as e:
    print("TypeError:", e)

# Not callable.
try:
    cb.apply([1], 5)
except TypeError as e:
    print("TypeError:", e)

print(cb.apply([2], lambda x: -x), "still works")
print(hasattr(cb, "kept"))
