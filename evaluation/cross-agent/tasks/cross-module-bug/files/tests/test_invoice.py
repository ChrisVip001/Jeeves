import unittest
from billing.invoice import Invoice


class InvoiceTest(unittest.TestCase):
    def test_simple(self):
        inv = Invoice()
        inv.add("book", "10.00", 1, "zero")
        self.assertEqual(inv.total(), "10.00")

    def test_standard_tax(self):
        inv = Invoice()
        inv.add("lamp", "50.00", 2)
        self.assertEqual(inv.total(), "120.00")


if __name__ == "__main__":
    unittest.main()
