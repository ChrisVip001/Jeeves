RATES = {"standard": "0.20", "reduced": "0.05", "zero": "0"}


def apply_tax(cents, category):
    return cents + cents * float(RATES[category])
