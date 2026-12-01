import time
from collections import OrderedDict


class TTLCache:
    def __init__(self, capacity, ttl, clock=time.monotonic):
        if not isinstance(capacity, int) or isinstance(capacity, bool) or capacity < 1:
            raise ValueError("capacity must be an int >= 1")
        if not ttl > 0:
            raise ValueError("ttl must be > 0")
        self.capacity, self.ttl, self.clock = capacity, ttl, clock
        self.data = OrderedDict()
        self.counts = {"hits": 0, "misses": 0, "evictions": 0, "expirations": 0}

    def _expired(self, key):
        return self.clock() >= self.data[key][1]

    def _drop_if_expired(self, key):
        if key in self.data and self._expired(key):
            del self.data[key]
            self.counts["expirations"] += 1
            return True
        return False

    def _purge(self):
        for key in [k for k in self.data if self._expired(k)]:
            del self.data[key]
            self.counts["expirations"] += 1

    def get(self, key, default=None):
        self._drop_if_expired(key)
        if key in self.data:
            self.data.move_to_end(key)
            self.counts["hits"] += 1
            return self.data[key][0]
        self.counts["misses"] += 1
        return default

    def set(self, key, value):
        self._drop_if_expired(key)
        if key not in self.data and len(self.data) >= self.capacity:
            self._purge()
            if len(self.data) >= self.capacity:
                self.data.popitem(last=False)
                self.counts["evictions"] += 1
        self.data[key] = (value, self.clock() + self.ttl)
        self.data.move_to_end(key)

    def delete(self, key):
        if self._drop_if_expired(key):
            return False
        if key in self.data:
            del self.data[key]
            return True
        return False

    def __len__(self):
        self._purge()
        return len(self.data)

    def __contains__(self, key):
        self._drop_if_expired(key)
        return key in self.data

    def keys(self):
        self._purge()
        return list(self.data)

    def stats(self):
        return dict(self.counts)
