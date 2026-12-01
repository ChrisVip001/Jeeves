set -e
python3 cli.py stats numbers.txt | grep -q "median=5"
python3 -m unittest -q test_stats
python3 - <<'PY'
from stats import median
assert median([3, 1, 2]) == 2
assert median([4, 1, 3, 2]) == 2.5
values = [3, 1, 2]
median(values)
assert values == [3, 1, 2], "median must not reorder its input"
PY
n=$(grep -c "def test" test_stats.py)
test "$n" -ge 3
