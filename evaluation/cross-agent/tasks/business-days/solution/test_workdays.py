import datetime as dt
import unittest
from workdays import load_holidays, is_business_day, add_business_days, business_days_between

H = load_holidays()
D = dt.date


class T(unittest.TestCase):
    def test_load(self): self.assertIn(D(2026, 12, 25), H)
    def test_weekend(self): self.assertFalse(is_business_day(D(2026, 11, 7), H))
    def test_add(self): self.assertEqual(add_business_days(D(2026, 12, 24), 1, H), D(2026, 12, 28))
    def test_between(self): self.assertEqual(business_days_between(D(2026, 12, 24), D(2026, 12, 28), H), 1)


if __name__ == "__main__":
    unittest.main()
