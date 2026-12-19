#!/usr/bin/env python3
"""Unified runner entry for the cross-agent benchmark standard.

    python3 -B evals/cross-agent/run.py --suite complex-v1 --products jeeves,freehand,pi,opencode
    python3 -B evals/cross-agent/run.py --suite entry-v1 --products jeeves --tasks qa_grounded

Credentials come from OPENAI_API_KEY, DEEPSEEK_API_KEY or a file selected
with JEEVES_EVAL_KEY_FILE. The suite runner writes raw
logs under the output directory (default evals/cross-agent/.runs/<suite>), then
this wrapper writes the standardized summary.json and results.csv next to them.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
import bench  # noqa: E402


def extract_versions(raw: dict, suite_id: str) -> dict:
    versions = {}
    env_versions = os.environ.get("JEEVES_EVAL_VERSIONS", "").strip()
    if env_versions:
        versions.update(json.loads(env_versions))
    if suite_id == "entry-v1":
        for row in raw.get("results", []):
            if row.get("task") == "version":
                text = str((row.get("metrics") or {}).get("version", "")).strip()
                m = re.search(r"(\d+\.\d+\.\d+)", text)
                if m:
                    versions[row["product"]] = m.group(1)
    return versions


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--suite", required=True, choices=[p.name for p in sorted(bench.SUITES.iterdir()) if p.is_dir()])
    ap.add_argument("--model", default=os.environ.get("JEEVES_EVAL_MODEL"),
                    help="model id (default: JEEVES_EVAL_MODEL or suite default)")
    ap.add_argument("--out", help="output directory (default: evals/cross-agent/.runs/<model>/<suite>)")
    ap.add_argument("--blocked", help="optional JSON file with blocked-product metadata")
    args, rest = ap.parse_known_args()
    suite = bench.load_suite(args.suite)
    model = args.model or suite["model"]
    out = Path(args.out).resolve() if args.out else (ROOT / ".runs" / model / args.suite)
    out.mkdir(parents=True, exist_ok=True)
    runner = ROOT / suite["runner"]
    env = dict(os.environ)
    env["JEEVES_EVAL_MODEL"] = model
    env["JEEVES_EVAL_OUT"] = str(out)
    env["PYTHONPATH"] = str(ROOT) + (os.pathsep + env["PYTHONPATH"] if env.get("PYTHONPATH") else "")
    cmd = [sys.executable, "-B", str(runner), *rest]
    cp = subprocess.run(cmd, env=env)
    if cp.returncode != 0:
        sys.exit(cp.returncode)
    raw_path = out / "summary.json"
    if not raw_path.is_file():
        sys.exit(f"runner did not write {raw_path}")
    raw = json.loads(raw_path.read_text(encoding="utf-8"))
    blocked = json.loads(Path(args.blocked).read_text(encoding="utf-8")) if args.blocked else None
    summary = bench.build_summary(args.suite, raw, extract_versions(raw, args.suite), blocked=blocked,
                                  recorded_at=raw.get("generated_at"), model=model)
    (out / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    bench.write_csv(summary["results"], out / "results.csv")
    print(f"wrote standardized {out / 'summary.json'} and {out / 'results.csv'} ({len(summary['results'])} rows)")


if __name__ == "__main__":
    main()
