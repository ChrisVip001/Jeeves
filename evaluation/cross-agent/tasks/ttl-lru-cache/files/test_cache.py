import unittest
from cache import TTLCache


class Clock:
    def __init__(self):
        self.now = 0.0

    def __call__(self):
        return self.now


class StarterTest(unittest.TestCase):
    def test_get_and_set(self):
        c = TTLCache(2, 10, Clock())
        c.set("a", 1)
        self.assertEqual(c.get("a"), 1)
        self.assertIsNone(c.get("b"))

    def test_lru_eviction(self):
        c = TTLCache(2, 10, Clock())
        c.set("a", 1)
        c.set("b", 2)
        c.get("a")
        c.set("c", 3)
        self.assertEqual(c.keys(), ["a", "c"])


if __name__ == "__main__":
    unittest.main()
