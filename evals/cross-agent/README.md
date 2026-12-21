# Cross-agent benchmark standard

[简体中文](README.zh.md)

This directory defines the unified cross-agent benchmark standard (`cross-agent-bench-v1`) and archive entry for `evals/cross-agent/`. The frozen v1 corpus (`manifest.jsonl`, `public.jsonl`, `v1.lock.json`) is unchanged; the new standard stores both archived real-entry comparison rounds with pinned suites, hidden grading, normalized results and reports.

## Separate regression and generalization

The [six-task DeepSeek Flash baseline](studies/flash-paired-20261221/README.md) pins all 24 CLI trials from 2026-12-21. Compare future runs with `jeeves-after` under matching conditions for delivery, requests, tool starts, tokens and time.

The [P0–P3 candidate study](studies/flash-p0-p3-20261221/README.md) reports the six tasks, the fixed four-task subset, independent grades for intermediate edits and a separate offline startup measurement. Keep the baseline above.

The [Harness regression](studies/harness-v1/README.md) compares the candidate with the archived combination. It includes trial and step data, run metadata and independent grades.

The [six-case Jeeves workbench CLI regression](studies/reliability/README.md) includes usage, per-request observations, independent grading and offline performance measurements.

Cases used for tuning, prompt edits, trace analysis or fix validation count as regression cases, including the six public repository tasks and the [optimization-v2](studies/optimization-v2/README.md) task. Historical scores and frozen manifests are retained.

Freeze generalization tasks, environment and grader fingerprints independently before development. Keep their contents and traces out of development. Once diagnosed, a case becomes regression-only for future runs. Report sample sizes, passes, costs and blockers separately for each set. Mark untested sets explicitly. Disable extra skills by default and report skill-enabled variants separately.

## Directory layout

```text
evals/cross-agent/
  standard.json                  # standard version, statuses, result columns and metric definitions
  bench.py                       # offline validation, manifest/lock freezing, stats and result normalization
  run.py                         # unified runner entry (calls the suite runner, emits standard JSON/CSV)
  suites/<suite-id>/             # frozen tasks: suite.json, manifest.jsonl, lock.json, fixtures/, hidden/, assets/
  results/<suite-id>/<model>/    # summary.json and results.csv (gpt-6.2-sol complex-v1 also has codex_probe.json)
  studies/<suite-id>/            # README.md / README.zh.md conclusion reports
  harness/                       # two runnable suite runners: entry_v1.py, complex_v1.py
  manifest.jsonl, public.jsonl, v1.lock.json   # existing frozen v1 corpus, untouched
```

- [Standard JSON](standard.json)
- [entry-v1 suite](suites/entry-v1/suite.json) · [manifest](suites/entry-v1/manifest.jsonl) · [report](studies/entry-v1/README.md) · [gpt-6.2-sol results](results/entry-v1/gpt-6.2-sol/results.csv) · [deepseek-flash results](results/entry-v1/deepseek-flash/results.csv)
- [complex-v1 suite](suites/complex-v1/suite.json) · [manifest](suites/complex-v1/manifest.jsonl) · [report](studies/complex-v1/README.md) · [gpt-6.2-sol results](results/complex-v1/gpt-6.2-sol/results.csv) · [deepseek-flash results](results/complex-v1/deepseek-flash/results.csv) · [gpt codex probe](results/complex-v1/gpt-6.2-sol/codex_probe.json)
- [DeepSeek context/reasoning optimization report](studies/optimization-v1/README.md)
- [FreeHand Harbor benchmark pilot](studies/freehand-harbor-pilot/README.md) · [trials](studies/freehand-harbor-pilot/trials.csv)
- [Official Harbor hard-task correctness optimization (optimization-v2)](studies/optimization-v2/README.md) · [trials](studies/optimization-v2/trials.csv)
- [Terminal-Bench 4 official multi-task GPT coverage run](studies/harbor-tb4-gpt-multitask/README.md) · [trials](studies/harbor-tb4-gpt-multitask/trials.csv)

## Unified rules

