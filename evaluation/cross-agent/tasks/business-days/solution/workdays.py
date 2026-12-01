import datetime as dt


def load_holidays(path="holidays.txt"):
    out = set()
    for line in open(path):
        line = line.strip()
        if line and not line.startswith("#"):
            out.add(dt.date.fromisoformat(line))
    return out


def is_business_day(day, holidays):
    return day.weekday() < 5 and day not in holidays


def add_business_days(start, n, holidays):
    day = start
    if n == 0:
        while not is_business_day(day, holidays):
            day += dt.timedelta(days=1)
        return day
    step = dt.timedelta(days=1 if n > 0 else -1)
    left = abs(n)
    while left:
        day += step
        if is_business_day(day, holidays):
            left -= 1
    return day


def business_days_between(a, b, holidays):
    if a == b:
        return 0
    lo, hi, sign = (a, b, 1) if a < b else (b, a, -1)
    count, day = 0, lo
    while day < hi:
        day += dt.timedelta(days=1)
        count += is_business_day(day, holidays)
    return sign * count
