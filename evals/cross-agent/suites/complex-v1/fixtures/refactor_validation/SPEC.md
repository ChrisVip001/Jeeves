# Inventory Validation Refactor

Implement shared validation in `inventory/validation.py` and refactor both
`inventory/reservations.py` and `inventory/orders.py` to use it.

## Validation API

- `validate_sku(sku)`: `sku` must be a `str` matching `^[A-Z]{2}-\d{4}$`.
  Otherwise raise `ValueError(f"invalid sku: {sku!r}")`.
- `validate_qty(qty)`: `qty` must be an `int` and **not** a `bool`, with
  `1 <= qty <= 999`. Otherwise raise `ValueError(f"invalid quantity: {qty!r}")`.
- `validate_price(price_cents)`: `price_cents` must be an `int` and **not** a
  `bool`, with `price_cents >= 0`. Otherwise raise
  `ValueError(f"invalid price: {price_cents!r}")`.

## Rules

- `reservations.reserve(stock, sku, qty)` validates sku and qty, checks stock
  (`ValueError(f"insufficient stock for {sku}: have {have}, need {qty}")`),
  returns a **new** dict with the stock reduced, and never mutates `stock`.
- `orders.place_order(stock, lines)` accepts a list of dicts with `sku`, `qty`,
  `price_cents`. It processes lines in order against a copy of stock, returns
  `(new_stock, total_cents)`, never mutates `stock`, and is atomic: any invalid
  line or insufficient stock raises without returning partial state.
  Line items that are not dicts raise `TypeError`. Missing/invalid fields are
  reported by the validators.
- Validation rules and error-message strings must live **only** in
  `inventory/validation.py`. `reservations.py` and `orders.py` must call the
  shared validators instead of re-implementing checks.
- Do not modify `tests/test_inventory.py`.
