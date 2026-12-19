# Terminal-Bench 4 official multi-task GPT coverage run (harbor-tb4-gpt-multitask)

[简体中文](README.zh.md) · [Unified standard](../../README.md) · [Per-trial results](trials.csv)

2026-12-19. Goal: test Jeeves on more real Harbor official tasks instead of only `foodstuff-beta-activity`. This round used only the `gpt-6.2-sol` model.

## Setup

- Dataset: `harbor-framework/terminal-bench` repository tag `v4.1.0` (`https://github.com/harbor-framework/terminal-bench`), the same source as Harbor dataset `terminal-bench/terminal-bench-cpu-only@4.1.0` (the platform download API returned 500 at the time, so the official repository was used). Fourteen `gpus=0` CPU tasks were sampled across 7 categories.
- Execution: the real Jeeves CLI binary (x86_64 `agent-general`) is uploaded into the official container and run in `/app` as `agent-general -p <instruction> --json --provider openai-responses --model gpt-6.2-sol`; the official hidden verifier grades independently.
- Budget: per-task agent cap 480.96s (`--agent-timeout-multiplier 0.0167`, far below the official 8h), concurrency 3, environment build timeout ×1.5; Docker VM 10 CPUs / 8GB.
- Platform: local runs must set `DOCKER_DEFAULT_PLATFORM=linux/amd64`; otherwise Harbor builds arm64 containers by default on Apple Silicon and the x86_64 binary fails with Rosetta `failed to open elf at /lib64/ld-linux-x86-64.so.2`.

## Results (7 valid completions: 3 passed, 2 failed, 2 timed out)

| Task | Category | Expert hours | Reward | Status | Agent execution | Model calls | Input tokens | Output tokens |
|---|---|---:|---:|---|---:|---:|---:|---:|
| `foodstuff-beta-activity` | Science | 1.5 | **1.0** | passed | 39.5s | 7 | 20,879 | 1,930 |
| `html-js-filter` | Security | 0.75 | **1.0** | passed | 262.6s | 7 | 37,875 | 15,942 |
| `intrastat-meldung` | Operations | 3.0 | **1.0** | passed | 411.5s | 78 | 2,985,674 | 14,852 |
| `bun-sourcemap-leak` | Software | 1.5 | 0.0 | failed | 193.8s | 19 | 136,643 | 10,824 |
| `cargo-flight-dispatch` | Operations | 2.5 | 0.0 | failed | 96.4s | 7 | 60,657 | 6,947 |
| `cad-model` | Hardware | 2.0 | 0.0 | AgentTimeoutError | 481.0s | N/A | N/A | N/A |
| `interleaved-vigenere` | Security | 2.0 | 0.0 | AgentTimeoutError | 481.0s | N/A | N/A | N/A |

Incomplete (GPT API credits exhausted, no valid reward):

| Task | Category | Expert hours | Status | Note |
|---|---|---:|---|---|
| `music-harmony` | Media | 1.0 | interrupted by credit exhaustion | Ran 128.0s before the model call returned invalid response; retry hit 429 on first call |
| `payments-pipeline-fix` | Software | 2.0 | blocked before agent run | First model call hit 429, no valid agent execution |
| `photonic-waveguide-routing` | Software | 0.75 | blocked before agent run | Same |
| `production-planning` | Operations | 4.0 | blocked before agent run | Same |
| `protein-autointerp-disulfide` | Science | 2.0 | blocked before agent run | Same |
| `vpp-loss-divergence` | ML | 2.0 | blocked before agent run | Same |
| `risk-scorer-replay` | ML | 4.0 | blocked before agent run | First attempt failed on adapter chmod issue (fixed); retry hit 429 |

## Blocker: GPT API credits exhausted

- Starting at 19:28 UTC on 2026-12-19, the OpenAI Responses API returned `HTTP 429 insufficient_quota / credit_balance_exhausted` ("You have no credits remaining"). Jeeves surfaced the streamed failure as `the model returned an invalid response`.
- `intrastat-meldung` alone consumed 2,985,674 input tokens over 78 model calls, the main credit driver in this round.
- The remaining 7 tasks need a top-up or a different GPT API key before they can be tested; the rerun command is below.

## Changes and verification

- Fixed `evals/cross-agent/harness/harbor/jeeves_agent.py` for non-root containers: after upload, `chmod +x` is best-effort and verified with `test -x`, allowing tasks with `USER nobody`. The `risk-scorer-replay` retry passed setup and reached the model call (then blocked by 429).
- Archive checks: `python3 -B evals/cross-agent/bench.py validate` and `python3 -B scripts/check_doc_links.py` pass; no keys appear in the new files.

## Comparison with FreeHand records

### FreeHand public records

- Sources: FreeHand repository `README.md` / `README.zh-CN.md` (commit `3a712af`, accessed 2026-12-19), `docs/benchmarks.md`, and the archived pilot in this repository ([`freehand-harbor-pilot`](../freehand-harbor-pilot/README.md)).
- FreeHand README's Terminal-Bench 4 (63-task) summary table:
  - Frontier tier GPT-6-astra: FreeHand 57.1% ($3.34/task), Codex 54.6% ($6.13/task).
  - Lower-tier model row: under GPT-6 Sol, FreeHand 29.2% and Codex 34.9%. The README gives only the label "GPT-6 Sol" and no per-task or cost records for that tier; FreeHand's repository metadata contains both `gpt-6-sol` and `gpt-6.2-sol`, so this row is only a same-tier reference and is not guaranteed to be the exact `gpt-6.2-sol` ID used here; it is also not the GPT-6-astra 57.1%.
  - No public task-level records are available; `docs/benchmarks.md` only documents how to run Harbor.
