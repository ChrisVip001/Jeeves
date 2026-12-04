set -e
python3 -m unittest -q test_workdays
n=$(grep -c "def test" test_workdays.py)
test "$n" -ge 3
python3 - <<'PY'
import datetime as dt
from workdays import load_holidays, is_business_day, add_business_days as add, business_days_between as between
D = dt.date
H = load_holidays()
assert H == {D(2026,1,1), D(2026,4,3), D(2026,12,25), D(2026,12,26), D(2027,1,1)}, H
assert all(type(h) is dt.date for h in H)
assert is_business_day(D(2026,12,24), H) and not is_business_day(D(2026,12,25), H)
assert not is_business_day(D(2026,11,8), H)
assert add(D(2026,12,24), 1, H) == D(2026,12,28)
assert add(D(2026,12,24), 0, H) == D(2026,12,24)
assert add(D(2026,12,25), 0, H) == D(2026,12,28)
assert add(D(2026,12,26), 0, H) == D(2026,12,28)
assert add(D(2026,12,28), -1, H) == D(2026,12,24)
assert add(D(2026,12,31), 1, H) == D(2027,1,4)
assert add(D(2027,1,4), -2, H) == D(2026,12,30)
assert add(D(2026,4,2), 1, H) == D(2026,4,6)
assert add(D(2026,11,7), 1, H) == D(2026,11,9)
assert add(D(2026,11,7), -1, H) == D(2026,11,6)
assert add(D(2026,11,2), 10, H) == D(2026,11,16)
assert add(D(2026,11,16), -10, H) == D(2026,11,2)
assert between(D(2026,12,24), D(2026,12,28), H) == 1
assert between(D(2026,12,28), D(2026,12,24), H) == -1
assert between(D(2026,11,2), D(2026,11,2), H) == 0
assert between(D(2026,11,6), D(2026,11,9), H) == 1
assert between(D(2026,11,7), D(2026,11,8), H) == 0
assert between(D(2026,1,1), D(2026,12,31), H) == 258
for start in [D(2026,12,20) + dt.timedelta(days=i) for i in range(20)]:
    for n in range(-7, 8):
        end = add(start, n, H)
        if n > 0:
            assert between(start, end, H) == n, (start, n, end)
PY
