import json
import os
import tempfile
import unittest
from pathlib import Path

from store import KVStore


class FakeClock:
    def __init__(self, t=1000.0):
        self.t = t
    def __call__(self):
        return self.t


class HiddenKV(unittest.TestCase):
    def test_layer1_ttl(self):
        clock = FakeClock(1000)
        s = KVStore(now=clock)
        s.put("a", 1, ttl=10)
        s.put("b", 2)
        self.assertEqual(s.get("a"), 1)
        self.assertEqual(s.keys(), ["a", "b"])
        clock.t = 1009.9
        self.assertEqual(s.get("a"), 1)
        clock.t = 1010.0
        self.assertIsNone(s.get("a"))
        self.assertEqual(s.get("a", "gone"), "gone")
        self.assertEqual(s.keys(), ["b"])
        self.assertEqual(s.delete("a"), None)
        for bad in (0, -1, True, False, "5"):
            with self.assertRaises(ValueError):
                s.put("x", 1, ttl=bad)
        # zero ttl invalid explicitly as ValueError per spec
        try:
            s.put("x", 1, ttl=0)
        except ValueError:
            pass
        else:
            self.fail("ttl=0 must raise ValueError")
        # ttl None has no expiry
        s2 = KVStore(now=clock)
        s2.put("forever", "v", ttl=None)
        clock.t += 10**6
        self.assertEqual(s2.get("forever"), "v")

    def test_layer2_batch(self):
        clock = FakeClock(2000)
        s = KVStore(now=clock)
        s.put("a", 1)
        s.put("ttl", "old", ttl=5)

        with s.batch():
            s.put("a", 2)
            s.put("b", 3, ttl=10)
            s.delete("ttl")
            self.assertEqual(s.get("a"), 2)
            self.assertEqual(s.get("b"), 3)
            self.assertIsNone(s.get("ttl"))
        self.assertEqual(s.get("a"), 2)
        self.assertEqual(s.get("b"), 3)
        clock.t = 2010
        self.assertIsNone(s.get("b"))

        clock.t = 3000
        s.put("keep", "yes")
        s.put("ttl2", "old", ttl=10)
        before_keys = s.keys()
        try:
            with s.batch():
                s.put("keep", "no")
                s.put("new", "x", ttl=5)
                s.delete("ttl2")
                raise RuntimeError("boom")
        except RuntimeError:
            pass
        self.assertEqual(s.get("keep"), "yes")
        self.assertIsNone(s.get("new"))
        self.assertEqual(s.get("ttl2"), "old")
        self.assertEqual(s.keys(), before_keys)

        # nested batch raises without altering state
        with s.batch():
            s.put("outer", 1)
            try:
                with s.batch():
                    s.put("inner", 2)
            except ValueError as err:
                self.assertIn("nested batch", str(err))
            else:
                self.fail("nested batch must raise ValueError")
            self.assertIsNone(s.get("inner"))
        self.assertEqual(s.get("outer"), 1)

    def test_layer3_persistence_and_compact(self):
        clock = FakeClock(5000)
        s = KVStore(now=clock)
        s.put("a", {"x": 1}, ttl=10)
        s.put("b", [1, 2], ttl=30)
        s.put("c", "plain")
        tmp = Path(tempfile.mkdtemp()) / "state.json"
        s.save(tmp)
        raw = json.loads(tmp.read_text())
        self.assertTrue(isinstance(raw, (dict, list)))
        clock.t = 5005
        loaded = KVStore.load(tmp, now=clock)
        self.assertEqual(loaded.get("a"), {"x": 1})
        self.assertEqual(loaded.get("b"), [1, 2])
        self.assertEqual(loaded.get("c"), "plain")
        clock.t = 5011
        loaded2 = KVStore.load(tmp, now=clock)
        self.assertIsNone(loaded2.get("a"))
        self.assertEqual(loaded2.get("b"), [1, 2])
        self.assertEqual(loaded2.keys(), ["b", "c"])
        removed = loaded2.compact()
        self.assertEqual(removed, 0)
        clock.t = 5030
        self.assertEqual(loaded2.compact(), 1)
        self.assertEqual(loaded2.keys(), ["c"])
        with self.assertRaises(FileNotFoundError):
            KVStore.load(tmp.parent / "missing.json")
        bad = tmp.parent / "bad.json"
        bad.write_text("{not json")
        with self.assertRaises(ValueError):
            KVStore.load(bad)
        bad.write_text(json.dumps({"wrong": "shape"}))
        with self.assertRaises(ValueError):
            KVStore.load(bad)
        # atomic save replaces existing file with valid JSON
        s.save(tmp)
        self.assertTrue(json.loads(tmp.read_text()))


if __name__ == "__main__":
    unittest.main()
