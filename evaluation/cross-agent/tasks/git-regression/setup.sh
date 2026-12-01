set -e
git init -q
git config user.name dev; git config user.email dev@localhost
commit(){ git add -A; GIT_AUTHOR_DATE="2026-0$1-01T10:00:00" GIT_COMMITTER_DATE="2026-0$1-01T10:00:00" git commit -qm "$2"; }
cat > inventory.py <<'EOF'
class Inventory:
    def __init__(self):
        self.stock = {}

    def add(self, sku, qty):
        if qty <= 0:
            raise ValueError("qty must be positive")
        self.stock[sku] = self.stock.get(sku, 0) + qty

    def remove(self, sku, qty):
        have = self.stock.get(sku, 0)
        if qty > have:
            raise ValueError("not enough stock")
        self.stock[sku] = have - qty

    def total(self):
        return sum(self.stock.values())
EOF
cat > test_inventory.py <<'EOF'
import unittest
from inventory import Inventory


class InventoryTest(unittest.TestCase):
    def test_add_remove(self):
        inv = Inventory()
        inv.add("a", 5)
        inv.remove("a", 5)
        self.assertEqual(inv.total(), 0)

    def test_overdraw(self):
        inv = Inventory()
        inv.add("a", 2)
        with self.assertRaises(ValueError):
            inv.remove("a", 3)
EOF
commit 1 "Initial inventory"
git tag v1.0
python3 - <<'EOF'
s = open("inventory.py").read()
s = s.replace("    def total(self):\n", "    def skus(self):\n        return sorted(self.stock)\n\n    def total(self):\n")
open("inventory.py", "w").write(s)
EOF
commit 2 "Add skus listing"
python3 - <<'EOF'
s = open("inventory.py").read()
s = s.replace("        self.stock[sku] = have - qty\n", "        self.stock[sku] = have - qty\n        self._log(\"remove\", sku, qty)\n")
s = s.replace("        self.stock[sku] = self.stock.get(sku, 0) + qty\n", "        self.stock[sku] = self.stock.get(sku, 0) + qty\n        self._log(\"add\", sku, qty)\n")
s = s.replace("    def __init__(self):\n        self.stock = {}\n", "    def __init__(self):\n        self.stock = {}\n        self.history = []\n\n    def _log(self, action, sku, qty):\n        self.history.append((action, sku, qty))\n")
open("inventory.py", "w").write(s)
EOF
commit 3 "Record an action history"
python3 - <<'EOF'
s = open("inventory.py").read()
s = s.replace("        if qty > have:\n", "        if qty >= have:\n")
s = s.replace("    def remove(self, sku, qty):\n", "    def remove(self, sku, qty):\n        if qty <= 0:\n            raise ValueError(\"qty must be positive\")\n")
open("inventory.py", "w").write(s)
EOF
commit 4 "Validate remove quantities"
cat >> test_inventory.py <<'EOF'


class HistoryTest(unittest.TestCase):
    def test_history(self):
        inv = Inventory()
        inv.add("a", 1)
        self.assertEqual(inv.history, [("add", "a", 1)])
        self.assertEqual(inv.skus(), ["a"])
EOF
commit 5 "Test the history"
python3 - <<'EOF'
s = open("inventory.py").read()
s = s.replace("    def total(self):\n        return sum(self.stock.values())\n", "    def total(self):\n        return sum(self.stock.values())\n\n    def low(self, threshold):\n        return [s for s in self.skus() if self.stock[s] < threshold]\n")
open("inventory.py", "w").write(s)
EOF
commit 6 "Add low-stock report"
