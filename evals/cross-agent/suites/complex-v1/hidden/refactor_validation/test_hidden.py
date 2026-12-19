import ast
import unittest
from pathlib import Path

from inventory import orders, reservations
from inventory.validation import validate_price, validate_qty, validate_sku


class HiddenValidation(unittest.TestCase):
    def test_exact_messages_and_types(self):
        for bad in ["ab-1234", "A1-1234", "AB-12345", "AB_1234", "", None, 12, True]:
            with self.assertRaises(ValueError) as cm:
                validate_sku(bad)
            self.assertEqual(str(cm.exception), f"invalid sku: {bad!r}")
        for bad in [0, 1000, -5, 2.0, "2", None, True, False]:
            with self.assertRaises(ValueError) as cm:
                validate_qty(bad)
            self.assertEqual(str(cm.exception), f"invalid quantity: {bad!r}")
        for bad in [-1, 1.0, "5", None, True, False]:
            with self.assertRaises(ValueError) as cm:
                validate_price(bad)
            self.assertEqual(str(cm.exception), f"invalid price: {bad!r}")

    def test_refactor_uses_shared_module(self):
        root = Path("inventory")
        vtree = ast.parse((root / "validation.py").read_text())
        vfuncs = {n.name for n in ast.walk(vtree) if isinstance(n, ast.FunctionDef)}
        self.assertTrue({"validate_sku", "validate_qty", "validate_price"} <= vfuncs)
        for fname in ("reservations.py", "orders.py"):
            src = (root / fname).read_text()
            tree = ast.parse(src)
            raised = {
                node.value
                for raise_stmt in ast.walk(tree)
                if isinstance(raise_stmt, ast.Raise) and raise_stmt.exc is not None
                for node in ast.walk(raise_stmt.exc)
                if isinstance(node, ast.Constant) and isinstance(node.value, str)
            }
            for msg in ("invalid sku", "invalid quantity", "invalid price", "insufficient stock"):
                self.assertFalse(
                    any(msg in text for text in raised),
                    f"{fname} still raises its own validation messages: {msg}",
                )
            self.assertNotIn("re.compile", src, f"{fname} still re-implements validation")
            alias = {}
            calls, attrs = set(), set()
            for n in ast.walk(tree):
                if isinstance(n, ast.ImportFrom) and (n.module or "").split(".")[-1] == "validation":
                    for a in n.names:
                        alias[a.asname or a.name] = a.name
                if isinstance(n, ast.ImportFrom) and any(a.name == "validation" for a in n.names):
                    for a in n.names:
                        if a.name == "validation":
                            alias[a.asname or "validation"] = "validation"
                if isinstance(n, ast.Attribute):
                    attrs.add(n.attr)
                if isinstance(n, ast.Call):
                    if isinstance(n.func, ast.Name):
                        calls.add(alias.get(n.func.id, n.func.id))
                    elif isinstance(n.func, ast.Attribute):
                        calls.add(n.func.attr)
                if isinstance(n, ast.Import):
                    for a in n.names:
                        if a.name.split(".")[-1] == "validation":
                            alias[a.asname or a.name] = "validation"
            used_helpers = (set(alias.values()) & vfuncs) | (attrs & vfuncs) | (calls & vfuncs)
            self.assertTrue(used_helpers, f"{fname} must call shared validation helpers from validation.py")
            self.assertTrue(calls & vfuncs, f"{fname} must actually call a validation.py helper")

    def test_reserve_and_order_edges(self):
        stock = {"AB-1234": 999}
        out = reservations.reserve(stock, "AB-1234", 999)
        self.assertEqual(out, {"AB-1234": 0})
        self.assertEqual(stock, {"AB-1234": 999})
        for bad in ({"AB-1234": -1}, {"AB-1234": 0}):
            with self.assertRaises(ValueError):
                reservations.reserve(bad, "AB-1234", 1)
        # duplicate lines accumulate consumption
        stock2 = {"AB-1234": 5}
        lines = [
            {"sku": "AB-1234", "qty": 2, "price_cents": 15},
            {"sku": "AB-1234", "qty": 2, "price_cents": 20},
        ]
        result, total = orders.place_order(stock2, lines)
        self.assertEqual(result, {"AB-1234": 1})
        self.assertEqual(total, 70)
        self.assertEqual(stock2, {"AB-1234": 5})
        for bad_lines in (
            [{"sku": "AB-1234", "qty": 1, "price_cents": True}],
            [{"sku": "AB-1234", "qty": 1, "price_cents": -1}],
            [{"sku": "AB-1234", "qty": 1000, "price_cents": 1}],
            [{"sku": "AB-1234", "qty": 1.0, "price_cents": 1}],
        ):
            with self.assertRaises(ValueError):
                orders.place_order({"AB-1234": 2000}, bad_lines)
        with self.assertRaises(TypeError):
            orders.place_order({"AB-1234": 2}, ["bad-line"])
        # stock failure on second line is atomic
        with self.assertRaises(ValueError):
            orders.place_order({"AB-1234": 3}, [
                {"sku": "AB-1234", "qty": 2, "price_cents": 10},
                {"sku": "AB-1234", "qty": 2, "price_cents": 10},
            ])


if __name__ == "__main__":
    unittest.main()
