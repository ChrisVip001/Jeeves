import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path.cwd()))
from pricing import apply_discount


class HiddenPricing(unittest.TestCase):
    def test_general(self):
        self.assertEqual(apply_discount(19.99, 15), 16.99)
        self.assertEqual(apply_discount(200, 25), 150.0)
        self.assertEqual(apply_discount(50, 0), 50.0)
        self.assertEqual(apply_discount(80, 100), 0.0)
        with self.assertRaises(ValueError):
            apply_discount(10, 101)
        with self.assertRaises(ValueError):
            apply_discount(10, -1)


if __name__ == "__main__":
    unittest.main()
