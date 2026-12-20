# How to evaluate Jeeves

**English** · [简体中文](evaluation.zh.md) · [Docs](README.md) · [Historical trials](evaluation-history.md)

Start with the question you want to answer. A reliable command runner, a model that chooses the right command, and a working patch are three different results.

## Latest Jeeves workbench regression

**2026-12-20 · Public logs and native assertions.** In [four post-edit pairs](../evals/studies/decision-points/assertions/README.md), both DeepSeek Flash arms finished with 2/4 passing patches and 1/4 verified deliveries. Assertions used 11.3% fewer total tokens, just 73 fewer uncached inputs and 10.3% more time. Two of three runs with strict passing summaries still had faulty patches at that point. Keep model autonomy and count visible summaries separately from independent grades. Import-path calibration was offline only, with 12/12 successful launches.

**2026-12-20 · Eight post-edit continuations.** The [command grouping study](../evals/studies/decision-points/post-edit/README.md) used four matched pairs. DeepSeek Flash kept 4/4 correct starting patches and achieved 1/4 lasting repairs. Compound delivered 2/4 and Separate 1/4. The results do not establish a reliable benefit from separate receipts. The 39 requests after the first pass consumed 56.7% of tokens, including checks and answers. Twelve separate offline checks reproduced a Django launch failure from a subdirectory. Live conditions and production behavior remained unchanged.

**2026-12-20 · Four continuations with one exit digit changed.** The [Django and Sphinx pairs](../evals/studies/decision-points/exit-status/README.md) started from the same source and example output within each task. Three first edits passed, two remained correct at the end and one was delivered. The earlier Sphinx edit later regressed on identifier retention. Exit 1 gave no earlier correct patch on either task. Keep these single pairs separate from full runs.

**2026-12-20 · Two difficult public tasks, six attempts.** The [first-edit study](../evals/studies/decision-points/first-edit/README.md) recorded 69 replies to 69 DeepSeek Flash requests, including 63 connection reuses. Neither the current build (0/2) nor a trial removing two workflow sentences (0/4) produced an in-scope patch. Of 54 confirmed groups after source coverage, 32 had new Python line matches. These repeated tasks remain separate from the ten-task results. Run `just check-eval-tls` for the local TLS fault test.

### Ten public tasks and fixed probes

**2026-12-20 · Same build, ten public tasks.** DeepSeek Flash edited six tasks, passed five independent checks and delivered two tasks. Four TLS interruptions included two passing patches. Only three of the original six tasks avoided interruptions in both rounds. Each round delivered one of those three. This repeat cannot establish a version improvement.

The [fixed decision study](../evals/studies/decision-points/README.md) covers 30 archived runs, 10 new runs and 24 usable single-step decisions. With example output visible after an edit, Flash answered directly in 4 of 6 probes versus 0 of 6 with exit status alone. Before editing, neither condition produced an explicit target write in 6 probes each. Probe responses never ran. GPT-6.2-sol returned HTTP 429 twice and provided no comparable decisions. Run `just check-harness` to check the data and pairing rules offline.

**Follow-up probes.** The [four fixed nodes](../evals/studies/decision-points/evidence/README.md) yielded 29 valid replies and 11 TLS interruptions in 40 requests. In five pre-edit pairs, reproduction alone produced one target write hint and added contrast produced none. In five post-edit triples, a narrow pass, failed import and failed assertion produced one, zero and three hints respectively. Proposals remained unexecuted. Whole-task scores stand.

**Grader calibration.** Among [16 independent controls](../evals/studies/decision-points/evidence/calibration.csv), additional checks caught two defects missed by the original suite. Sphinx lost identifiers during location deduplication and Django returned the entire backing buffer. Report both grades separately. Joint verification requires both to pass. Historical model patches were unavailable for regrading.

### Previous combined build regression

**2026-12-20 · The combined build delivered SymPy. Two tasks still produced no source edit.** Jeeves workbench release `3e584efb7c7d` started all six public tasks once. Three passed and delivered. Django 11119 lost its TLS connection on request 3. The first two requests reported 1,704 tokens. Across all six attempts 64 of 65 requests reported usage, totaling at least 557,357 tokens. The incomplete attempt stays in the six-task score.

