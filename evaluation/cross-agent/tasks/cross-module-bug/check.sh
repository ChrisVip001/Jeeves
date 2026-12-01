set -e
python3 -m unittest discover -q -s tests -t .
n=$(grep -rhc "def test" tests | paste -sd+ - | bc)
test "$n" -ge 4 || { echo "expected new regression tests, found $n test methods" >&2; exit 1; }
python3 - <<'PY'
from billing.invoice import Invoice
from billing.money import to_cents
for s, c in {"19.99": 1999, "0.29": 29, "1.15": 115, "4.35": 435, "1000000.07": 100000007, "0.57": 57}.items():
    assert to_cents(s) == c, (s, to_cents(s), c)

inv = Invoice(); inv.add("lamp", "50.00", 2)
first, second, third = inv.total(), inv.total(), inv.total()
assert first == second == third == "120.00", (first, second, third)

inv = Invoice()
for name in "abc":
    inv.add(name, "0.01", 1, "reduced")
assert inv.total() == "0.03", ("round once at the end", inv.total())

inv = Invoice(); inv.add("x", "0.10", 1, "reduced")
assert inv.total() == "0.11", ("half-up: 10.5 cents -> 11", inv.total())

inv = Invoice(); inv.add("x", "19.99", 3); inv.add("y", "0.29", 7, "reduced"); inv.add("z", "4.35", 1, "zero")
assert inv.total() == "78.45", inv.total()
assert inv.total() == "78.45", "stable on repeat"

inv = Invoice(); inv.add("x", "33.33", 3, "standard")
assert inv.total() == "119.99", inv.total()
PY
