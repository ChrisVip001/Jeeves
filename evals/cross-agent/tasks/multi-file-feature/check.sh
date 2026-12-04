set -e
want="[ ] 1: buy milk
[x] 2: call mum
[ ] 3: write report"
test "$(python3 todo.py list)" = "$want"
python3 todo.py list --format json > out.json
python3 - <<'PY'
import json
got = json.load(open("out.json"))
assert got == [
    {"id": 1, "title": "buy milk", "done": False},
    {"id": 2, "title": "call mum", "done": True},
    {"id": 3, "title": "write report", "done": False},
], got
PY
grep -q -- "--format" README.md
