import time


class KVStore:
    def __init__(self, now=None):
        self._now = now or time.time
        self._data = {}

    def put(self, key, value):
        if not isinstance(key, str) or not key:
            raise ValueError("key must be a non-empty string")
        self._data[key] = value

    def get(self, key, default=None):
        return self._data.get(key, default)

    def delete(self, key):
        return self._data.pop(key, None)

    def keys(self):
        return sorted(self._data)
