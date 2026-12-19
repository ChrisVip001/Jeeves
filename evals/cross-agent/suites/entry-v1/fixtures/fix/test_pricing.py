import unittest

from pricing import apply_discount


class PricingTests(unittest.TestCase):
    def test_ten_percent(self):
        self.assertEqual(apply_discount(100.0, 10), 90.0)

    def test_rounding(self):
        self.assertEqual(apply_discount(19.99, 15), 16.99)

    def test_zero(self):
        self.assertEqual(apply_discount(50, 0), 50.0)

    def test_full(self):
        self.assertEqual(apply_discount(80, 100), 0.0)

    def test_invalid(self):
        with self.assertRaises(ValueError):
            apply_discount(10, 101)


if __name__ == "__main__":
    unittest.main()
