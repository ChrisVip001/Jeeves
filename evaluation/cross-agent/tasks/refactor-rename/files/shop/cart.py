from shop.pricing import calc


class Cart:
    def __init__(self):
        self.items = []

    def add(self, price, qty=1):
        self.items.append((price, qty))

    def checkout(self, discount=0.0):
        return calc(self.items, discount)
