import re

_SKU = re.compile(r"^[A-Z]{2}-\d{4}$")


def _check_price(price_cents):
    if not isinstance(price_cents, int) or price_cents < 0:
        raise ValueError(f"invalid price: {price_cents!r}")


def _validate_line(stock, sku, qty, price_cents):
    if not isinstance(sku, str) or not _SKU.fullmatch(sku):
        raise ValueError(f"invalid sku: {sku!r}")
    if not isinstance(qty, int) or qty < 1 or qty > 999:
        raise ValueError(f"invalid quantity: {qty!r}")
    _check_price(price_cents)
    have = stock.get(sku, 0)
    if have < qty:
        raise ValueError(f"insufficient stock for {sku}: have {have}, need {qty}")
    result = dict(stock)
    result[sku] = have - qty
    return result


def place_order(stock, lines):
    current = dict(stock)
    total = 0
    for line in lines:
        if not isinstance(line, dict):
            raise TypeError("line must be a dict")
        current = _validate_line(
            current, line.get("sku"), line.get("qty"), line.get("price_cents")
        )
        total += line["qty"] * line["price_cents"]
    return current, total
