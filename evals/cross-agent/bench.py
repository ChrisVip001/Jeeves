#!/usr/bin/env python3
"""Offline validator and normalizer for the unified cross-agent benchmark standard.

No model calls, credentials or network access are used. Run from anywhere:

    python3 -B evals/cross-agent/bench.py validate
    python3 -B evals/cross-agent/bench.py stats
    python3 -B evals/cross-agent/bench.py freeze entry-v1
    python3 -B evals/cross-agent/bench.py normalize --suite entry-v1 --source DIR --out DIR
"""
from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SUITES = ROOT / "suites"
RESULTS = ROOT / "results"
STANDARD_PATH = ROOT / "standard.json"

CSV_COLUMNS = [
    "suite", "model", "product", "product_version", "task", "title", "group", "difficulty",
    "model_driven", "applicable", "status", "passed", "wall_s", "model_calls", "tool_calls",
    "input_tokens_norm", "input_tokens_raw", "cache_read_tokens", "cache_write_tokens",
    "output_tokens", "cost_usd", "checks_passed", "checks_total", "failed_checks", "status_detail",
]

METRIC_KEYS = [
    "model_calls", "tool_calls", "input_tokens", "input_tokens_norm", "cache_read_tokens",
    "cache_write_tokens", "output_tokens", "cost_usd",
]


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    return sha256_bytes(path.read_bytes())


def canonical_json(obj) -> str:
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def task_sha(task: dict) -> str:
    return sha256_bytes(canonical_json(task).encode("utf-8"))


def load_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def load_suite(suite_id: str) -> dict:
    return load_json(SUITES / suite_id / "suite.json")


def suite_files(suite_id: str) -> list[Path]:
    base = SUITES / suite_id
    out = []
    for p in sorted(base.rglob("*")):
        if p.is_file() and p.name != "lock.json" and "__pycache__" not in p.parts:
            out.append(p)
    return out


def manifest_rows(suite_id: str) -> list[dict]:
    suite = load_suite(suite_id)
    rows = []
    for task in suite["tasks"]:
        rows.append({
            "budget": task["budget"],
            "difficulty": task["difficulty"],
            "family": suite["family"],
            "grader": task["grader"],
            "group": task["group"],
            "id": task["id"],
            "sha256": task_sha(task),
            "source": "clean-room",
            "split": "public",
            "suite": suite_id,
        })
    return sorted(rows, key=lambda r: r["id"])


