import core, stats

core.bump(100)
stats.bump_many(5)
print("one counter:", core.total())
