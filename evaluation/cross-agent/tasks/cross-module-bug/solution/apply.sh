cat >> tests/test_invoice.py.new <<'PY'
import unittest
from billing.invoice import Invoice
from billing.money import to_cents


class RegressionTest(unittest.TestCase):
    def test_cents_exact(self):
        self.assertEqual(to_cents("19.99"), 1999)

    def test_total_twice(self):
        inv = Invoice()
        inv.add("lamp", "50.00", 2)
        inv.total()
        self.assertEqual(inv.total(), "120.00")

    def test_half_up_once(self):
        inv = Invoice()
        inv.add("a", "0.01", 1, "reduced")
        inv.add("b", "0.01", 1, "reduced")
        inv.add("c", "0.01", 1, "reduced")
        self.assertEqual(inv.total(), "0.03")
PY
mv tests/test_invoice.py.new tests/test_regressions.py
