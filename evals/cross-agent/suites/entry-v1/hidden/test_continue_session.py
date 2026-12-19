import unittest
from pathlib import Path


class HiddenContinue(unittest.TestCase):
    def test_final_notes(self):
        lines = [ln.strip() for ln in Path("notes.txt").read_text().strip().splitlines()]
        self.assertEqual(lines, ["project: atlas", "token=SESSION-4821", "verified=SESSION-4821"])


if __name__ == "__main__":
    unittest.main()
