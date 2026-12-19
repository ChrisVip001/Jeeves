def apply_discount(price, percent):
    """Apply a percentage discount and round to 2 decimals."""
    if percent < 0 or percent > 100:
        raise ValueError("percent must be between 0 and 100")
    discount = price * percent
    return round(price - discount, 2)
