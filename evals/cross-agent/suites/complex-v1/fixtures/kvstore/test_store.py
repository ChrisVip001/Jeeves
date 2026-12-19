import unittest

from store import KVStore


class BaseStoreTests(unittest.TestCase):
    def test_put_get_delete(self):
        s = KVStore()
        s.put("a", 1)
        self.assertEqual(s.get("a"), 1)
        self.assertEqual(s.get("missing", "x"), "x")
        self.assertEqual(s.delete("a"), 1)
        self.assertIsNone(s.get("a"))
        self.assertIsNone(s.delete("a"))

    def test_keys_sorted(self):
        s = KVStore()
        for k in ("b", "a", "c"):
            s.put(k, k)
        self.assertEqual(s.keys(), ["a", "b", "c"])

    def test_invalid_key(self):
        s = KVStore()
        for k in ("", None, 3):
            with self.assertRaises(ValueError):
                s.put(k, 1)


if __name__ == "__main__":
    unittest.main()
