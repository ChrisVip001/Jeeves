# Context and delivery in General

[简体中文](README.zh.md) · [Execution plan](../../../../docs/planning/harness.md) · [Run metadata](metadata.json) · [Trials](trials.csv) · [Steps](steps.csv)

**2026-12-19, DeepSeek Flash, six public repository tasks.** The candidate fixed one more task and delivered one fewer. Repeated source matches before the first edit fell from 33.6% to 7.3%, yet tokens per delivery increased 54.2%. This run gives no evidence of an overall efficiency gain.

## Totals for six tasks

| Metric | Archived combination | General candidate |
|---|---:|---:|
| Independent passes | 4/6 | 5/6 |
| Passes with normal delivery | 4/6 | 3/6 |
| Observed source edit | 4/6 | 5/6 |
| Edit within seven requests | 2/6 | 2/6 |
| Test command detected | 3/6 | 5/6 |
| Provider requests / rejected locally | 71 / 2 | 72 / 3 |
| Tool calls / receipts / unsuccessful calls | 73 / 73 / 9 | 84 / 84 / 14 |
| Multi-call replies | 6 | 15 |
| Input / output tokens | 502,606 / 22,022 | 580,022 / 26,599 |
| Cached / uncached input | 358,784 / 143,822 | 519,808 / 60,214 |
| Total tokens | 524,628 | 606,621 |
| Elapsed / provider / shell seconds | 153.145 / 114.475 / 16.972 | 246.601 / 119.227 / 107.532 |
| Repeats / source matches | 832 / 2,428 (34.3%) | 165 / 1,649 (10.0%) |
| Pre-edit repeats / matches | 804 / 2,396 | 110 / 1,500 |
| Tokens / seconds per independent pass | 131,157 / 38.29 | 121,324 / 49.32 |
| Tokens / seconds per delivery | 131,157 / 38.29 | 202,207 / 82.20 |

Per-success totals include the cost of all failures. On the three tasks delivered by both builds, pytest 10081, Django 11133 and Django 11119, tokens rose from 169,284 to 193,045 and elapsed time from 64.206 to 67.804 seconds. Uncached input fell from 41,674 to 21,049. Provider cache state and timing vary. These measurements cannot establish a lower bill.

## Where the runs diverged

First edit is the request number at which a source content change was observed. Arrows point from the archive to the candidate. A dash means the event was absent.

| Public task | First edit | First test hint | Repeated matches | Candidate outcome |
|---|---|---|---|---|
| pytest 10081 | 10 → 9 | 5 → 5 | 210 → 8 | Passed and delivered |
| Django 11087 | — → — | — → — | 242 → 3 | Unchanged |
| Sphinx 10466 | — → 15 | — → 15 | 219 → 1 | Target and 6 regressions passed, no delivery |
| Django 11133 | 5 → 5 | 6 → 6 | 12 → 32 | Passed and delivered |
| Django 11119 | 4 → 5 | — → 7 | 3 → 33 | Passed and delivered |
| SymPy 13647 | 14 → 8 | 15 → 9 | 146 → 88 | Target and 76 regressions passed, no delivery |

- **Context.** All 66 forwarded follow-ups preserved the preceding message prefix. No old receipt was folded. All 165 repeated matches were visible when the model decided to request them again. At steps 9 and 10 on Django 11087 and Sphinx, repeats fell from 453 to zero. Across both tasks there were four repeats overall. Django 11087 still saw no edit and three of ten commands were unsuccessful. Counts alone cannot explain why.
- **Verification.** SymPy used 89,763 tokens after the first edit, up from 20,661. Steps 9 through 12 requested two calls each. The four intervals with test hints totaled 71.626 seconds. Total shell time was 75.424 seconds, up from 4.455. No command string repeated exactly. The data cannot attribute all waiting to a single test. A future trial should record individual call durations and exit categories to separate repairs, broader checks and redundant verification.
- **Delivery.** The external meter stopped Django 11087, Sphinx and SymPy before the next request. The three `input_reserve` rejections incurred no provider request for that step. Sphinx and SymPy passed the independent grader and lacked a final answer. Both remain undelivered. The offline `missing_reply` case exercises recovery of these two facts separately.

## Three tasks shared with other agents

We matched the prompt, initial snapshot and toolchain digests for pytest 10081, Django 11087 and Sphinx 10466 to the [December 17 Pi and FreeHand traces](../../../studies/decision-traces/trials.csv). All used DeepSeek Flash. Instrumentation, tool surfaces, runtimes and cache state differed. Counts for the other agents represent proposed calls. These rows describe different runs and cannot establish a current ranking.

| Build | Passed | Delivered | Requests | Calls | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|
| Pi, archived | 1/3 | 1/3 | 25 | 31 | 287,821 | 54.250 |
| FreeHand, archived | 0/3 | 0/3 | 27 | 48 | 356,939 | 82.099 |
| Combination, archived | 1/3 | 1/3 | 37 | 42 | 366,252 | 94.398 |
| General candidate | 2/3 | 1/3 | 38 | 39 | 373,487 | 98.751 |

The candidate passed one additional task compared with Pi. It delivered the same number, consumed 29.8% more tokens and took longer. The sample does not establish a resource advantage over Pi or an efficiency lead over FreeHand.

## Method and reproduction

Only the candidate ran live, once per task. The comparison uses the archived combination from earlier that day, predating 0.2.0. The prompt, initial snapshot and toolchain digests matched for each pair. Every unmodified fixture failed the target and every reference patch passed it. Calibration covered 257 required regression tests. Both runs used the same outer macOS isolation, CLI, native `medium` reasoning, single `bash` tool and metering proxy. The proxy translates complete provider responses into a local stream. The observer retained counts, timing and digests only, adding about 55 ms in total. All forwarded requests reported usage. Per task the limits were 24 requests, 192,000 input tokens, 12,283 output tokens and 240 seconds. The production task prompt, external limits and public tasks were held fixed.

`grade=stale` means the grader observed no effective change. `first_test_hint` and `tests` are name matches, insufficient to establish a test pass. `shown` counts normalized lines matching initial production sources. `repeats` counts matches already seen at earlier steps. Identical text may come from different files. Coverage excludes short lines and most non-production material. `next_gap_ms` spans the proxy response to the next request, including host work. `sent=0` marks a local rejection. Empty fields mean unavailable. Sampling, cache differences and a single historical comparison limit causal inference. No held-out tasks, other models or competitors were run.

From the repository root, verify both tables and recompute the main totals offline.

```sh
python3 -B - <<'PY'
import csv, hashlib, json, pathlib
p = pathlib.Path("evals/cross-agent/studies/harness-v1")
for name, digest in json.loads((p/"metadata.json").read_bytes())["files"].items():
    assert hashlib.sha256((p/name).read_bytes()).hexdigest() == digest
rows = list(csv.DictReader((p/"trials.csv").open()))
for version in ("combination", "candidate"):
    group = [r for r in rows if r["version"] == version]
    assert len(group) == len({r["case"] for r in group}) == 6
    print(version, {k: sum(int(r[k]) for r in group) for k in
          ("passed", "delivered", "requests", "tokens", "elapsed_ms", "repeated", "matches")})
PY
```
