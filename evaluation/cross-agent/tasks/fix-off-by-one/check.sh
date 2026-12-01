set -e
grep -q "page(list(range(10)), 4, 3), \[9\]" test_pagination.py
python3 -m unittest -q test_pagination
