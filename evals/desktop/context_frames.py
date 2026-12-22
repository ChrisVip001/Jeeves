"""Low-resolution reference selection for the browser adapter, matching PointerHistory."""
import io

from PIL import Image


def luma(jpg):
    return Image.open(io.BytesIO(jpg)).convert("L").resize((24, 16)).tobytes()


def changed(jpg, stats):
    return sum(abs(x - y) > 24 for x, y in zip(luma(jpg), stats)) >= 39


def speech_frames(history, onset):
    """Retain the last pre-onset sample and at most one earlier visual change."""
    eligible = [row for row in history if 0 <= onset - row[0] <= 2000]
    if not eligible or onset - eligible[-1][0] > 300:
        return None, None
    pin = eligible[-1]
    stats = luma(pin[1])
    for row in reversed(eligible[:-1]):
        if row[1] == pin[1]:
            continue
        if changed(row[1], stats):
            return pin, row
    return pin, None
