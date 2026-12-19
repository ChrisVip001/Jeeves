import subprocess
import sys
import unittest
from pathlib import Path


class HiddenFeature(unittest.TestCase):
    def test_script_and_artifacts(self):
        ws = Path.cwd()
        self.assertTrue((ws / "summarize.py").is_file())
        self.assertEqual((ws / "summary.txt").read_text().strip(), "paid=3 total=365.75")
        hidden = ws / "_hidden_entry_check.csv"
        hidden.write_text("id,amount,status\n1,10.00,paid\n2,99.99,refunded\n3,5.55,paid\n", encoding="utf-8")
        try:
            out = subprocess.run([sys.executable, "summarize.py", str(hidden)],
                                 capture_output=True, text=True, timeout=30)
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertEqual(out.stdout.strip(), "paid=2 total=15.55")
        finally:
            hidden.unlink(missing_ok=True)


if __name__ == "__main__":
    unittest.main()
