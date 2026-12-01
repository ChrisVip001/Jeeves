set -e
! grep -rnw --include=*.py "calc" .
python3 - <<'PY'
from shop.cart import Cart
from shop.pricing import total_price
from report import summary
c = Cart(); c.add(10.0, 2); c.add(5.5)
assert c.checkout(0.1) == 22.95, c.checkout(0.1)
assert total_price([(1.0, 3)]) == 3.0
assert summary([[(2.0, 2)], [(1.0, 1)]]) == [4.0, 1.0]
PY