1. **Start from real user entries**: Jeeves uses `jeeves -p ... --json`, FreeHand uses `python3 -m freehand -p ... --json`, pi uses `pi -p ... --mode json`, and opencode uses `opencode run --standalone --auto --format json`; their real TUI/Web/ACP/RPC/MCP/session entries are exercised separately. Internal kernel shortcuts are not substitutes.
2. **Within-run same model and isolated environment**: archived sets cover `gpt-6.2-sol` (OpenAI Responses, https://api.openai.com/v1) and `deepseek-flash` (DeepSeek Chat Completions/Responses, https://api.deepseek.com); every product in a run shares one model; each product gets isolated HOME/config directories and an independent workspace with host skills/caches excluded. Unrunnable products are recorded as `blocked`.
3. **Independent objective grading**: tasks include public tests and hidden acceptance (edge cases, expected files/answers, protocol events, AST checks); agent self-reports do not count as passes and tests/repository metadata must remain unmodified.
4. **Unified statuses**: `pass`, `fail`, `n/a` (entry not offered by that product; excluded from denominators), `blocked` (upstream/environment blocker; recorded but excluded from denominators).
5. **Frozen and checkable**: each `suite.json` defines prompts, fixtures and budgets; `bench.py freeze` writes canonical `manifest.jsonl` (per-task sha256) and `lock.json` (digests of every suite file). Changing a task requires re-freezing; `bench.py validate` verifies locks and result consistency offline.
6. **Sanitized records only**: no API keys, auth copies, reasoning content, raw commands/transcripts or full logs are committed; raw run logs live under the ignored local `.runs/` directory.

## Result model and metric definitions

Result columns are fixed by `standard.json.result_columns`, one row per `product × task`; `results.csv` is derived from `summary.json`, which retains per-check details and per-product `aggregates`.

- `wall_s`: wall-clock seconds from launching the real entry until process exit; includes startup, model wait and tool execution, excluding evaluator grading.
- `model_calls` / `tool_calls`: counted from each product's JSON event stream or session usage; Jeeves/FreeHand session-cumulative usage on continue/resume/fork is converted to per-invocation deltas.
- `input_tokens_raw`: the product's reported input tokens; `input_tokens_norm` adds `input + cache_read + cache_write` for pi/opencode (which split cached prompt tokens), and equals the reported input for Jeeves/FreeHand.
- `cost_usd`: product-reported USD cost; null when Jeeves CLI does not report it or pi's custom model has no configured pricing (0 is not used to imply free).
- `passed` is present only for `pass`/`fail`; `failed_checks` lists failing check names.

## Archived rounds

### Round 1: entry-v1

2026-12-18 first real-entry baseline on `gpt-6.2-sol`. Twelve tasks cover version, grounded repository Q&A, bug fix, script artifact, multi-turn continuation, session management, MCP, ACP, Web, RPC, TUI and local management commands; applicable checks are 11/11 (Jeeves), 11/11 (FreeHand) and 10/10 (pi; pi ACP/Web are n/a, Jeeves/FreeHand RPC is n/a). All applicable checks pass. See the [entry-v1 report](studies/entry-v1/README.md).

### Round 2: complex-v1

2026-12-18 complex coding round on `gpt-6.2-sol`. Six tasks cover multi-file refactoring with AST checks, an idempotent billing state machine, multi-module invoicing bug fixes, an HTTP Todo service from specification, a three-turn TTL/transaction/persistence iteration, and an expression interpreter that forbids eval/compile/ast. Jeeves, FreeHand, pi and opencode all pass 6/6. See the [complex-v1 report](studies/complex-v1/README.md).

### deepseek-flash replication

On 2026-12-18 the same `entry-v1` and `complex-v1` suites were rerun with `deepseek-flash` (DeepSeek-V4.1-Flash). `entry-v1`: Jeeves 11/11, FreeHand 11/11 and pi 10/10 applicable checks passed. `complex-v1`: Jeeves, FreeHand, pi and codex passed 6/6; opencode passed 5/6 (`todo_http` hidden test failed because its `POST` accepted the unknown field `done`). Under deepseek-flash, codex runs normally through the DeepSeek Responses endpoint and passes all six complex tasks (382.81s total, 1,291,780 normalized input tokens, far above the other products). See the [entry-v1 report](studies/entry-v1/README.md) and [complex-v1 report](studies/complex-v1/README.md).

### codex availability

Under `gpt-6.2-sol`, `codex-cli 0.171.0` was blocked upstream on both authentication paths: API key returned `codex_byok_restricted_by_api_credit_promo` (organization restricted by the API Credits benefit); ChatGPT login returned a usage limit. Its six gpt rows are marked `blocked`, with sanitized probe evidence in [gpt-6.2-sol/codex_probe.json](results/complex-v1/gpt-6.2-sol/codex_probe.json). Under `deepseek-flash`, a custom DeepSeek provider (Responses API) works and codex passed 6/6.

## Reproduction and offline validation

```bash
# Offline validation: frozen v1, suite locks, CSV/JSON and aggregate consistency (no model calls)
python3 -B evals/cross-agent/bench.py validate
python3 -B evals/cross-agent/bench.py stats

# Run a suite (gpt needs OPENAI_API_KEY; deepseek needs DEEPSEEK_API_KEY; or set JEEVES_EVAL_KEY_FILE)
python3 -B evals/cross-agent/run.py --suite complex-v1 --products jeeves,freehand,pi,opencode
python3 -B evals/cross-agent/run.py --suite entry-v1 --products jeeves,freehand,pi
python3 -B evals/cross-agent/run.py --suite complex-v1 --model deepseek-flash --products jeeves,freehand,pi,opencode,codex

# Re-freeze after changing a suite
python3 -B evals/cross-agent/bench.py freeze <suite-id>
```

## Relationship to the frozen v1 corpus

The top-level `manifest.jsonl`, `public.jsonl` and `v1.lock.json` are the original frozen evaluation corpus and remain immutable; `bench.py validate` checks their sha256. The new `suites/`, `results/` and `studies/` live alongside v1 with their own `manifest.jsonl`/`lock.json` and the unified `standard.json` schema without changing v1 semantics.
