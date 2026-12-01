set -e
python3 - <<'PY'
import collections
c = collections.Counter()
for line in open("access.log"):
    parts = line.split()
    if parts[8].startswith("5"):
        c[parts[0]] += 1
want = [f"{ip} {n}" for ip, n in sorted(c.items(), key=lambda kv: (-kv[1], kv[0]))[:5]]
got = [l.strip() for l in open("top_errors.txt") if l.strip()]
assert got == want, (got, want)
PY
