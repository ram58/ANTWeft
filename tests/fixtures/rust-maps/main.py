import tally
from tally import Color, Inventory


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(tally.count(["a", "b", "a"]), tally.total({"x": 1, "y": 41}), tally.total({}))
print(tally.invert({"one": 1, "two": 2}), tally.groups({"a": [1, 2], "b": []}))
print(tally.unique([3, 1, 3, 2]), sorted(tally.common({"a", "b"}, frozenset({"b", "c"}))))
print(tally.colors({1: Color.Red, 2: Color.Green, 3: 0}), tally.pick({"a": 1.5, "b": None}))
print(tally.rows(3), tally.maybe(True), tally.maybe(False), tally.empty())
inv = tally.restock(Inventory("shop", {"pear": 1}, {"fruit"}))
print(inv.stock, sorted(inv.tags), type(inv.stock).__name__, type(inv.tags).__name__)
print(len(tally.count([str(i % 1000) for i in range(100_000)])))
expect(TypeError, tally.total, [("x", 1)])
expect(TypeError, tally.total, {"x": "1"})
expect(TypeError, tally.total, {1: 1})
expect(TypeError, tally.unique, {1, 2})
expect(TypeError, tally.common, ["a"], set())
expect(ValueError, tally.colors, {1: 5})
expect(OverflowError, tally.restock, Inventory("s", {"x": -1}, set()))
print("still works:", tally.total({"a": 1}))
