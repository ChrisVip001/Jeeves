import unittest

from billing.engine import apply_events


class EngineTests(unittest.TestCase):
    def test_basic_flow(self):
        out = apply_events([
            {"type": "charge", "id": "c1", "amount": 1000},
            {"type": "payment", "id": "p1", "amount": 400},
            {"type": "refund", "id": "r1", "charge_id": "c1", "amount": 250},
        ])
        self.assertEqual(out["charges"], {"c1": {"amount": 1000, "refunded": 250}})
        self.assertEqual(out["payments"], {"p1": 400})
        self.assertEqual(out["balance"], 350)
        self.assertEqual(out["ignored"], [])

    def test_duplicate_payment_ignored(self):
        ev = {"type": "payment", "id": "p1", "amount": 500}
        out = apply_events([ev, dict(ev)])
        self.assertEqual(out["payments"], {"p1": 500})
        self.assertEqual(out["balance"], -500)
        self.assertEqual(out["ignored"], ["p1"])

    def test_refund_cannot_exceed_charge(self):
        with self.assertRaises(ValueError):
            apply_events([
                {"type": "charge", "id": "c1", "amount": 300},
                {"type": "refund", "id": "r1", "charge_id": "c1", "amount": 301},
            ])

    def test_bool_amount_rejected(self):
        with self.assertRaises(ValueError):
            apply_events([{"type": "charge", "id": "c1", "amount": True}])

    def test_conflicting_duplicate_rejected(self):
        with self.assertRaises(ValueError):
            apply_events([
                {"type": "charge", "id": "c1", "amount": 100},
                {"type": "charge", "id": "c1", "amount": 200},
            ])

    def test_unknown_type_rejected(self):
        with self.assertRaises(ValueError):
            apply_events([{"type": "discount", "id": "d1"}])


if __name__ == "__main__":
    unittest.main()
