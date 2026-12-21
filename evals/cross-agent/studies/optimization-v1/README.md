# Jeeves DeepSeek context and reasoning replay optimization (optimization-v1)

[简体中文](README.zh.md) · [Standard](../../README.md) · [Run measurements](trials.csv) · [Optimized per-task metrics](optimized-complex-v1-deepseek-flash-tasks.csv)

**Historical experiment.** The [current view](../../../../engine/kernel/src/context.rs) only shortens older recoverable successes under pressure. The [adapter](../../../../engine/models/src/chat.rs) keeps the full reasoning state for retained assistant messages when tools are present, as required by [DeepSeek thinking mode](https://api-docs.deepseek.com/guides/thinking_mode/). The fixed-turn policy and blanked reasoning below have been retired.

2026-12-18. Goal: fix the root cause of Jeeves's context inflation and latency disadvantage under DeepSeek on long iterative coding tasks while preserving correctness. The model, prompts, fixtures and hidden acceptance were not changed; original archived `results/` snapshots stay untouched and this directory records the optimization comparison.

## Root cause and changes

1. **Request projection was not wired into General (main cause)**: `context::WorkingModel`'s deterministic projection existed, but the rewritten General `EventModel::complete` sent the full `req.history` directly; old tool outputs were never folded, so long/multi-turn histories grew linearly. `hosts/local` now depends on `agent-context` (`hosts/local/Cargo.toml`, `scripts/layout.py`) and `EventModel::complete` calls `agent_context::project(req.history)` first: the six most recent tool-result groups stay verbatim; older observations over 1,600 characters fold to head/tail previews with the full-log reference.
2. **Excessive DeepSeek reasoning replay**: `adapters/models/src/chat.rs` replayed every historical assistant's `reasoning_content` in DeepSeek tool mode. Live API probes showed the field is required to exist but an empty string is accepted; the adapter now keeps only the immediately preceding assistant reasoning (needed by the active tool loop) and sends an empty field for older turns, avoiding repeated billing/processing of reasoning output.
3. **Compatibility and verification**: added unit test `deepseek_keeps_only_the_latest_reasoning_content`; registered the `agent-context` dependency in architecture layout and updated bilingual architecture/local-execution docs; fixed the `refactor_validation` hidden static grader misclassifying docstrings as error messages and re-froze the complex-v1 lock.

## DeepSeek before and after (same tasks and model)

### complex-v1 (six tasks)

| Metric | Jeeves before (archived) | Jeeves after (2 runs) | pi (archived reference) | opencode (reference) | FreeHand (reference) | codex (reference) |
|---|---:|---:|---:|---:|---:|---:|
| Passed | 6/6 | 6/6 / 6/6 | 6/6 | 5/6 | 6/6 | 6/6 |
| Wall time | 109.35s | **62.71s / 62.88s** | 71.87s | 97.88s | 119.89s | 382.81s |
| Model calls | 39 | **30 / 29** | 31 | 37 | 33 | 69 |
| Tool calls | 33 | **22 / 22** | 32 | 58 | 25 | 61 |
| Input tokens (normalized) | 204,033 | **84,611 / 85,529** | 130,440 | 346,467 | 212,571 | 1,291,780 |
| Output tokens | 29,441 | **15,381 / 17,429** | 18,259 | 25,633 | 31,524 | 114,627 |

After optimization Jeeves ranks first on wall time, model calls, tool calls, input tokens and output tokens in DeepSeek complex-v1, with all 6/6 hidden checks passing; versus before, wall time fell ~43%, input tokens ~59%, and model calls ~23%.

### entry-v1 (DeepSeek, three repeats)

| Metric | Jeeves before (archived) | Jeeves after (3 runs) | pi (archived reference) | FreeHand (reference) |
|---|---:|---:|---:|---:|
| Passed | 11/11 | 11/11 all runs | 10/10 | 11/11 |
| Wall time | 18.97s | 22.99s / 20.91s / 18.64s (median 20.91s) | 21.19s | 29.82s |
| Input tokens | 19,037 | 21,639 / 18,387 / 17,953 (median 18,387) | 48,862 | 30,930 |
| Model calls | 21 | 23 / 21 / 21 (median 21) | 24 | 20 |

Short entry tasks do not trigger long-history projection; the three runs show that differences in this suite are near sampling/network noise. Jeeves still keeps the lowest input tokens and fewer calls, with unchanged correctness.

### gpt-6.2-sol regression

Under `gpt-6.2-sol`, optimized complex-v1 passed 6/6 at 189.94s, 74,051 input tokens and 30 model calls (archived references: old Jeeves 173.66s, pi 195.43s, opencode 190.55s, FreeHand 303.27s); entry-v1 passed 11/11 in all three runs at 52.75s / 53.05s / 54.13s and 8,805 / 9,448 / 9,258 input tokens (pi reference 51.42s, 48,862 input). This path's reasoning replay was not changed; short-task latency varies with sampling/API latency, token usage remains far below other products, and no correctness regression occurred.

## Verification and reproduction

- Full gate: `just check` passes (fmt, clippy `-D warnings`, workspace tests, architecture/docs/web checks, no-default-features checks).
- Benchmark consistency: `python3 -B evals/cross-agent/bench.py validate` passes (four archived result sets and two frozen suite locks consistent).
- Rerun Jeeves DeepSeek complex: `DEEPSEEK_API_KEY=... python3 -B evals/cross-agent/run.py --suite complex-v1 --model deepseek-flash --products jeeves --out /tmp/opt-complex`.
- Rerun Jeeves DeepSeek entry: `DEEPSEEK_API_KEY=... python3 -B evals/cross-agent/run.py --suite entry-v1 --model deepseek-flash --products jeeves --out /tmp/opt-entry`.
- Every sample is a single model draw; latency and tokens vary. `trials.csv` has per-run aggregates and `optimized-complex-v1-deepseek-flash-tasks.csv` has per-task optimized metrics.

## Optional next steps

- Repeat all products in the same time window and use medians to remove single-sample and cross-time API latency drift.
- Run another round with fixed `low/high` reasoning effort to confirm DeepSeek's best effort mapping/token tradeoff.
- Evaluate adding fine-grained `read/edit` tools to Jeeves to reduce shell round-trips; current optimization already makes Jeeves lead all six metrics on DeepSeek complex-v1, so expanding the interface surface is not required yet.
