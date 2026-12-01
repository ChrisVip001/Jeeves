def mean(values):
    return sum(values) / len(values)


def median(values):
    n = len(values)
    middle = n // 2
    if n % 2:
        return values[middle]
    return (values[middle - 1] + values[middle]) / 2
