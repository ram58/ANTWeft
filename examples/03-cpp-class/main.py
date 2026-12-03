from inventory import Inventory

shop = Inventory("corner shop")
shop.add("tea", 3)
shop.add("jam", 2)
shop.add("tea", 4)
print(shop.name(), shop.count_of("tea"), shop.counts())
