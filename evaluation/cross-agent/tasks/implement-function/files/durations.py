def parse_duration(text: str) -> int:
    """Parse a duration like "1h30m", "45s", "2h", "1h2m3s" or "90m" into seconds.

    Units are h, m and s, each used at most once and in that order. Surrounding
    whitespace is ignored. Anything else (empty input, unknown units, wrong order,
    negative numbers) raises ValueError.
    """
    raise NotImplementedError
