import unittest
from calc import evaluate


class StarterTest(unittest.TestCase):
    def test_addition(self):
        self.assertEqual(evaluate("1 + 2"), 3)


if __name__ == "__main__":
    unittest.main()
