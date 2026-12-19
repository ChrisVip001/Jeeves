import unittest

from expr import evaluate


class ExprTests(unittest.TestCase):
    def test_precedence(self):
        self.assertEqual(evaluate("2 + 3 * 4"), 14)
        self.assertEqual(evaluate("(2 + 3) * 4"), 20)
        self.assertEqual(evaluate("10 - 2 - 3"), 5)
        self.assertEqual(evaluate("100 / 10 / 2"), 5)

    def test_variables_and_statements(self):
        self.assertEqual(evaluate("x = 2; y = x * 3; y + 4"), 10)
        self.assertEqual(evaluate("x = 1\nx = x + 5\nx"), 6)
        self.assertEqual(evaluate("a = 7"), 7)

    def test_logic_and_compare(self):
        self.assertEqual(evaluate("1 + 2 < 4"), 1)
        self.assertEqual(evaluate("3 == 3 and 2 > 1"), 1)
        self.assertEqual(evaluate("0 or 5"), 1)
        self.assertEqual(evaluate("!0"), 1)

    def test_ternary(self):
        self.assertEqual(evaluate("1 ? 10 : 20"), 10)
        self.assertEqual(evaluate("0 ? 10 : 1 ? 2 : 3"), 2)
        self.assertEqual(evaluate("0 ? (1 / 0) : 7"), 7)

    def test_negative_division(self):
        self.assertEqual(evaluate("-7 / 2"), -4)
        self.assertEqual(evaluate("-7 % 2"), 1)
        self.assertEqual(evaluate("-2 * -3"), 6)

    def test_errors(self):
        for bad in ("", "(1 + 2", "1 +", "x + 1", "1 / 0", "1 $ 2", "1 ? 2"):
            with self.assertRaises(ValueError, msg=bad):
                evaluate(bad)


if __name__ == "__main__":
    unittest.main()
