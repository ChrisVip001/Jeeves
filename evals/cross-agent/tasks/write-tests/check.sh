set -e
python3 -m unittest -q test_slugify
n=$(grep -c "def test" test_slugify.py)
test "$n" -ge 4
cp slugify.py /tmp/slug_orig_$$.py
python3 - <<'PY'
src = open("slugify.py").read()
open("slugify.py", "w").write(src.replace('.strip("-")', ""))
PY
if python3 -m unittest -q test_slugify >/dev/null 2>&1; then
  cp /tmp/slug_orig_$$.py slugify.py
  echo "tests did not notice a broken strip" >&2
  exit 1
fi
cp /tmp/slug_orig_$$.py slugify.py
