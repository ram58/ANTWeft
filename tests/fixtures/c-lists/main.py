import antweft
import arrays


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


print(arrays.total([1.5, 2.5, 3]), arrays.total(()), arrays.total(xs=[1]))
print(arrays.dot([1, 2, 3], [4, 5, 6]), arrays.count_true([True, False, True]))
print(arrays.evens(4), arrays.evens(0), arrays.squares([3, 255]), arrays.primes(), arrays.nothing())
print(arrays.total([float(i) for i in range(5000)]), sum(arrays.evens(100_000)))
expect(antweft.NativeError, arrays.broken)
expect(TypeError, arrays.total, [1.0, "x"])
expect(TypeError, arrays.total, "abc")
expect(OverflowError, arrays.dot, [1, 1 << 40], [1])
expect(OverflowError, arrays.squares, [70000])
expect(TypeError, arrays.count_true, [True, 0])
print("still works:", arrays.total([1.0]))
