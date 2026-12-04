def merge_events(events):
    """Merge overlapping or touching events per user.

    `events` is a list of (user, start, end) tuples with start <= end (ints). Two events of the
    same user are merged when their intervals overlap or touch (one's end equals the other's
    start). Returns a list of (user, start, end) sorted by user, then start.
    """
    merged = []
    for user, start, end in events:
        merged.append([user, start, end])
        changed = True
        while changed:
            changed = False
            for i in range(len(merged)):
                for j in range(len(merged)):
                    if i == j:
                        continue
                    a, b = merged[i], merged[j]
                    if a[0] == b[0] and a[1] <= b[2] and b[1] <= a[2]:
                        a[1], a[2] = min(a[1], b[1]), max(a[2], b[2])
                        del merged[j]
                        changed = True
                        break
                if changed:
                    break
    return sorted((u, s, e) for u, s, e in merged)
