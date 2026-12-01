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
        total = 0
        for line in self.lines:
            line["unit"] = self.line_total(line) / line["qty"]
            total += line["unit"] * line["qty"]
        return round(total)

    def total(self):
        return fmt(self.total_cents())
