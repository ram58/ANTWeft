import walk

print(walk.keep(list(range(10)), lambda x: x % 3 == 0))
