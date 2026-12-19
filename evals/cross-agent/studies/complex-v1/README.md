# complex-v1 complex coding comparison

[简体中文](README.zh.md) · [Standard](../../README.md) · [gpt results](../../results/complex-v1/gpt-6.2-sol/results.csv) · [deepseek-flash results](../../results/complex-v1/deepseek-flash/results.csv) · [Suite](../../suites/complex-v1/suite.json) · [gpt codex probe](../../results/complex-v1/gpt-6.2-sol/codex_probe.json)

On 2026-12-18, Jeeves General, FreeHand, pi and opencode ran six harder real coding tasks through their real user-facing entries under isolated HOME/config directories and independent workspaces, using one model: `gpt-6.2-sol` via the OpenAI Responses API. codex was probed in the same round but blocked upstream.

## Scope and entries

| Product | Version | Entry exercised | Status |
|---|---|---|---|
| Jeeves General | `0.1.0` | `agent-general -p PROMPT --json [--continue]` | available |
| FreeHand | `0.1.5` | `PYTHONPATH=src python3 -m freehand -p PROMPT --json [--continue]` | available |
| pi | `1.5.0` | `pi -p PROMPT --mode json [--continue]` | available |
| opencode | `v2.2.5` | `opencode run --standalone --auto --format json --model openai/gpt-6.2-sol [--continue]` | available |
| codex | `0.171.0` | `codex exec --json` (custom provider/API key and ChatGPT auth both probed) | blocked (below) |

Configuration notes: FreeHand required explicit `--model gpt-6.2-sol`; pi added `gpt-6.2-sol` in isolated `models.json`; opencode used an isolated `opencode.json` defining `openai/gpt-6.2-sol` (1M context / 128K output) with `baseURL=https://api.openai.com/v1`.

## Task suite

| Task | Complexity and hidden grading |
|---|---|
| `refactor_validation` | Multi-file refactor to a shared validation module, fix boolean-as-int bug; public/hidden edge tests, exact messages, AST check for no duplicated validation |
| `billing_engine` | Idempotent billing event state machine: duplicate/conflicting IDs, partial refund cap, bool/invalid amounts, negative balance; hidden edge cases |
| `invoicing` | Multi-module invoicing bug fixes: parsing, half-up rounding, member/coupon/shipping order, exact rendering; hidden tests |
| `todo_http` | HTTP Todo service from specification: CRUD, filters, atomic PATCH, JSON validation, atomic persistence, restart recovery, concurrent POST unique IDs |
| `kvstore_multiturn` | Three-turn continuation: TTL → transactional batch rollback/nesting → atomic JSON persistence + compact; hidden layer tests after each turn |
| `expr_interpreter` | Expression-language interpreter from specification: precedence/associativity, short-circuit, lazy ternary, variables, errors, comments; AST check forbidding eval/exec/compile/ast |

All fixtures were validated with reference implementations so public and hidden tests pass before live-model comparison; public tests are never modified.

## Results

### Correctness and latency

| Task | Jeeves | FreeHand | pi | opencode | codex |
|---|---|---|---|---|---|
| `refactor_validation` | PASS 13.29s | PASS 19.75s | PASS 17.83s | PASS 23.06s | BLOCKED |
| `billing_engine` | PASS 12.88s | PASS 28.51s | PASS 17.28s | PASS 16.31s | BLOCKED |
| `invoicing` | PASS 22.20s | PASS 33.66s | PASS 19.84s | PASS 16.67s | BLOCKED |
| `todo_http` | PASS 36.56s | PASS 72.38s | PASS 34.27s | PASS 35.64s | BLOCKED |
| `kvstore_multiturn` | PASS 51.07s | PASS 83.54s | PASS 62.62s | PASS 60.15s | BLOCKED |
| `expr_interpreter` | PASS 37.66s | PASS 65.43s | PASS 43.59s | PASS 38.72s | BLOCKED |

All four runnable products passed 6/6; the six codex rows are `blocked` and excluded from pass-rate denominators.

