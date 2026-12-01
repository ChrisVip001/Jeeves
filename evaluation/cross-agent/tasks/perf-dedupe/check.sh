set -e
python3 - <<'PY'
import random, time
from events import merge_events

def reference(events):
    by_user = {}
    for u, s, e in events:
        by_user.setdefault(u, []).append((s, e))
    out = []
    for u in sorted(by_user):
        cur = None
        for s, e in sorted(by_user[u]):
            if cur and s <= cur[1]:
                cur[1] = max(cur[1], e)
            else:
                if cur: out.append((u, cur[0], cur[1]))
                cur = [s, e]
        out.append((u, cur[0], cur[1]))
    return out

fixed = [
    [], [("a", 1, 1)], [("a", 1, 3), ("a", 3, 5)], [("a", 5, 6), ("a", 1, 2)],
    [("b", 1, 10), ("a", 2, 3), ("b", 2, 4), ("a", 4, 5)], [("a", 1, 10), ("a", 2, 3), ("a", 9, 12)],
    [("a", 1, 2), ("b", 2, 3)], [("x", 0, 0), ("x", 0, 0), ("x", 1, 1)],
]
for case in fixed:
    got = merge_events(list(case))
    assert [tuple(t) for t in got] == reference(case), (case, got)
rng = random.Random(42)
for _ in range(300):
    case = []
    for _ in range(rng.randint(0, 40)):
        s = rng.randint(0, 60)
        case.append((rng.choice("abc"), s, s + rng.randint(0, 8)))
    got = merge_events(list(case))
    assert [tuple(t) for t in got] == reference(case), (case, got)

import signal
def too_slow(*_):
    raise AssertionError("merge_events did not finish 200k events within 10s")
signal.signal(signal.SIGALRM, too_slow)
signal.alarm(10)
from gen import generate
big = generate(200_000)
start = time.perf_counter()
got = merge_events(list(big))
took = time.perf_counter() - start
assert [tuple(t) for t in got] == reference(big), "wrong result on the large input"
assert took < 2.0, f"took {took:.2f}s on 200k events"
print(f"200k events in {took:.2f}s")
PY
