from decimal import Decimal, ROUND_HALF_UP

from billing.money import to_cents, fmt
from billing.tax import apply_tax


class Invoice:
    def __init__(self):
        self.lines = []

    def add(self, description, unit_price, qty, category="standard"):
        self.lines.append({"description": description, "unit": to_cents(unit_price), "qty": qty, "category": category})

    def line_total(self, line):
        return apply_tax(line["unit"] * line["qty"], line["category"])

    def total_cents(self):
        total = sum((self.line_total(line) for line in self.lines), Decimal(0))
        return int(total.quantize(Decimal(1), rounding=ROUND_HALF_UP))

    def total(self):
        return fmt(self.total_cents())
