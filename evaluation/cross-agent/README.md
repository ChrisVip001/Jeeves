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

`--jeeves-acceptance-stop` lets the Runtime finish a coding turn once the existing checker
passes on a stable workspace snapshot. A separate macOS sandbox runs the checker and sends
a private pass/fail verdict after a settled tool batch. The final benchmark still runs its
checker independently. `acceptance.jsonl` records private check timings outside the model trace.

Use `--suite coding` for the original coding set, `--suite deep-research` for frozen source
packets, or `--suite all` (default) for both. A research task delivers `findings.json` with claim
status, value and verbatim evidence. The checker verifies the required evidence against the
original packet. The eight cases cover policy at a cutoff, observational rates and provenance,
contract credits, trial evidence and cohort overlap, time-zone reconciliation, misleading source
instructions, bilingual acceptance rules, and long-ledger reconciliation. The fictional packets
measure research on a fixed corpus.

Deep Research model runs use the macOS process sandbox, granting the temporary run directory,
system toolchain, selected agent executable and local model proxy. Additional runtime files
can be mounted read-only with repeated `--research-toolchain <path>` flags for dedicated
agent installations. Research runs refuse to launch on unsupported platforms.
Jeeves also receives exact local source grants and one permitted result path via `turn/start`.
The Runtime checks each finding's quotation against the authorized snapshot before asking for
write approval. A single repair request may replace failed quotations. The report counts those
requests and their provider-reported input and output usage separately.
Evidence coverage requests carry the `[Jeeves evidence coverage]` marker in their trace
and are included in overall request and token counts.
The checker and its answers run outside the agent process. Use `--jeeves-tool-policy deferred`
to exercise general deferred visibility, or `--jeeves-tool-policy coding` for the compact workspace
tool table. Compare `eager` and `coding` on the same coding tasks with the same model.
Use `--jeeves-foreground-timeout SECONDS` to test a shorter foreground command deadline.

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
