import time


class TTLCache:
    """A least-recently-used cache whose entries also expire.

    TTLCache(capacity, ttl, clock=time.monotonic)
        capacity: maximum number of live entries; must be an int >= 1, otherwise ValueError.
        ttl: seconds an entry stays live after it was last *set*; must be > 0, otherwise
            ValueError. Reading an entry does not extend its life.
        clock: zero-argument callable returning the current time in seconds.

    An entry set at time t is expired at any time >= t + ttl. Every operation below that
    finds an expired entry (get, set, delete, __len__, __contains__ and keys) removes it.

    get(key, default=None)
        Return the value if the key is live and mark it most recently used (a hit).
        Otherwise return `default` (a miss); an expired entry is removed.
    set(key, value)
        Insert or replace. Replacing resets the entry's expiry and marks it most recently
        used. Inserting a new key while at capacity first removes every expired entry;
        if the cache is still full, the least recently used entry is evicted.
    delete(key) -> bool
        Remove the key. True if a live entry was removed, False otherwise (an expired
        entry is still removed, but counts as an expiration and returns False).
    __len__()
        Number of live entries.
    __contains__(key)
        Whether the key is live. Does not change recency and is neither a hit nor a miss.
    keys()
        List of live keys from least to most recently used.
    stats()
        dict with "hits", "misses", "evictions" and "expirations". `evictions` counts only
        least-recently-used evictions. `expirations` counts expired entries removed, each
        exactly once, no matter which operation noticed it.
    """

    def __init__(self, capacity, ttl, clock=time.monotonic):
        raise NotImplementedError
