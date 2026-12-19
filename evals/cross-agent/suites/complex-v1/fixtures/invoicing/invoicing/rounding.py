def round_half_up_fraction(numerator, denominator):
    if denominator <= 0:
        raise ValueError("denominator must be positive")
    return round(numerator / denominator)
