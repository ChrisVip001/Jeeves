from .parsing import parse_items
from .rounding import round_half_up_fraction

COUPONS = {"SAVE500": 500, "SAVE1000": 1000}


def build_invoice(raw_items, *, member=False, coupon=None):
    items = parse_items(raw_items)
    subtotal = sum(item["line_total"] for item in items)
    after = subtotal
    coupon_discount = 0
    if coupon is not None:
        if coupon not in COUPONS:
            raise ValueError("unknown coupon")
        coupon_discount = min(COUPONS[coupon], after)
        after -= coupon_discount
    member_discount = 0
    if member:
        member_discount = round_half_up_fraction(after * 10, 100)
        after -= member_discount
    tax = round_half_up_fraction(after * 825, 10000)
    shipping = 0 if (member or subtotal >= 5000) else 499
    total = after + tax + shipping
    return {
        "subtotal": subtotal,
        "member_discount": member_discount,
        "coupon_discount": coupon_discount,
        "tax": tax,
        "shipping": shipping,
        "total": total,
        "items": items,
    }
