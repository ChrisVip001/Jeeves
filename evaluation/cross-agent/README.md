# Cross-agent benchmark

Runs Jeeves, opencode and pi on the same tasks with the same model and compares pass rate, time,
tokens and tool calls. See [docs/internals/08-quality.md](../../docs/internals/08-quality.md#cross-agent-benchmark).

```sh
DEEPSEEK_API_KEY=... just bench-agents \
  --base-url https://api.deepseek.com --model deepseek-v4-pro --key-env DEEPSEEK_API_KEY
```

Useful flags: `--agents jeeves,pi`, `--tasks fix-off-by-one,csv-report`, `--repeats 5`,
`--timeout 600`, `--jobs 3`, `--keep` (keep work directories).

Useful flags also include `--level hard` (or `basic`, `all`).

Add a task by creating `tasks/<name>/` with `prompt.md`, `check.sh` and usually `files/`.
Optional: `setup.sh` (runs in the work directory before the agent), `meta.json` with
`{"level": "hard"}`, and `solution/` (a reference solution, plus `solution/apply.sh` for
changes that are easier to script). Then check the task without any agent or key:

```sh
python3 evaluation/cross-agent/run.py --self-test
```

It fails if a check passes on the untouched start or fails on the reference solution.

## Traces

Every run goes through a local recording proxy, so `logs/<run>/requests.jsonl` holds each model
request and its reply (no headers, so no key). Summarize a run directory with:

```bash
python3 evaluation/cross-agent/analyze.py cross-agent-results/<time>
```
