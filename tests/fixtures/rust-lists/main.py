import antweft
import lists


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(lists.total([1.5, 2.5, 3]), lists.total((1.0,)), lists.total([]))
print(lists.sum_list(list(range(1001))), lists.sum_list(v=[-5, 5]), lists.sum_list(range(4)))
print(lists.evens(4), lists.evens(0), lists.small([-128, 127]), lists.flags([True, False]))
print(lists.shout_all(["héllo", "wörld ✓"]), lists.join(["a", "b", "c"], "-"), lists.join([], ","))
print(lists.lengths([b"ab", bytearray(b"cde"), memoryview(b"")]), lists.chunks(b"abcdefg", 3))
print(lists.transpose([[1, 2, 3], [4, 5, 6]]), lists.transpose([]))
print(lists.depth3([[["ab", "c"], []], [["déf"]]]), lists.grid(2, 1))
print(lists.parse_all(["1.5", "2"]), lists.empty())
big = [float(i) for i in range(5000)]
print(lists.total(big), len(lists.evens(100_000)), sum(lists.evens(100_000)))
expect(antweft.NativeError, lists.parse_all, ["1", "x"])
expect(antweft.RustPanic, lists.nth, [1, 2], 5)
expect(TypeError, lists.sum_list, [1, "a"])
expect(TypeError, lists.sum_list, "123")
expect(TypeError, lists.sum_list, 5)
expect(TypeError, lists.total, [1.0, None])
expect(OverflowError, lists.sum_list, [1 << 70])
expect(OverflowError, lists.small, [1, 200])
expect(OverflowError, lists.evens, -1)
expect(TypeError, lists.flags, [True, 1])
expect(TypeError, lists.shout_all, ["ok", b"bytes"])
expect(TypeError, lists.lengths, [b"ok", "str"])
expect(TypeError, lists.transpose, [[1, 2], [3, "x"]])
expect(TypeError, lists.transpose, [[1], 2])
expect(TypeError, lists.depth3, [[["a", 1]]])
print("still works:", lists.sum_list([1, 2, 3]))
