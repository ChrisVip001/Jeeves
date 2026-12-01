set -e
python3 - <<'PY'
from durations import parse_duration as p
ok = {"1h30m": 5400, "45s": 45, "2h": 7200, "1h2m3s": 3723, "90m": 5400, " 10s ": 10, "0s": 0}
for text, want in ok.items():
    assert p(text) == want, (text, p(text), want)
for bad in ["", "10", "5x", "3s2m", "-5s", "1h1h", "h"]:
    try:
        p(bad)
    except ValueError:
        continue
    raise AssertionError(f"{bad!r} should raise ValueError")
PY
