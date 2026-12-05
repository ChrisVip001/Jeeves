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
The checker and its answers run outside the agent process. By default Jeeves uses its Runtime tool policy. Use `--jeeves-tool-policy eager` for a full-schema control, or `--jeeves-soul PATH` to seed the same isolated Runtime with a different system persona. Leave the task prompt and checker in place for paired comparisons.
Use `--jeeves-foreground-timeout SECONDS` to test a shorter foreground command deadline.

Add a task by creating `tasks/<name>/` with `prompt.md`, `check.sh` and usually `files/`.
Optional: `setup.sh` (runs in the work directory before the agent), `meta.json` with
`{"level": "hard", "suite": "deep-research"}` (`basic` and `coding` are the defaults), and
`solution/` (a reference solution, plus `solution/apply.sh` for
changes that are easier to script). Then check the task without any agent or key:

```sh
python3 evals/cross-agent/run.py --self-test
```

It fails if a check passes on the untouched start or fails on the reference solution.

## Traces

Every run goes through a local recording proxy. `logs/<run>/requests.jsonl` holds model request
bodies and replies. The proxy keeps the upstream key in memory and authenticates each agent with
a per-run credential. `report.md` includes provider-reported input tokens and usage coverage.
Summarize a run directory with:

```bash
python3 evals/cross-agent/analyze.py cross-agent-results/<time>
```

Run `python3 evals/cross-agent/assistant_policy.py --out <new-directory>` with `DEEPSEEK_API_KEY` in the process environment. This paired Jeeves experiment measures public-source research, memory writes, task and schedule lookup, and selecting a skill by meaning. Each policy uses the same binary and fresh Runtime state three times per question. The public case uses the live web. The four local cases check source reads or durable state. Each result records provider tokens, requests, calls and rounds spent only on discovery.

For the complex wave select `--tasks dispatch-replan,research-transfer-cutoff`. To evaluate a correction in an ongoing assistant conversation, run `python3 evals/cross-agent/revised_handover.py --binary target/debug/jeeves --out <new-directory>` with the same model credential. Each policy gets three isolated two-turn conversations with real task, schedule and skill records. The runner denies approval requests and checks the protected records, workspace and outbox after each turn. Add `--restart-between-turns` to measure recovery in a separate output directory.

## Paired handover delivery

Build with `cargo build --locked -p jeeves-cli` and export `DEEPSEEK_API_KEY`. Supply the three USD prices per million tokens applicable during the run (input cache hit, input cache miss and output).

```sh
python3 evals/cross-agent/handover_baseline.py --binary target/debug/jeeves --out cross-agent-results/handover-new --rates HIT MISS OUTPUT
python3 evals/cross-agent/handover_baseline.py --analyze cross-agent-results/handover-new
```

Each of six counterbalanced pairs starts from copies of the same owner records. One session receives a verified initial handover and the correction together. The other must deliver the initial handover before receiving the correction in the same chat. Both must read the revised task and schedule and deliver the exact corrected JSON. The seal may carry over. Both arms share the same per-session limits of 16 model requests, 2,048 output tokens per request and 300 seconds. The terminal delivery score allows a corrected first draft. The report also counts runs passing every checkpoint and checks protected state after each turn.

`protocol.json` identifies the binary, model, rates and limits. `summary.json` reports the total model cost of all attempts divided by successful deliveries, the first failing checkpoint and the first unrelated tool used after all required evidence was available. The last metric is a diagnostic. The offline analysis checks current-turn receipts and reconciles provider usage against the saved run results.

`post_evidence_tool_calls` counts each proposed tool call once the model has received every required receipt, including repeat reads and calls refused at approval. Parallel calls issued before the final receipt arrives are outside this count. Run `python3 evals/cross-agent/evidence_gap.py --binary target/debug/jeeves --out <new-directory>` for separate live controls. These start with partial evidence, a superseded draft, or a missing signed record. Each checks the source observation and the returned value.
