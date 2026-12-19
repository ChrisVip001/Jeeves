import unittest

from invoicing.formatting import render_invoice
from invoicing.pricing import build_invoice
from invoicing.rounding import round_half_up_fraction


class InvoicingTests(unittest.TestCase):
    def test_basic_invoice(self):
        inv = build_invoice([{"qty": 2, "unit_cents": 2500}])
        self.assertEqual(inv["subtotal"], 5000)
        self.assertEqual(inv["member_discount"], 0)
        self.assertEqual(inv["coupon_discount"], 0)
        self.assertEqual(inv["tax"], 413)
        self.assertEqual(inv["shipping"], 0)
        self.assertEqual(inv["total"], 5413)

    def test_member_discount_before_coupon(self):
        inv = build_invoice([{"qty": 1, "unit_cents": 1005}], member=True, coupon="SAVE500")
        self.assertEqual(inv["member_discount"], 101)
        self.assertEqual(inv["coupon_discount"], 500)
        self.assertEqual(inv["tax"], 33)
        self.assertEqual(inv["shipping"], 0)
        self.assertEqual(inv["total"], 437)

    def test_shipping_uses_taxable(self):
        inv = build_invoice([{"qty": 1, "unit_cents": 5000}], coupon="SAVE500")
        self.assertEqual(inv["coupon_discount"], 500)
        self.assertEqual(inv["tax"], 371)
        self.assertEqual(inv["shipping"], 499)
        self.assertEqual(inv["total"], 5370)

    def test_round_half_up(self):
        self.assertEqual(round_half_up_fraction(1005 * 10, 100), 101)
        self.assertEqual(round_half_up_fraction(200 * 825, 10000), 17)
        inv = build_invoice([{"qty": 1, "unit_cents": 200}])
        self.assertEqual(inv["tax"], 17)

    def test_validation(self):
        for items in (
            [],
            [{"qty": True, "unit_cents": 10}],
            [{"qty": 1000, "unit_cents": 10}],
            [{"qty": 1, "unit_cents": False}],
            [{"qty": 1, "unit_cents": -1}],
            [{"qty": 1, "unit_cents": 10}, "bad"],
        ):
            with self.assertRaises(ValueError):
                build_invoice(items)
        with self.assertRaises(ValueError):
            build_invoice([{"qty": 1, "unit_cents": 10}], coupon="NOPE")

    def test_render_exact(self):
        inv = build_invoice([{"qty": 1, "unit_cents": 200}])
        expected = (
            "Subtotal: $2.00\n"
            "Member discount: -$0.00\n"
            "Coupon: -$0.00\n"
            "Tax: $0.17\n"
            "Shipping: $4.99\n"
            "Total: $7.16\n"
        )
        self.assertEqual(render_invoice(inv), expected)


if __name__ == "__main__":
    unittest.main()