### Calls, tokens and cost

| Product | Passed | Total latency | Model calls | Tool calls | Input tokens (normalized) | Output tokens | Reported cost USD |
|---|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 6/6 | 173.66s | 31 | 23 | 68,255 | 11,302 | N/A |
| FreeHand | 6/6 | 303.27s | 33 | 25 | 114,712 | 18,752 | 0.316512 |
| pi | 6/6 | 195.43s | 38 | 52 | 118,654 | 11,793 | N/A |
| opencode | 6/6 | 190.55s | 37 | 52 | 263,665 | 11,312 | 0.373527 |

Definitions: normalized input for pi/opencode is `input + cache_read + cache_write` (pi `114 + 88,608 + 29,932`; opencode `85,036 + 138,506 + 40,123`); for Jeeves/FreeHand it is product-reported input (FreeHand also reports `cache_read_tokens` 62,267, not added again). Jeeves CLI does not report cost; pi's custom model has no configured price, so cost is blank.

## Findings

- Correctness did not separate the products: all four passed 6/6, including strict hidden tests and AST checks. Current `gpt-6.2-sol` solves these multi-file, HTTP-service, state-machine, multi-turn and no-eval interpreter tasks reliably; differences are in efficiency and token/cost.
- Jeeves was fastest overall (173.66s) with the lowest normalized input tokens (68,255 — about 1/3.9 of opencode and ~60% of pi/FreeHand), fewest model calls (31) and tool calls (23); fastest on refactor, billing, kvstore and expression interpreter.
- FreeHand was slowest overall (303.27s, slowest on 5 of 6 tasks; 19.75s third on `refactor_validation`) with the highest output tokens (18,752, more verbose), reporting about `$0.3165`.
- pi used 38 model calls and 52 tool calls (tied highest), 118,654 normalized input tokens and 195.43s total; fastest on `todo_http` (34.27s).
- opencode took 190.55s, close to pi/Jeeves, but had the largest prompt overhead: 263,665 normalized input tokens (~2.2x pi, ~3.9x Jeeves) and the highest reported cost (`$0.3735`); fastest on `invoicing` (16.67s), with 52 tool calls tied with pi.

## deepseek-flash replication

On 2026-12-18 the same six complex tasks were rerun through isolated real entries with `deepseek-flash` (DeepSeek-V4.1-Flash); codex was also brought online with a custom `model_providers.deepseek` (`base_url=https://api.deepseek.com`, `wire_api=responses`). Jeeves, FreeHand, pi and codex each passed 6/6; opencode passed 5/6 because `todo_http` passed public tests but failed the hidden test: its `POST /todos` accepted the forbidden unknown field `done` instead of returning 400.

| Task | Jeeves | FreeHand | pi | opencode | codex |
|---|---|---|---|---|---|
| `refactor_validation` | PASS 6.11s | PASS 5.24s | PASS 7.94s | PASS 7.73s | PASS 28.77s |
| `billing_engine` | PASS 9.84s | PASS 10.33s | PASS 7.93s | PASS 11.86s | PASS 30.75s |
| `invoicing` | PASS 6.80s | PASS 4.71s | PASS 5.59s | PASS 5.85s | PASS 21.45s |
| `todo_http` | PASS 22.98s | PASS 13.93s | PASS 14.45s | FAIL 18.20s | PASS 101.94s |
| `kvstore_multiturn` | PASS 51.14s | PASS 65.94s | PASS 26.66s | PASS 40.74s | PASS 136.62s |
| `expr_interpreter` | PASS 12.48s | PASS 19.74s | PASS 9.30s | PASS 13.50s | PASS 63.28s |

| Product | Passed | Total latency | Model calls | Tool calls | Input tokens (normalized) | Output tokens | Reported cost USD |
|---|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 6/6 | 109.35s | 39 | 33 | 204,033 | 29,441 | N/A |
| FreeHand | 6/6 | 119.89s | 33 | 25 | 212,571 | 31,524 | N/A (no pricing metadata) |
| pi | 6/6 | 71.87s | 31 | 32 | 130,440 | 18,259 | 0.029056 |
| opencode | 5/6 | 97.88s | 37 | 58 | 346,467 | 25,633 | 0.023603 |
| codex | 6/6 | 382.81s | 69* | 61 | 1,291,780 | 114,627 | N/A |

