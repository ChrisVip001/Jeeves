set -e
test -f report.py
rm -f summary.json
python3 report.py
python3 - <<'PY'
import csv, json
want = {}
for r in csv.DictReader(open("sales.csv")):
    want[r["region"]] = want.get(r["region"], 0) + int(r["quantity"]) * float(r["unit_price"])
want = {k: round(v, 2) for k, v in want.items()}
got = json.load(open("summary.json"))
assert set(got) == set(want), (got, want)
for k in want:
    assert abs(float(got[k]) - want[k]) < 0.01, (k, got[k], want[k])
PY
