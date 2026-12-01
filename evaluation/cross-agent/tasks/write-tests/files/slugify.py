import re
import unicodedata


def slugify(text, max_length=50):
    """Lowercase ASCII slug: accents stripped, runs of other characters become one hyphen."""
    text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    text = re.sub(r"[^a-zA-Z0-9]+", "-", text).strip("-").lower()
    if len(text) > max_length:
        text = text[:max_length].rstrip("-")
    return text
