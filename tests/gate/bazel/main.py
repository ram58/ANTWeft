import antweft


@antweft.export
def py_triple(x: int) -> int:
    return 3 * x


import ask, mathx, shape

print(mathx.quad(3), shape.Square(1.5).area(), ask.ask(5))
