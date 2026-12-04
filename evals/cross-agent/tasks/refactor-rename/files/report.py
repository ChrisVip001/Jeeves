from shop import pricing


def summary(orders):
    return [pricing.calc(order) for order in orders]