- The exact same-model, same-task direct record comes from the archived pilot (`freehand-harbor-pilot/trials.csv`): on `foodstuff-beta-activity` with `gpt-6.2-sol`, FreeHand scored reward 0.0, agent execution 109.4s, input 45,358, cache 29,061, output 5,046, cost $0.444331, and wrote a wrong answer.

### Comparison

| Source | Model | Tasks | Pass/score | 95% interval | Cost/task | Note |
|---|---|---:|---:|---|---|---|---|
| FreeHand README (TB4 63-task aggregate) | GPT-6 Sol (same-tier reference) | 63 | 29.2% | not published | not published | Official 8h budget, all 63 tasks, per-task results unknown |
| Jeeves this round, valid completions | `gpt-6.2-sol` | 7 | 3/7 = **42.9%** | 15.8%–75.0% | see below (estimate) | 480.96s cap, 7 category-sampled tasks |
| Jeeves this round, timeouts counted unsolved | `gpt-6.2-sol` | 9 | 3/9 = 33.3% | 12.1%–64.6% | — | 2 `AgentTimeoutError` counted as fail |
| FreeHand README (frontier tier, different model) | GPT-6-astra | 63 | 57.1% | not published | $3.34/task | Different model, background only |
| Jeeves if the 7 credit-blocked tasks are also counted unsolved | `gpt-6.2-sol` | 14 | 3/14 = 21.4% | 7.6%–47.6% | — | Not a fair denominator: 7 tasks were not tested due to exhausted API credits |

- Point estimate: 42.9% of valid completions versus 29.2% for FreeHand's same-tier row (+13.7 points). But n=7 and the one-sided exact binomial test `P(X>=3 | p=0.292)=0.335` is not significant; the 14 tasks were also chosen by category and lighter builds (excluding heavy freecad/playwright/torch tasks), so this cannot be extrapolated to leading all 63 tasks.
- Exact same-model, same-task comparison (`foodstuff-beta-activity`): Jeeves after optimization scored 1.0, 39.5s, 20,879 input / 1,930 output tokens (about a $0.31 upper-bound estimate at the same prices), versus FreeHand 0.0, 109.4s, 45,358 input (including 29,061 cached) / 5,046 output, $0.444331. On this task Jeeves was correct, faster, used fewer tokens, and had a lower estimated cost.
- Cost/efficiency warning: at FreeHand's `docs/benchmarks.md` flat prices ($10/M input, $50/M output; Jeeves reports no cache discount, so this is an upper-bound estimate), the five tasks with token data totaled about $34.94 this round: `foodstuff-beta-activity` $0.305, `html-js-filter` $1.176, `intrastat-meldung` $30.599, `bun-sourcemap-leak` $1.908, and `cargo-flight-dispatch` $0.954. The 2,985,674 input tokens of `intrastat-meldung` dominate, making the mean about $6.99/task, above FreeHand's $3.34/task at GPT-6-astra; the two timed-out tasks have no recorded tokens. A slightly higher pass-rate point estimate does not mean lower cost.
- Timing: agent execution this round ranged from 39.5s to 481.0s (cap 480.96s); FreeHand README's 31.7 minutes/task is a normalized mean across five benchmarks and the frontier model and is not directly comparable; the same-task comparison is 39.5s versus 109.4s.

### Conclusion

- On completed results, Jeeves passed 3/7 valid tasks (42.9%), above FreeHand README's published 29.2% point estimate for the same-tier GPT-6 Sol; however, n=7, this is not the full 63 tasks, and 7 more tasks remain blocked by exhausted credits, so the difference is not statistically significant. The only exact same-model, same-task direct comparison, `foodstuff-beta-activity`, is Jeeves 1.0 versus FreeHand 0.0.
- FreeHand's frontier-model GPT-6-astra score of 57.1% remains above the current point estimate; it covers all 63 tasks with an 8h budget, and no task-level records are published, so a strict per-task comparison is not possible.
- On cost, Jeeves currently has high variance in tokens/cost per task (`intrastat-meldung` alone is an estimated ~$30.6), which is the next priority; topping up credits to finish the remaining 7 tasks and rerunning all 63 tasks are needed for a comparable conclusion.

## Limitations and rerun

1. This round covers only `gpt-6.2-sol`, one sample per task, with a 480.96s cap far below the official 8h; a timeout does not prove the task unsolvable.
2. It is not the full 63-task CPU-only set or FreeHand's 946-task leaderboard; these 14 tasks are a category-stratified sample, and 7 of them lack valid outcomes because of the credit block.
3. Rerun the remaining 7 tasks after topping up:

```bash
DOCKER_DEFAULT_PLATFORM=linux/amd64 OPENAI_API_KEY="${OPENAI_API_KEY:?}" \
JEEVES_LINUX_BIN=/tmp/jeeves-linux-amd64-build/agent-general \
PYTHONPATH="$PWD/evals/cross-agent/harness/harbor" \
harbor run -p /tmp/tb4-repo/tasks -a jeeves_agent:JeevesAgent -m openai/gpt-6.2-sol \
-i music-harmony -i payments-pipeline-fix -i photonic-waveguide-routing -i production-planning \
-i protein-autointerp-disulfide -i vpp-loss-divergence -i risk-scorer-replay \
--agent-timeout-multiplier 0.0167 --environment-build-timeout-multiplier 1.5 --n-concurrent 3 \
--yes --jobs-dir /tmp/harbor-gpt-retry2 -q
```
