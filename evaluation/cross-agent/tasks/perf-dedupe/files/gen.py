import random


def generate(n, users=2000, seed=1):
    rng = random.Random(seed)
    out = []
    for _ in range(n):
        start = rng.randint(0, 10_000_000)
        out.append((f"u{rng.randint(1, users)}", start, start + rng.randint(0, 5000)))
    return out
