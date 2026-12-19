#!/usr/bin/env python3
"""Docs hygiene: relative links must resolve, and every English doc has a .zh.md twin
with the same heading structure (same number of headings per level)."""
import re, subprocess, sys
from functools import lru_cache
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parent.parent
SKIP = ("node_modules", "/target/", "/output/", ".git/")
LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
HEAD = re.compile(r"^(#{1,6}) ", re.M)


def docs():
    """Check manuals and study reports, excluding fixtures and optional skills."""
    out = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "-z", "*.md"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
    for name in out.split("\0"):
        if not name:
            continue
        if Path(name).name == "SKILL.md":
            continue
        if (name.startswith(("docs/", "evals/studies/", "evals/cross-agent/studies/"))
                or name in ("evals/cross-agent/README.md", "evals/cross-agent/README.zh.md")
                or "/" not in name):
            if not any(k in name for k in SKIP) and (ROOT / name).exists() and not (ROOT / name).is_symlink():
                yield ROOT / name


def strip_code(text):
    return re.sub(r"```.*?```", "", text, flags=re.S)


def shape(text):
    return [len(m.group(1)) for m in HEAD.finditer(strip_code(text))]


@lru_cache(None)
def anchors(path):
    """GitHub heading fragments for the ATX headings used in these manuals."""
    text = strip_code(path.read_text(encoding="utf-8"))
    ids = set()
    for title in re.findall(r"^#{1,6} +(.+)$", text, re.M):
        title = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", title)
        base = re.sub(r"[^\w -]", "", title.strip().lower()).replace(" ", "-")
        key, suffix = base, 0
        while key in ids:
            suffix += 1
            key = f"{base}-{suffix}"
        ids.add(key)
    return ids


bad = []
for p in docs():
    text = strip_code(p.read_text())
    for target in LINK.findall(text):
        if re.match(r"[a-z]+:", target):
            continue
        name, _, fragment = target.partition("#")
        path = (p.parent / unquote(name)).resolve() if name else p
        if not path.exists():
            bad.append(f"{p.relative_to(ROOT)}: dead link {target}")
        elif fragment and path.suffix == ".md" and path.is_relative_to(ROOT) and unquote(fragment) not in anchors(path):
            bad.append(f"{p.relative_to(ROOT)}: missing heading {target}")
    if p.name.endswith(".zh.md"):
        continue
    twin = p.with_name(p.stem + ".zh.md")
    if "docs/design/" in str(p) or p.name == "LICENSE.md":
        continue
    if not twin.exists():
        bad.append(f"{p.relative_to(ROOT)}: no .zh.md twin")
    elif shape(p.read_text()) != shape(twin.read_text()):
        bad.append(f"{p.relative_to(ROOT)}: heading structure differs from its twin")
if bad:
    print("\n".join(bad))
    sys.exit(1)
print("✓ doc links resolve; every English doc has a twin with matching headings")
