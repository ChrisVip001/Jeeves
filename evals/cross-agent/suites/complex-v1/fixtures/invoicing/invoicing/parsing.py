def parse_items(raw_items):
    if not isinstance(raw_items, list):
        raise ValueError("items must be a list")
    parsed = []
    for item in raw_items:
        if not isinstance(item, dict):
            raise ValueError("item must be an object")
        qty = item.get("qty")
        unit_cents = item.get("unit_cents")
        if not isinstance(qty, int) or qty <= 0:
            raise ValueError("invalid qty")
        if not isinstance(unit_cents, int) or unit_cents < 0:
            raise ValueError("invalid unit_cents")
        parsed.append({"qty": qty, "unit_cents": unit_cents, "line_total": qty * unit_cents})
    return parsed
