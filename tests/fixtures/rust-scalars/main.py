import inspect

import antweft

import nums

print(nums.add(40, 2), nums.add(a=40, b=2), nums.add(40, b=2))
print(nums.small(-128, -32768, 2**31 - 1))
print(nums.unsigned(255, 65535, 2**32 - 1, 2**64 - 2**33))
print(nums.index(10, 3), nums.index(len=10, back=-5))
print(nums.mean(1.5, 2.5), nums.mean(1, 2), nums.half(3.0))
print(nums.both(True, True), nums.both(True, False))
print(nums.answer(), nums.nothing(7))
print(nums.doubled(21))
print(inspect.signature(nums.add))
print(nums.add.__doc__.strip())


def expect(exc, f, *args, **kwargs):
    try:
        f(*args, **kwargs)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


expect(OverflowError, nums.small, 128, 0, 0)
expect(OverflowError, nums.unsigned, -1, 0, 0, 0)
expect(OverflowError, nums.unsigned, 0, 0, 0, 2**64)
expect(OverflowError, nums.add, 2**63, 0)
expect(TypeError, nums.add, "4", 2)
expect(TypeError, nums.add, 1.5, 2)
expect(TypeError, nums.mean, "x", 1.0)
expect(TypeError, nums.both, 1, True)
expect(TypeError, nums.add, 1)
expect(TypeError, nums.add, 1, 2, 3)
expect(TypeError, nums.add, 1, a=2)
expect(TypeError, nums.add, 1, c=2)
expect(TypeError, nums.answer, 1)
expect(antweft.RustPanic, nums.divide, 1, 0)
print("still works after a panic:", nums.divide(84, 2))
