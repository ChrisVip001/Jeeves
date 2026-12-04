import datetime as dt


def load_holidays(path="holidays.txt"):
    """Return the set of datetime.date holidays listed in `path` (format: see the file)."""
    raise NotImplementedError


def is_business_day(day, holidays):
    """A business day is Monday to Friday and not in `holidays`."""
    raise NotImplementedError


def add_business_days(start, n, holidays):
    """Return the date `n` business days after `start` (before it when n < 0).

    `start` itself does not count, and need not be a business day. n == 0 returns `start` if it
    is a business day, otherwise the next business day.
    """
    raise NotImplementedError


def business_days_between(a, b, holidays):
    """Number of business days d with a < d <= b. Negative (with the same magnitude rule
    applied to b < d <= a) when b is before a; 0 when a == b."""
    raise NotImplementedError
