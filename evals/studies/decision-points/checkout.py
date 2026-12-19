"""Bind the Python launchers in a disposable public study pack to its checkout."""

from pathlib import Path

from report import require

LAUNCHERS = ("python", "python3", "pytest", "py.test")
ORIGINAL = 'work="$PWD"'
BOUND = 'work=$(cd "$root/../sandbox/work" && pwd -P)'


def bind_checkout(root: Path):
    """Call after copying the verified tools and source, before starting the isolated CLI.

    The relative path makes two independent copies of the pack byte-identical.
    Never search the host or take a project location from a task's environment.
    """
    root = root.resolve(strict=True)
    checkout = root / "sandbox/work"
    require(checkout.is_dir() and checkout.resolve() == checkout, "need an isolated checkout")
    require(":" not in str(root), "ambiguous Python search path")
    replacements = {}
    for name in LAUNCHERS:
        path = root / "tools/bin" / name
        require(path.is_file() and path.resolve() == path and path.stat().st_nlink == 1,
                "need independent launcher copies")
        source = path.read_text()
        lines = source.splitlines()
        require(lines.count(ORIGINAL) == 1 and source.count(ORIGINAL) == 1
                and 'root=$(cd "$(dirname "$0")/.." && pwd -P)' in lines
                and 'export PYTHONPATH="$work:$work/src:$root/lib"' in lines,
                "unrecognized launcher")
        replacements[path] = source.replace(ORIGINAL, BOUND)
    for path, source in replacements.items():
        path.write_text(source)