For a matched cost comparison, remove Django 11119 from **every** round. Only the combined build ran again. The model, workspace and tools, task text, checks, and per-task limits match the study below. The first four rows are historical. Delivery requires an independently passing change and a final response. Costs include failed attempts in the selected set.

| Same five tasks | Delivered | Passed | Edited by request 7 | Requests | Commands | Tokens | Seconds | Repeated source matches |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Original combination | 3 | 3 | 1 | 64 | 67 | 502,037 | 140.82 | 36.3% |
| Before the thin Harness | 2 | 4 | 1 | 63 | 74 | 571,513 | 230.47 | 10.0% |
| Thin Harness | 2 | 3 | 2 | 56 | 54 | 523,072 | 170.92 | 11.9% |
| Receipt fixes | 2 | 3 | 2 | 63 | 72 | 575,283 | 344.96 | 5.7% |
| New combination | 3 | 3 | 1 | 62 | 64 | 555,653 | 188.18 | 8.8% |

SymPy passed in both rounds. This time the model replied and used 62.06 seconds, down from 238.85. Across the other four comparable tasks, tokens **rose 3.8%** and time **rose 18.9%**. The combined build took 10.7% more tokens than the original combination for the same three deliveries. One run per task cannot establish a general speedup.

Django 11087 and Sphinx still stopped without edits. By requests 4 and 2 respectively, the model had received all 20 and 5 unique source lines matched against the original patch context after exit. The remaining decisions, including the request that completed each match, consumed 254,347 tokens. Visibility alone does not show comprehension. See the [Harness plan](planning/harness.md) for the replay checks and limits of this observation.

### Previous regression with receipt fixes

**2026-12-20 · Delivery was flat and total cost in tokens rose.** The Jeeves workbench build with receipt fixes (release SHA-256 prefix `b9a5a0a8e87a`) ran once against archived results for `3cc69823` (build `5aad4b30331a`). Only the new build made paid calls. Both rounds used the same six public tasks, isolated workspaces and independent checks. DeepSeek Flash ran with thinking enabled and requested `medium` effort. Each task allowed 24 requests, 240 seconds, 192,000 input and 12,283 output tokens. Sampling and provider caching were uncontrolled.

| Public task | Outcome in both rounds | First source edit | Requests sent | Total tokens | Seconds |
|---|---|---:|---:|---:|---:|
| pytest 10081 | Passed and delivered | 6 → 11 | 9 → 15 | 50,997 → 109,510 | 28.43 → 30.04 |
| Django 11087 | No source edit observed | — | 12 → 10 | 132,200 → 120,035 | 35.15 → 23.71 |
| Sphinx 10466 | No source edit observed | — | 10 → 13 | 127,103 → 138,760 | 23.84 → 32.44 |
| Django 11133 | Passed and delivered | 4 → 6 | 11 → 8 | 80,015 → 54,384 | 23.80 → 19.91 |
| Django 11119 | Passed and delivered | 4 → 5 | 6 → 12 | 16,116 → 33,004 | 11.54 → 17.15 |
| SymPy 13647 | Passed without delivery | 12 → 7 | 14 → 17 | 132,757 → 152,594 | 59.69 → 238.85 |
| **Six tasks** | **4 passed, 3 delivered** | **4 edited each** | **62 → 75** | **539,188 → 608,287** | **182.46 → 362.11** |

Arrows run from the archived build to the new one. First edit identifies the request that led to a source change. Delivery requires both independent acceptance and a final reply. In both rounds the local reservation check blocked one further request on each undelivered task. The table counts only requests sent to the provider. Including failed tasks, tokens per delivery rose from 179,729 to 202,762. Repeated source-line matches fell from 183/1,678 to 94/1,744. Output formatting can affect matching. This measure cannot establish comprehension.

SymPy alone took an extra 179.16 seconds. Source changes followed requests 7 and 14. Eight commands with test-related terms took 209.95 seconds, including a final timeout after about 120 seconds. The other five tasks took almost the same time while using 12.1% more tokens. See the [execution plan](planning/harness.md) for follow-up checks and the [previous study](../evals/cross-agent/studies/harness-v1/README.md) for earlier results.

