set -e
want=$(git rev-list -n1 --grep="Validate remove quantities" HEAD --all)
got=$(tr -d '[:space:]' < REGRESSION.txt)
test "$got" = "$want" || { echo "REGRESSION.txt has '$got', want $want" >&2; exit 1; }
python3 -m unittest -q test_inventory
python3 - <<'PY'
from inventory import Inventory
inv = Inventory()
inv.add("a", 3); inv.add("b", 1)
inv.remove("a", 3)
assert inv.total() == 1
assert inv.skus() == ["a", "b"]
assert inv.low(2) == ["a", "b"]
assert ("remove", "a", 3) in inv.history
for bad in (0, -1):
    try:
        inv.remove("b", bad)
    except ValueError:
        continue
    raise AssertionError("remove must still reject non-positive quantities")
PY
