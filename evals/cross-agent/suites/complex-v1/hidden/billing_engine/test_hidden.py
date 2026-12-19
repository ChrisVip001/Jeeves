import unittest

from billing.engine import apply_events


class HiddenEngine(unittest.TestCase):
    def test_partial_refunds_and_negative_balance(self):
        out = apply_events([
            {"type": "charge", "id": "c1", "amount": 1000},
            {"type": "charge", "id": "c2", "amount": 500},
            {"type": "refund", "id": "r1", "charge_id": "c1", "amount": 600},
            {"type": "refund", "id": "r2", "charge_id": "c1", "amount": 400},
            {"type": "payment", "id": "p1", "amount": 2000},
        ])
        self.assertEqual(out["charges"]["c1"], {"amount": 1000, "refunded": 1000})
        self.assertEqual(out["balance"], -1500)
        with self.assertRaises(ValueError):
            apply_events([
                {"type": "charge", "id": "c1", "amount": 1000},
                {"type": "refund", "id": "r1", "charge_id": "c1", "amount": 600},
                {"type": "refund", "id": "r2", "charge_id": "c1", "amount": 401},
            ])

    def test_duplicate_identical_and_conflicts(self):
        ev = {"type": "charge", "id": "c1", "amount": 900}
        out = apply_events([ev, dict(ev), {"type": "payment", "id": "p1", "amount": 100},
                            {"type": "payment", "id": "p1", "amount": 100}])
        self.assertEqual(out["charges"], {"c1": {"amount": 900, "refunded": 0}})
        self.assertEqual(out["payments"], {"p1": 100})
        self.assertEqual(out["balance"], 800)
        self.assertEqual(out["ignored"], ["c1", "p1"])
        for conflict in (
            {"type": "charge", "id": "c1", "amount": 901},
            {"type": "payment", "id": "c1", "amount": 900},
            {"type": "refund", "id": "c1", "charge_id": "c1", "amount": 1},
        ):
            with self.assertRaises(ValueError):
                apply_events([ev, conflict])

    def test_validation_edges(self):
        cases = [
            ["not-a-dict"],
            [{"type": "charge", "id": "", "amount": 10}],
            [{"type": "charge", "id": 5, "amount": 10}],
            [{"type": "charge", "id": "c", "amount": 0}],
            [{"type": "charge", "id": "c", "amount": -1}],
            [{"type": "charge", "id": "c", "amount": False}],
            [{"type": "charge", "id": "c", "amount": 1.5}],
            [{"type": "payment", "id": "p", "amount": True}],
            [{"type": "refund", "id": "r", "charge_id": "nope", "amount": 1}],
            [{"type": "charge", "id": "c", "amount": 10},
             {"type": "refund", "id": "r", "charge_id": "", "amount": 1}],
        ]
        for events in cases:
            with self.assertRaises(ValueError):
                apply_events(events)

    def test_duplicate_dict_key_order_is_identical(self):
        ev1 = {"type": "payment", "id": "p1", "amount": 50}
        ev2 = {"amount": 50, "id": "p1", "type": "payment"}
        out = apply_events([ev1, ev2])
        self.assertEqual(out["payments"], {"p1": 50})
        self.assertEqual(out["ignored"], ["p1"])

    def test_empty_input(self):
        self.assertEqual(apply_events([]), {"charges": {}, "payments": {}, "balance": 0, "ignored": []})


if __name__ == "__main__":
    unittest.main()
