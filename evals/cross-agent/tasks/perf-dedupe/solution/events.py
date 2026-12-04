def merge_events(events):
    """Merge overlapping or touching events per user.

    `events` is a list of (user, start, end) tuples with start <= end (ints). Two events of the
    same user are merged when their intervals overlap or touch (one's end equals the other's
    start). Returns a list of (user, start, end) sorted by user, then start.
    """
    out = []
    for user, start, end in sorted(events):
        if out and out[-1][0] == user and start <= out[-1][2]:
            if end > out[-1][2]:
                out[-1][2] = end
        else:
            out.append([user, start, end])
    return [tuple(e) for e in out]
