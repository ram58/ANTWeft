import words
from words import Stats


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(dict(sorted(words.Count("a b a c").items())), words.Total({"x": 1, "y": 41}), words.Total({}))
print(words.Keys({"b": [1], "a": []}), sorted(words.Unique([3, 1, 3])), type(words.Unique([])).__name__)
print(words.Has({"x", "y"}, "y"), words.Has(frozenset(), "y"), words.Empty())
d = words.Describe(Stats("hi", {"a": 1}))
print(d.Name, d.Counts)
expect(TypeError, words.Total, {"x": None})
expect(TypeError, words.Has, ["x"], "x")
print("still works:", words.Total({"a": 2}))
