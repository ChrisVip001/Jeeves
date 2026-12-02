# Cross-agent benchmark

Runs Jeeves, opencode, Hermes, DeepSeek Harness and pi on the same tasks with the same model.
Put `opencode`, `hermes`, `dsh` and `pi` on `PATH` for the default five-agent run.
The Hermes build needs `chat --safe-mode --format stream-json` and the DeepSeek Harness build
needs the headless JSON interface and the bundled `dsh-llm-pi-ai` OpenAI Completions route.
See [the evaluation guide](../../docs/internals/08-quality.md#cross-agent-benchmark).

```sh
DEEPSEEK_API_KEY=... just bench-agents \
  --base-url https://api.deepseek.com --model deepseek-v4-pro --key-env DEEPSEEK_API_KEY
```

Useful flags: `--agents jeeves,pi`, `--tasks fix-off-by-one,csv-report`, `--repeats 5`,
`--timeout 600`, `--jobs 3`, `--keep` (keep work directories).

Useful flags also include `--level hard` (or `basic`, `all`).

Use `--suite coding` for the original coding set, `--suite deep-research` for frozen source
packets, or `--suite all` (default) for both. A research task delivers `findings.json` with claim
status, value and verbatim evidence. The checker verifies the required evidence against the
original packet. The two cases cover applying policy as of a cutoff and auditing rates, causal
attribution and source provenance.

Use a disposable guest with the source packet as its only research data when testing source
confinement. The checker scores the delivered claims. Check the tool trace for out-of-packet
reads.

Add a task by creating `tasks/<name>/` with `prompt.md`, `check.sh` and usually `files/`.
Optional: `setup.sh` (runs in the work directory before the agent), `meta.json` with
`{"level": "hard", "suite": "deep-research"}` (`basic` and `coding` are the defaults), and
`solution/` (a reference solution, plus `solution/apply.sh` for
changes that are easier to script). Then check the task without any agent or key:

```sh
python3 evaluation/cross-agent/run.py --self-test
```

It fails if a check passes on the untouched start or fails on the reference solution.

## Traces

Every run goes through a local recording proxy. `logs/<run>/requests.jsonl` holds model request
bodies and replies. The proxy keeps the upstream key in memory and authenticates each agent with
a per-run credential. `report.md` includes provider-reported input tokens and usage coverage.
Summarize a run directory with:

```bash
python3 evaluation/cross-agent/analyze.py cross-agent-results/<time>
```
