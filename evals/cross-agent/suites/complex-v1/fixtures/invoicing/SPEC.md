# Invoicing Engine Specification

Modules:
- `invoicing/parsing.py`: `parse_items(raw_items)`
- `invoicing/rounding.py`: `round_half_up_fraction(numerator, denominator)`
- `invoicing/pricing.py`: `build_invoice(raw_items, *, member=False, coupon=None)`
- `invoicing/formatting.py`: `render_invoice(invoice)`

## Parsing

`raw_items` must be a non-empty list of dicts. Each item needs:
- `qty`: an int (not bool) from 1 to 999 inclusive
- `unit_cents`: an int (not bool) >= 0
Invalid input raises `ValueError`. Return a list of normalized dicts:
`{"qty": qty, "unit_cents": unit_cents, "line_total": qty * unit_cents}`.

## Rounding

`round_half_up_fraction(numerator, denominator)` computes a non-negative
rational half-up to the nearest integer using integer arithmetic:
`floor(numerator / denominator + 0.5)` (no Python `round()`, no floats).
Example: `(1005 * 10) / 100 = 100.5 -> 101`.

## Pricing

- `subtotal` = sum of line totals.
- If `member`: `member_discount = round_half_up_fraction(subtotal * 10, 100)`;
  otherwise 0. `after_member = subtotal - member_discount`.
- Coupons: `None`, `"SAVE500"` (500 cents), or `"SAVE1000"` (1000 cents).
  Any other value raises `ValueError`.
  `coupon_discount = min(coupon_value, after_member)` (0 when no coupon).
  `taxable = after_member - coupon_discount`.
- `tax = round_half_up_fraction(taxable * 825, 10000)` (8.25%).
- `shipping = 0 if member or taxable >= 5000 else 499`.
- `total = taxable + tax + shipping`.
- Return exactly the keys:
  `subtotal`, `member_discount`, `coupon_discount`, `tax`, `shipping`,
  `total`, `items`.

## Formatting

`render_invoice(invoice)` returns exactly these 6 lines in this order, each
amount formatted with a leading `$` and exactly two decimals, with a trailing
newline at the end:

```
Subtotal: $<subtotal>
Member discount: -$<member_discount>
Coupon: -$<coupon_discount>
Tax: $<tax>
Shipping: $<shipping>
Total: $<total>
```

Do not modify `tests/test_invoicing.py`. Run the tests and reply with only FIXED.
