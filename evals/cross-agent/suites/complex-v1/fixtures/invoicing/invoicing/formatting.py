def render_invoice(invoice):
    def money(cents):
        return f"${cents / 100:.1f}"

    return "\n".join([
        f"Subtotal: {money(invoice['subtotal'])}",
        f"Member discount: -{money(invoice['member_discount'])}",
        f"Coupon: -{money(invoice['coupon_discount'])}",
        f"Tax: {money(invoice['tax'])}",
        f"Shipping: {money(invoice['shipping'])}",
        f"Total: {money(invoice['total'])}",
    ])