def freeze(suite_id: str):
    base = SUITES / suite_id
    suite = load_suite(suite_id)
    manifest_path = base / "manifest.jsonl"
    rows = manifest_rows(suite_id)
    manifest_path.write_text("".join(canonical_json(r) + "\n" for r in rows), encoding="utf-8")
    files = {str(p.relative_to(base)): sha256_file(p) for p in suite_files(suite_id)}
    lock = {
        "version": 1,
        "suite": suite_id,
        "suite_version": suite["version"],
        "reference": suite["reference"],
        "manifest": sha256_file(manifest_path),
        "suite": sha256_file(base / "suite.json"),
        "files": files,
    }
    (base / "lock.json").write_text(json.dumps(lock, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def normalize_metrics(product: str, raw: dict, model: str = "gpt-6.2-sol") -> dict:
    m = dict(raw or {})
    inp = m.get("input_tokens")
    try:
        inp_i = int(inp) if inp is not None else None
    except Exception:
        inp_i = None
    cr = m.get("cache_read_tokens")
    if cr is None:
        cr = m.get("cached_tokens")
    try:
        cr_i = int(cr) if cr is not None else None
    except Exception:
        cr_i = None
    try:
        cw_i = int(m.get("cache_write_tokens")) if m.get("cache_write_tokens") is not None else None
    except Exception:
        cw_i = None
    if product in ("pi", "opencode"):
        norm = (inp_i or 0) + (cr_i or 0) + (cw_i or 0) if inp_i is not None else None
    else:
        norm = inp_i
    cost = m.get("cost_usd")
    if product == "pi" and model == "gpt-6.2-sol":
        cost = None  # custom models.json has no pricing; 0.0 in raw metrics is not a reported cost
    if product == "freehand" and model.startswith("deepseek"):
        cost = None  # FreeHand pricing metadata has no deepseek-flash entry; its 0.0 is not a known price
    out = {
        "model_calls": int(m["model_calls"]) if m.get("model_calls") is not None else None,
        "tool_calls": int(m["tool_calls"]) if m.get("tool_calls") is not None else None,
        "input_tokens_raw": inp_i,
        "input_tokens_norm": norm,
        "cache_read_tokens": cr_i,
        "cache_write_tokens": cw_i,
        "output_tokens": int(m["output_tokens"]) if m.get("output_tokens") is not None else None,
        "cost_usd": float(cost) if cost is not None else None,
    }
    return out


def normalize_row(suite_id: str, suite: dict, raw: dict, task: dict, version: str,
                  model: str | None = None) -> dict:
    product = raw["product"]
    model = model or raw.get("model") or suite["model"]
    checks = dict(raw.get("checks") or {})
    na = bool(checks.get("n/a"))
    applicable = not na
    if na:
        status = "n/a"
        passed = None
        checks = {}
    else:
        passed_bool = bool(raw.get("passed"))
        status = "pass" if passed_bool and all(checks.values()) else "fail"
        passed = bool(passed_bool)
    metrics = normalize_metrics(product, raw.get("metrics") or {}, model) if applicable else {}
    if not task["model_driven"] and applicable:
        # non-model entry checks still carry their own usage fields, if any
        metrics = normalize_metrics(product, raw.get("metrics") or {}, model)
    failed = [k for k, v in checks.items() if not v]
    row = {
        "suite": suite_id,
        "model": model,
        "product": product,
        "product_version": version,
        "task": task["id"],
        "title": task["title"],
        "group": task["group"],
        "difficulty": task["difficulty"],
        "model_driven": bool(task["model_driven"]),
        "applicable": applicable,
        "status": status,
        "passed": passed,
        "wall_s": round(float(raw["wall_s"]), 2) if applicable and raw.get("wall_s") is not None else None,
        "metrics": {k: v for k, v in metrics.items() if v is not None},
        "checks": checks,
        "checks_passed": sum(1 for v in checks.values() if v),
        "checks_total": len(checks),
        "failed_checks": failed,
    }
    return row


def value_or_blank(v):
    if v is None:
        return ""
    if isinstance(v, bool):
        return "1" if v else "0"
    return v


def row_to_csv(row: dict) -> dict:
    m = row.get("metrics") or {}
    passed = row.get("passed")
    return {
        "suite": row["suite"],
        "model": row["model"],
        "product": row["product"],
        "product_version": row.get("product_version", ""),
        "task": row["task"],
        "title": row.get("title", ""),
        "group": row.get("group", ""),
        "difficulty": row.get("difficulty", ""),
        "model_driven": value_or_blank(row.get("model_driven")),
        "applicable": value_or_blank(row.get("applicable")),
        "status": row.get("status", ""),
        "passed": "" if passed is None else ("1" if passed else "0"),
        "wall_s": value_or_blank(row.get("wall_s")),
        "model_calls": value_or_blank(m.get("model_calls")),
        "tool_calls": value_or_blank(m.get("tool_calls")),
        "input_tokens_norm": value_or_blank(m.get("input_tokens_norm")),
        "input_tokens_raw": value_or_blank(m.get("input_tokens_raw")),
        "cache_read_tokens": value_or_blank(m.get("cache_read_tokens")),
        "cache_write_tokens": value_or_blank(m.get("cache_write_tokens")),
        "output_tokens": value_or_blank(m.get("output_tokens")),
        "cost_usd": value_or_blank(m.get("cost_usd")),
        "checks_passed": value_or_blank(row.get("checks_passed")),
        "checks_total": value_or_blank(row.get("checks_total")),
        "failed_checks": ";".join(row.get("failed_checks") or []),
        "status_detail": row.get("status_detail", ""),
    }


def aggregate_rows(rows: list[dict]) -> dict:
    products = sorted({r["product"] for r in rows})
    out = {}
    for product in products:
        prs = [r for r in rows if r["product"] == product]
        applicable = [r for r in prs if r["applicable"] and r["status"] in ("pass", "fail")]
        model_rows = [r for r in applicable if r["model_driven"]]
        agg = {
            "tasks_total": len(prs),
            "applicable": len(applicable),
            "passed": sum(1 for r in applicable if r["status"] == "pass"),
            "failed": sum(1 for r in applicable if r["status"] == "fail"),
            "n_a": sum(1 for r in prs if r["status"] == "n/a"),
            "blocked": sum(1 for r in prs if r["status"] == "blocked"),
            "model_driven_applicable": len(model_rows),
            "model_driven_passed": sum(1 for r in model_rows if r["status"] == "pass"),
            "wall_s": round(sum(float(r["wall_s"]) for r in applicable if r.get("wall_s") is not None), 2),
            "model_wall_s": round(sum(float(r["wall_s"]) for r in model_rows if r.get("wall_s") is not None), 2),
            "model_calls": sum(int((r.get("metrics") or {}).get("model_calls") or 0) for r in model_rows),
            "tool_calls": sum(int((r.get("metrics") or {}).get("tool_calls") or 0) for r in model_rows),
            "input_tokens_norm": sum(int((r.get("metrics") or {}).get("input_tokens_norm") or 0) for r in model_rows),
            "input_tokens_raw": sum(int((r.get("metrics") or {}).get("input_tokens_raw") or 0) for r in model_rows),
            "cache_read_tokens": sum(int((r.get("metrics") or {}).get("cache_read_tokens") or 0) for r in model_rows),
            "cache_write_tokens": sum(int((r.get("metrics") or {}).get("cache_write_tokens") or 0) for r in model_rows),
            "output_tokens": sum(int((r.get("metrics") or {}).get("output_tokens") or 0) for r in model_rows),
        }
        costs = [r["metrics"].get("cost_usd") for r in model_rows if (r.get("metrics") or {}).get("cost_usd") is not None]
        agg["cost_usd"] = round(sum(costs), 6) if costs else None
        out[product] = agg
    return out


def build_summary(suite_id: str, raw: dict, versions: dict, blocked: dict | None = None,
                  recorded_at: str | None = None, model: str | None = None) -> dict:
    suite = load_suite(suite_id)
    model = model or raw.get("model") or suite["model"]
    deepseek = model.startswith("deepseek")
    tasks = {t["id"]: t for t in suite["tasks"]}
    rows = []
    for raw_row in raw.get("results", []):
        task = tasks.get(raw_row["task"])
        if task is None:
            continue
        product = raw_row["product"]
        row = normalize_row(suite_id, suite, raw_row, task, versions.get(product, ""), model)
        rows.append(row)
    if blocked:
        for product, info in blocked.items():
            for task in suite["tasks"]:
                rows.append({
                    "suite": suite_id,
                    "model": suite["model"],
                    "product": product,
                    "product_version": info.get("version", ""),
                    "task": task["id"],
                    "title": task["title"],
                    "group": task["group"],
                    "difficulty": task["difficulty"],
                    "model_driven": bool(task["model_driven"]),
                    "applicable": True,
                    "status": "blocked",
                    "passed": None,
                    "wall_s": None,
                    "metrics": {},
                    "checks": {},
                    "checks_passed": 0,
                    "checks_total": 0,
                    "failed_checks": [],
                    "status_detail": info.get("reason", "blocked"),
                })
    order = {p: i for i, p in enumerate(list(versions) + list((blocked or {}).keys()))}
    task_order = {t["id"]: i for i, t in enumerate(suite["tasks"])}
    rows.sort(key=lambda r: (order.get(r["product"], 99), task_order.get(r["task"], 99)))
    products_meta = {}
    for product, version in versions.items():
        products_meta[product] = {"version": version, "status": "available"}
    for product, info in (blocked or {}).items():
        products_meta[product] = dict(info)
    summary = {
        "schema": 1,
        "standard": "cross-agent-bench-v1",
        "suite": suite_id,
        "title": suite["title"],
        "model": model,
        "provider": "deepseek" if deepseek else suite["provider"],
        "endpoint": "https://api.deepseek.com" if deepseek else suite["endpoint"],
        "recorded_at": recorded_at or raw.get("generated_at"),
        "products": products_meta,
        "blocked": blocked or {},
        "aggregates": aggregate_rows(rows),
        "results": rows,
    }
    return summary


def write_csv(rows: list[dict], path: Path):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=CSV_COLUMNS)
        w.writeheader()
        for row in rows:
            w.writerow(row_to_csv(row))


def validate_frozen_v1():
    errors = []
    lock = load_json(ROOT / "v1.lock.json")
    for name, key in (("manifest.jsonl", "manifest"), ("public.jsonl", "public")):
        actual = sha256_file(ROOT / name)
        if actual != lock.get(key):
            errors.append(f"frozen v1 {name}: sha256 mismatch")
    if lock.get("version") != 1:
        errors.append("frozen v1 lock version must be 1")
    return errors


def validate_suite(suite_id: str):
    errors = []
    suite_dir = SUITES / suite_id
    required = ["schema", "id", "title", "version", "frozen_at", "family", "model", "provider",
                "endpoint", "products", "reference", "runner", "tasks"]
    try:
        suite = load_json(suite_dir / "suite.json")
    except Exception as exc:
        return [f"{suite_id}: cannot read suite.json: {exc}"]
    for key in required:
        if key not in suite:
            errors.append(f"{suite_id}: suite.json missing {key}")
    if suite.get("id") != suite_id:
        errors.append(f"{suite_id}: suite.json id mismatch")
    ids = [t.get("id") for t in suite.get("tasks", [])]
    if len(ids) != len(set(ids)):
        errors.append(f"{suite_id}: duplicate task ids")
    for task in suite.get("tasks", []):
        for key in ("id", "title", "group", "difficulty", "model_driven", "driver", "grader", "checks", "budget"):
            if key not in task:
                errors.append(f"{suite_id}/{task.get('id', '?')}: missing {key}")
        if task.get("fixture") and not (suite_dir / task["fixture"]).exists():
            errors.append(f"{suite_id}/{task.get('id')}: missing fixture {task['fixture']}")
        if task.get("hidden") and not (suite_dir / task["hidden"]).is_file():
            errors.append(f"{suite_id}/{task.get('id')}: missing hidden {task['hidden']}")
        for rel in task.get("test_paths", []):
            fx = task.get("fixture")
            if fx and not (suite_dir / fx / rel).is_file():
                errors.append(f"{suite_id}/{task.get('id')}: missing test {fx}/{rel}")
    manifest_path = suite_dir / "manifest.jsonl"
    lock_path = suite_dir / "lock.json"
    if not manifest_path.is_file() or not lock_path.is_file():
        errors.append(f"{suite_id}: missing manifest.jsonl or lock.json")
        return errors
    try:
        lock = load_json(lock_path)
    except Exception as exc:
        return errors + [f"{suite_id}: bad lock.json: {exc}"]
    expected = manifest_rows(suite_id)
    got = [json.loads(line) for line in manifest_path.read_text(encoding="utf-8").splitlines() if line.strip()]
    if got != expected:
        errors.append(f"{suite_id}: manifest.jsonl is out of date (run bench.py freeze {suite_id})")
    if sha256_file(manifest_path) != lock.get("manifest"):
        errors.append(f"{suite_id}: lock manifest digest mismatch")
    files_expected = {str(p.relative_to(suite_dir)): sha256_file(p) for p in suite_files(suite_id)}
    if lock.get("files") != files_expected:
        errors.append(f"{suite_id}: lock files digest mismatch")
    if lock.get("suite") != sha256_file(suite_dir / "suite.json"):
        errors.append(f"{suite_id}: lock suite.json digest mismatch")
    if lock.get("suite_version") != suite.get("version"):
        errors.append(f"{suite_id}: lock suite_version mismatch")
    return errors


def result_model_dirs(suite_id: str) -> list[Path]:
    base = RESULTS / suite_id
    if not base.is_dir():
        return []
    return sorted(p for p in base.iterdir() if p.is_dir() and (p / "summary.json").is_file())


def validate_results(suite_id: str, rdir: Path):
    errors = []
    suite = load_suite(suite_id)
    model_dir = rdir.name
    sp = rdir / "summary.json"
    cp = rdir / "results.csv"
    if not sp.is_file() or not cp.is_file():
        return [f"{suite_id}/{model_dir}: missing results summary.json or results.csv"]
    try:
        summary = load_json(sp)
    except Exception as exc:
        return [f"{suite_id}/{model_dir}: bad summary.json: {exc}"]
    if summary.get("model") != model_dir:
        errors.append(f"{suite_id}/{model_dir}: model mismatch ({summary.get('model')})")
    for r in summary.get("results", []):
        if r.get("model") != model_dir:
            errors.append(f"{suite_id}/{model_dir}: row model mismatch")
            break
    required_top = ["schema", "standard", "suite", "title", "model", "provider", "endpoint",
                    "recorded_at", "products", "aggregates", "results"]
    for key in required_top:
        if key not in summary:
            errors.append(f"{suite_id}: summary.json missing {key}")
    if summary.get("suite") != suite_id:
        errors.append(f"{suite_id}: summary suite mismatch")
    rows = summary.get("results", [])
    valid_status = {"pass", "fail", "n/a", "blocked"}
    task_ids = {t["id"] for t in suite["tasks"]}
    products = set(summary.get("products", {}))
    for row in rows:
        for key in ["suite", "model", "product", "task", "title", "group", "difficulty", "model_driven",
                    "applicable", "status", "passed", "wall_s", "metrics", "checks", "checks_passed",
                    "checks_total", "failed_checks"]:
            if key not in row:
                errors.append(f"{suite_id}/{row.get('product')}/{row.get('task')}: missing {key}")
        if row.get("status") not in valid_status:
            errors.append(f"{suite_id}: bad status {row.get('status')}")
        if row.get("task") not in task_ids:
            errors.append(f"{suite_id}: unknown task {row.get('task')}")
        if row.get("product") not in products:
            errors.append(f"{suite_id}: unknown product {row.get('product')}")
        if row.get("status") in ("pass", "fail"):
            if row["checks_total"] != len(row["checks"]):
                errors.append(f"{suite_id}/{row['product']}/{row['task']}: checks_total mismatch")
            expected_failed = [k for k, v in row["checks"].items() if not v]
            if row["failed_checks"] != expected_failed:
                errors.append(f"{suite_id}/{row['product']}/{row['task']}: failed_checks mismatch")
            if row["status"] == "pass" and row["checks_passed"] != row["checks_total"]:
                errors.append(f"{suite_id}/{row['product']}/{row['task']}: pass with failed checks")
    expected_aggs = aggregate_rows(rows)
    if summary.get("aggregates") != expected_aggs:
        errors.append(f"{suite_id}: aggregates do not match rows")
    # CSV consistency
    with cp.open(encoding="utf-8", newline="") as f:
        reader = csv.DictReader(f)
        if reader.fieldnames != CSV_COLUMNS:
            errors.append(f"{suite_id}: CSV columns do not match standard")
        csv_rows = list(reader)
    if len(csv_rows) != len(rows):
        errors.append(f"{suite_id}: CSV row count {len(csv_rows)} != summary {len(rows)}")
    expected_csv = [row_to_csv(r) for r in rows]
    for i, (got, exp) in enumerate(zip(csv_rows, expected_csv)):
        for k in CSV_COLUMNS:
            gv = str(got.get(k, ""))
            ev = str(exp.get(k, ""))
            if gv != ev:
                errors.append(f"{suite_id}: CSV row {i + 1} column {k}: {gv!r} != {ev!r}")
                break
    return errors


def cmd_validate(_args):
    errors = []
    lock = load_json(ROOT / "v1.lock.json")
    if not (ROOT / "standard.json").is_file():
        errors.append("missing standard.json")
    else:
        std = load_json(ROOT / "standard.json")
        if std.get("standard") != "cross-agent-bench-v1" or std.get("schema") != 1:
            errors.append("standard.json has wrong version")
        if std.get("result_columns") != CSV_COLUMNS:
            errors.append("standard.json result_columns out of date")
    errors += validate_frozen_v1()
    suite_ids = [p.name for p in sorted(SUITES.iterdir()) if p.is_dir() and (p / "suite.json").is_file()]
    result_count = 0
    for suite_id in suite_ids:
        errors += validate_suite(suite_id)
        for rdir in result_model_dirs(suite_id):
            result_count += 1
            errors += validate_results(suite_id, rdir)
    if errors:
        print("\n".join(f"ERROR: {e}" for e in errors))
        sys.exit(1)
    print(f"✓ benchmark standard valid: frozen v1 lock intact, {len(suite_ids)} suites locked, {result_count} result sets consistent")
    for suite_id in suite_ids:
        for rdir in result_model_dirs(suite_id):
            s = load_json(rdir / "summary.json")
            print(f"  {suite_id}/{s['model']}: {len(s['results'])} rows, recorded_at {s.get('recorded_at')}")


def cmd_stats(_args):
    for suite_id in [p.name for p in sorted(RESULTS.iterdir()) if p.is_dir()]:
        for rdir in result_model_dirs(suite_id):
            summary = load_json(rdir / "summary.json")
            print(f"== {suite_id}/{summary['model']} ==")
            print("product      app/pass  n/a blocked  model_pass  wall_s  model_calls  tools  input_norm  output_tokens  cost_usd")
            for product, a in summary["aggregates"].items():
                print(f"{product:11} {a['passed']:2}/{a['applicable']:<4}  {a['n_a']:3} {a['blocked']:7}  "
                      f"{a['model_driven_passed']:2}/{a['model_driven_applicable']:<8}  {a['wall_s']:6.1f}  {a['model_calls']:11}  "
                      f"{a['tool_calls']:5}  {a['input_tokens_norm']:10}  {a['output_tokens']:13}  {a['cost_usd'] if a['cost_usd'] is not None else 'N/A'}")


def cmd_freeze(args):
    for suite_id in args.suites:
        freeze(suite_id)
        print(f"froze {suite_id}")


def cmd_normalize(args):
    suite_id = args.suite
    raw = load_json(Path(args.source) / "summary.json")
    versions = dict(args.version or [])
    blocked = {}
    if args.blocked:
        blocked = load_json(Path(args.blocked))
    summary = build_summary(suite_id, raw, versions, blocked, recorded_at=args.recorded_at, model=args.model)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    write_csv(summary["results"], out / "results.csv")
    print(f"wrote {out / 'summary.json'} and {out / 'results.csv'} ({len(summary['results'])} rows)")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("validate")
    p.set_defaults(func=cmd_validate)
    p = sub.add_parser("stats")
    p.set_defaults(func=cmd_stats)
    p = sub.add_parser("freeze")
    p.add_argument("suites", nargs="+")
    p.set_defaults(func=cmd_freeze)
    p = sub.add_parser("normalize")
    p.add_argument("--suite", required=True)
    p.add_argument("--source", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--version", action="append", help="product=version")
    p.add_argument("--blocked", help="JSON file mapping product to blocked metadata")
    p.add_argument("--recorded-at")
    p.add_argument("--model")
    p.set_defaults(func=cmd_normalize)
    args = ap.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
