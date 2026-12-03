import antweft


@antweft.export
def price_of(item: str) -> float:
    return {"tea": 2.5, "jam": 4.0}.get(item, 0.0)


import basket

print(basket.total())