## Reproduce the local checks

Follow the [walkthrough](rehearsal.md) for the shared loop, interrupted commands, reminders and simulated receipts. For the [capability suite](../evals/capabilities/README.md), build `jeeves` (`cargo build -p jeeves-cli --bin jeeves`); the preference case uses `jeeves follow`. The default suite uses a local model fixture. No provider key is needed.

```sh
just check-harness
python3 -B evals/capabilities/run.py --suite harness --out "$(mktemp -d)"
```

Check the **applicable** count first. The full suite has 24 cases. Its 17 Harness cases cover three request histories, window settings, summary requests, interrupted receipts, suggestion deduplication, context edits, search previews, shell facts, call groups, five delivery types and a missing reply after an edit. The other cases cover skills, MCP, memory, session isolation and preference removal. Scripted replies exercise real request and execution paths. Measure model judgment separately.

## Exercise the interface

Run from the repository root with Node.js 22.12+ and npm. Install the optional browser tools outside the checkout. The first two commands after `mktemp` download dependencies.

```sh
tools=$(mktemp -d)
npm install --prefix "$tools" playwright
"$tools/node_modules/.bin/playwright" install chromium
JEEVES_TEST_PLAYWRIGHT="$tools/node_modules/playwright" just check-ui
```

If you already have matching Playwright and Chromium versions, skip the downloads. Set `JEEVES_TEST_PLAYWRIGHT` to the absolute package path. Otherwise Node uses its normal resolution order and a local package can shadow external tools.

The [workbench test](../clients/desktop/tests/general-ui.cjs) goes from a request to a real file diff and a checked restore. It exercises narrow layouts, interrupted commands and queued messages. The [sign-in test](../clients/desktop/tests/general-auth.cjs) uses local identity fixtures. Real provider access, account entitlements and OS-level packaging need separate checks.

## Read the historical evidence

| Question | Where to look | Interpretation |
|---|---|---|
| Do the published reports match their frozen inputs? | [Cross-agent standard](../evals/cross-agent/README.md) · [Entry points](../evals/cross-agent/studies/entry-v1/README.md) · [Complex tasks](../evals/cross-agent/studies/complex-v1/README.md) | Validation checks manifests, suite locks and reported totals. |
| Did a patch work and did the agent finish? | [Six repository regressions](../evals/cross-agent/studies/reliability/README.md) · [Per-task progress](../evals/studies/repository-progress/README.md) | A passing patch can exist even if the session ends before delivery. |
| Where did time and tokens go? | [Decision traces](../evals/studies/decision-traces/README.md) · [Execution efficiency](../evals/studies/execution-efficiency/README.md) · [Five agents](../evals/studies/five-agents/README.md) | Compare model, task, toolchain, environment and accounting rules first. |
| How did the approach evolve? | [Earlier trials and proposed gates](evaluation-history.md) | Older names and execution paths belong to the archived builds. |

```sh
python3 -B evals/cross-agent/bench.py validate
python3 -B evals/cross-agent/bench.py stats
```

These commands check existing data without starting agents. In one historical [complex-task study](../evals/cross-agent/studies/complex-v1/README.md), the Jeeves workbench passed all six fixtures. In the [repository regression](../evals/cross-agent/studies/reliability/README.md) it delivered two of six. Different cases and grading rules explain why one number cannot stand in for the other. Neither is a fresh 0.2.0 model evaluation.

## Report a new experiment

Record the commit, executable digest, provider and model, task revision, environment, enabled capabilities and scoring rules. Report attempted, blocked, independently passing and delivered tasks separately. Count failures when reporting requests, time and tokens per delivery. Cached input is a subset of input. Keep any task used for tuning in the regression set.

Live runs may cost money and let agents execute commands. Use a disposable environment, an explicit spending limit and the intended provider’s credentials. Keep raw transcripts and sign-in material private. Share only sanitized, reproducible observations. See [Security](../SECURITY.md).