Notes: * codex JSON events expose turn-level usage only, so `model_calls` is derived as completed tool items plus the final agent_message; codex `input_tokens` includes cached input as a subset (1,259,136 cached reads). pi/opencode normalized input is `raw input + cache_read + cache_write`; FreeHand/Jeeves use reported input. FreeHand has no `deepseek-flash` pricing entry, so its raw `cost_usd=0.0` is normalized to N/A; Jeeves/Codex do not report cost. Full per-task metrics live in `../../results/complex-v1/deepseek-flash/`.

Compared with the `gpt-6.2-sol` run on the same suite: Jeeves/FreeHand/pi/opencode all ran faster in wall time (e.g. pi 71.87s vs 195.43s), while Jeeves used more input tokens (204,033 vs 68,255); codex moved from `blocked` under gpt to 6/6 under DeepSeek, at much higher latency and tokens (382.81s, 1,291,780 input, 114,627 output). opencode produced the round's only hidden failure (`POST /todos` accepted unknown `done`).

## codex blocked probe (gpt-6.2-sol run)

- **API key / BYOK**: with an isolated `CODEX_HOME` custom Responses provider (`base_url=https://api.openai.com/v1`, `env_key=OPENAI_API_KEY`, model `gpt-6.2-sol`), `codex exec --json` returns `codex_byok_restricted_by_api_credit_promo`: the organization is enrolled in the ChatGPT-subscription monthly API Credits benefit and cannot use Codex; an Organization Owner must cancel that benefit.
- **ChatGPT auth**: with a temporary isolated copy of `~/.codex/auth.json`, login status is valid but the request returns `You’ve hit your usage limit ... try again at Dec 19th, 2026 12:31 PM.`
- Both probes failed at the model-request stage, so no gradable task result exists. Temporary auth copies, temp directories and the test key file were deleted; sanitized errors are in `../../results/complex-v1/gpt-6.2-sol/codex_probe.json`. Remediation: use an API key not restricted by BYOK, cancel the benefit, or use/switch to an account with remaining quota and rerun. In the `deepseek-flash` run, codex operated normally through the DeepSeek Responses provider and passed 6/6 (see the replication section above).

## Notes and limitations

- One run per product-task cell; latency/token differences are directional and subject to sampling/network variance.
- An initial opencode run exposed a harness bug: child `PWD` was not synchronized, so opencode rooted at the top-level fixture directory and edited wrong paths in two tasks. The harness was fixed, fixtures restored, and all four products were rerun on all six tasks; every archived result comes from the corrected uniform setup.
- Under the sandbox, opencode `session list` failed on `ps` with `EPERM`; the `run --standalone` and `--continue` paths used here worked normally.
- Not covered: very long context/compaction, image inputs, real network failures, multi-user concurrency, desktop shell.

## Data and reproduction

- Normalized data: `../../results/complex-v1/gpt-6.2-sol/` and `../../results/complex-v1/deepseek-flash/` (`summary.json`, `results.csv`); gpt codex probe in `../../results/complex-v1/gpt-6.2-sol/codex_probe.json`.
- Tasks and frozen fixtures: `../../suites/complex-v1/` (`suite.json`, `manifest.jsonl`, `lock.json`, `fixtures/`, `hidden/`).
- Rerun: gpt-6.2-sol via `python3 -B evals/cross-agent/run.py --suite complex-v1 --products jeeves,freehand,pi,opencode` (`OPENAI_API_KEY`); deepseek-flash via `--model deepseek-flash --products jeeves,freehand,pi,opencode,codex` (`DEEPSEEK_API_KEY`).
- Offline validation: `python3 -B evals/cross-agent/bench.py validate`.
