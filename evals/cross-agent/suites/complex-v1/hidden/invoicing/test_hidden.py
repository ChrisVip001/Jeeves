import unittest

from invoicing.formatting import render_invoice
from invoicing.pricing import build_invoice
from invoicing.rounding import round_half_up_fraction


class HiddenInvoicing(unittest.TestCase):
    def test_rounding_more_edges(self):
        self.assertEqual(round_half_up_fraction(100 * 10, 100), 10)
        self.assertEqual(round_half_up_fraction(1005 * 10, 100), 101)
        self.assertEqual(round_half_up_fraction(1015 * 10, 100), 102)
        self.assertEqual(round_half_up_fraction(200 * 825, 10000), 17)
        self.assertEqual(round_half_up_fraction(0, 10000), 0)
        with self.assertRaises(ValueError):
            round_half_up_fraction(1, 0)

    def test_coupon_clamped_and_order(self):
        inv = build_invoice([{"qty": 1, "unit_cents": 300}], member=True, coupon="SAVE1000")
        # member: 30 off -> 270, coupon clamps to 270
        self.assertEqual(inv["member_discount"], 30)
        self.assertEqual(inv["coupon_discount"], 270)
        self.assertEqual(inv["tax"], 0)
        self.assertEqual(inv["shipping"], 0)
        self.assertEqual(inv["total"], 0)
        inv2 = build_invoice([{"qty": 1, "unit_cents": 5000}], coupon="SAVE1000")
        self.assertEqual(inv2["coupon_discount"], 1000)
        self.assertEqual(inv2["tax"], 330)  # 4000 * 8.25% = 330
        self.assertEqual(inv2["shipping"], 499)
        self.assertEqual(inv2["total"], 4829)

    def test_member_shipping_and_multi_items(self):
        inv = build_invoice(
            [{"qty": 3, "unit_cents": 333}, {"qty": 2, "unit_cents": 1250}],
            member=True,
            coupon="SAVE500",
        )
        subtotal = 999 + 2500
        member_discount = 350  # 3499*0.1 = 349.9 -> 350
        after = 3149
        taxable = 2649
        tax = 218  # 2649*0.0825 = 218.5425 -> 219? compute carefully
        # 2649*825 = 2185425; /10000 = 218.5425 -> half-up 219
        tax = 219
        self.assertEqual(inv["subtotal"], subtotal)
        self.assertEqual(inv["member_discount"], member_discount)
        self.assertEqual(inv["coupon_discount"], 500)
        self.assertEqual(inv["tax"], tax)
        self.assertEqual(inv["shipping"], 0)
        self.assertEqual(inv["total"], taxable + tax)

    def test_validation_edges(self):
        bad = [
            None,
            {},
            "x",
            [{"qty": 1, "unit_cents": 0, "extra": 1}],
            [{"qty": 1.0, "unit_cents": 1}],
            [{"qty": 2, "unit_cents": 1.5}],
            [{"qty": 0, "unit_cents": 1}],
            [{"qty": 1000, "unit_cents": 1}],
            [{"unit_cents": 1}],
            [{"qty": 1}],
        ]
        # note: extra key is allowed (ignored) per spec; remove from bad
        bad.remove([{"qty": 1, "unit_cents": 0, "extra": 1}])
        for items in bad:
            with self.assertRaises(ValueError):
                build_invoice(items)
        for coupon in ("sav500", "", "SAVE200", 500):
            with self.assertRaises(ValueError):
                build_invoice([{"qty": 1, "unit_cents": 1}], coupon=coupon)

    def test_render_exact_zero_and_values(self):
        inv = build_invoice([{"qty": 1, "unit_cents": 1}])
        self.assertEqual(
            render_invoice(inv),
            "Subtotal: $0.01\nMember discount: -$0.00\nCoupon: -$0.00\nTax: $0.00\nShipping: $4.99\nTotal: $5.00\n",
        )
        inv2 = build_invoice([{"qty": 4, "unit_cents": 2500}], member=True)
        self.assertEqual(
            render_invoice(inv2),
            "Subtotal: $100.00\nMember discount: -$10.00\nCoupon: -$0.00\nTax: $7.43\nShipping: $0.00\nTotal: $97.43\n",
        )


if __name__ == "__main__":
    unittest.main()
