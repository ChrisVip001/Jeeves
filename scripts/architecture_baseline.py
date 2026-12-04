"""Rebuild the M0 source inventory from a single Git revision, without checking it out."""
import io
import json
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from collections import defaultdict

revision = sys.argv[1] if len(sys.argv) > 1 else "9fd564d"
commit = subprocess.check_output(["git", "rev-parse", "--verify", f"{revision}^{{commit}}"], text=True).strip()
archive = subprocess.check_output(["git", "archive", "--format=tar", commit])
with tarfile.open(fileobj=io.BytesIO(archive)) as tree:
    files = {f.name: tree.extractfile(f).read() for f in tree if f.isfile()}

with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    for name, data in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--offline", "--format-version=1", "--no-deps"], cwd=root))
    members = {str(Path(p["manifest_path"]).parent.relative_to(Path(metadata["workspace_root"]))):p for p in metadata["packages"]}
names = {crate["name"] for crate in members.values()}
edges = [[path, dep["target"] or "all", dep["kind"] or "normal", dep["name"], dep["optional"]] for path, crate in members.items() for dep in crate["dependencies"] if dep["name"] in names]

tables = defaultdict(set)
variables = defaultdict(set)
for path, raw in files.items():
    if not path.endswith((".sql", ".rs", ".go", ".py", ".ts")):
        continue
    content = raw.decode(errors="replace")
    for name in re.findall(r'CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?["`]?([A-Za-z_]\w*)', content, re.I):
        tables[name].add(path)
    for name in re.findall(r"\bJEEVES_[A-Z0-9_]+\b", content):
        variables[name].add(path)

def paths(index):
    return {key: sorted(value) for key, value in sorted(index.items())}

print(json.dumps({
    "commit": commit,
    "members": {path: crate["name"] for path, crate in sorted(members.items())},
    "dependency_edges": sorted(edges),
    "table_declarations_including_fixtures": paths(tables),
    "environment_name_references_including_fixtures": paths(variables),
    "host_entry_points": sorted(p for p in files if p.endswith(("/src/main.rs", "/main.go"))),
    "evaluation_inputs": sorted(p for p in files if p.startswith("evaluation/evals/") and p.endswith(".jsonl")),
}, indent=2))
