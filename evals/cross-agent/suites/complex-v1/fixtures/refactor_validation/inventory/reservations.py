import re

_SKU = re.compile(r"^[A-Z]{2}-\d{4}$")


def reserve(stock, sku, qty):
    if not isinstance(sku, str) or not _SKU.fullmatch(sku):
        raise ValueError(f"invalid sku: {sku!r}")
    if type(qty) is not int or qty < 1 or qty > 999:
        raise ValueError(f"invalid quantity: {qty!r}")
    have = stock.get(sku, 0)
    if have < qty:
        raise ValueError(f"insufficient stock for {sku}: have {have}, need {qty}")
    result = dict(stock)
    result[sku] = have - qty
    return result
