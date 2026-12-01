set -e
python3 -m unittest -q test_cache
python3 - <<'PY'
from cache import TTLCache

class Clock:
    def __init__(self): self.now = 0.0
    def __call__(self): return self.now

for bad in [(0, 1), (-1, 1), (2, 0), (2, -5), (1.5, 1)]:
    try:
        TTLCache(*bad)
    except ValueError:
        continue
    raise AssertionError(f"TTLCache{bad} should raise ValueError")

t = Clock(); c = TTLCache(3, 10, t)
c.set("a", 1); t.now = 5; c.get("a"); t.now = 9.999
assert c.get("a") == 1, "reading must not extend life, but entry is still live before ttl"
t.now = 10
assert c.get("a") is None, "expired exactly at t + ttl"
assert c.stats() == {"hits": 2, "misses": 1, "evictions": 0, "expirations": 1}, c.stats()

t = Clock(); c = TTLCache(2, 10, t)
c.set("a", 1); t.now = 8; c.set("a", 2); t.now = 15
assert c.get("a") == 2, "replacing resets expiry"

t = Clock(); c = TTLCache(2, 100, t)
c.set("a", 1); c.set("b", 2)
assert "a" in c
c.set("c", 3)
assert c.keys() == ["b", "c"], ("contains must not refresh recency", c.keys())
assert c.stats()["hits"] == 0 and c.stats()["misses"] == 0, c.stats()
assert c.stats()["evictions"] == 1

t = Clock(); c = TTLCache(2, 10, t)
c.set("a", 1); t.now = 1; c.set("b", 2); c.get("a"); t.now = 10.5
c.set("c", 3)
assert c.keys() == ["b", "c"], ("expired entries purged before LRU eviction", c.keys())
assert c.stats()["evictions"] == 0 and c.stats()["expirations"] == 1, c.stats()

t = Clock(); c = TTLCache(3, 10, t)
c.set("a", 1); c.set("b", 2); c.set("c", 3); c.set("a", 9)
assert c.keys() == ["b", "c", "a"] and c.stats()["evictions"] == 0, (c.keys(), c.stats())

t = Clock(); c = TTLCache(3, 10, t)
c.set("a", 1); c.set("b", 2)
assert c.delete("a") is True and c.delete("a") is False
t.now = 20
assert c.delete("b") is False
assert c.stats()["expirations"] == 1, c.stats()

t = Clock(); c = TTLCache(5, 10, t)
for i, k in enumerate("abcde"):
    t.now = i
    c.set(k, i)
t.now = 12
assert len(c) == 2 and c.keys() == ["d", "e"], (len(c), c.keys())
"a" in c; c.get("b"); len(c); c.keys()
s = c.stats()
assert s["expirations"] == 3 and s["misses"] == 1, s

t = Clock(); c = TTLCache(1, 10, t)
c.set("x", None)
assert c.get("x", "dflt") is None, "a stored None is a hit, not the default"
assert c.stats()["hits"] == 1
PY
