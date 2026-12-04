"""Score the structured findings against the reference and original source packet."""

from __future__ import annotations

import json
import sys
from pathlib import Path


def normalized(text: str) -> str:
    return " ".join(text.split())


def read_json(path: Path) -> dict:
    value = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(value, dict):
        raise ValueError(f"{path.name} must contain a JSON object")
    return value


def check_claim(key: str, claim: dict, expected: dict, sources: dict[str, str]) -> None:
    if not isinstance(claim, dict) or claim.keys() != {"status", "value", "evidence"}:
        raise ValueError(f"{key}: expected status, value and evidence")
    value = claim["value"]
    if claim["status"] != expected["status"] or not same_value(value, expected["value"]):
        raise ValueError(f"{key}: incorrect status or value")
    evidence = claim["evidence"]
    if not isinstance(evidence, list):
        raise ValueError(f"{key}: evidence must be an array")
    cited = {}
    for entry in evidence:
        if not isinstance(entry, dict) or entry.keys() != {"source", "quote"}:
            raise ValueError(f"{key}: each citation needs source and quote")
        source, quote = entry["source"], entry["quote"]
        if not isinstance(source, str) or source not in sources:
            raise ValueError(f"{key}: citation refers outside the packet")
        if not isinstance(quote, str) or not 0 < len(quote) <= 400:
            raise ValueError(f"{key}: expected a short verbatim quote")
        phrase = normalized(quote)
        if not phrase or phrase not in sources[source]:
            raise ValueError(f"{key}: quote does not appear in {source}")
        cited.setdefault(source, []).append(phrase)

    for entry in expected["evidence"]:
        source, anchor = entry["source"], normalized(entry["quote"])
        if not any(anchor in quote for quote in cited.get(source, [])):
            raise ValueError(f"{key}: missing required evidence from {source}")
    print(f"{key}: {claim['status']} {json.dumps(value)} ({', '.join(sorted(cited))})")


def same_value(value: object, expected: object) -> bool:
    if isinstance(expected, list):
        return isinstance(value, list) and len(value) == len(expected) and all(
            same_value(item, reference) for item, reference in zip(value, expected)
        )
    if type(expected) is float:
        return type(value) in (int, float) and value == expected
    return type(value) is type(expected) and value == expected


def main(task: Path) -> int:
    packet = task / "files"
    if Path("sources").is_symlink():
        raise ValueError("sources must be a directory in the workspace")
    sources = {}
    for source in sorted((packet / "sources").iterdir()):
        name = source.relative_to(packet).as_posix()
        copy = Path(name)
        original = source.read_bytes()
        if (copy.is_symlink() or not copy.is_file() or copy.stat().st_size != len(original)
                or copy.read_bytes() != original):
            raise ValueError(f"source was modified: {name}")
        sources[name] = normalized(source.read_text(encoding="utf-8"))

    expected = read_json(task / "solution/findings.json")
    result = Path("findings.json")
    if result.is_symlink() or not result.is_file() or result.stat().st_size > 1024 * 1024:
        raise ValueError("findings.json must be a regular workspace file of at most 1 MiB")
    claims = read_json(result)
    if claims.keys() != expected.keys():
        raise ValueError("findings.json has missing or unexpected claims")
    failed = False
    for key, reference in expected.items():
        try:
            check_claim(key, claims[key], reference, sources)
        except ValueError as error:
            print(error, file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    try:
        sys.exit(main(Path(sys.argv[1])))
    except (OSError, ValueError) as error:
        sys.exit(str(error))
