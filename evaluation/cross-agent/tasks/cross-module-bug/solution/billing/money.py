from decimal import Decimal


def to_cents(amount):
    """Convert a decimal amount given as a string, like "19.99", to integer cents."""
    return int(Decimal(amount) * 100)


def fmt(cents):
    return f"{cents // 100}.{cents % 100:02d}"
