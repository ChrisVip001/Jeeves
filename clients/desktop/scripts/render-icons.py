#!/usr/bin/env python3
"""Prepare the macOS tile icon from build/icon.png (falls back to copying when Pillow is absent)."""
from pathlib import Path
import shutil
import subprocess
import sys

build = Path(__file__).resolve().parent.parent / "build"
source = build / "icon.png"
target = build / "icon-mac.png"
app_svg = build / "app-icon.svg"
if app_svg.exists() and shutil.which("rsvg-convert"):
    subprocess.run(
        ["rsvg-convert", "-w", "1024", "-h", "1024", str(app_svg), "-o", str(source)],
        check=True,
    )
if not source.exists():
    sys.exit("build/icon.png is missing")
try:
    from PIL import Image

    image = Image.open(source).convert("RGBA")
    if image.size != (1024, 1024):
        image = image.resize((1024, 1024))
    inner = image.resize((824, 824))
    canvas = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    canvas.paste(inner, (100, 100), inner)
    canvas.save(target)
except ImportError:
    shutil.copyfile(source, target)
print(f"wrote {target}")
