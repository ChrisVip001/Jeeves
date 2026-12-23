# How to evaluate Jeeves

**English** · [简体中文](evaluation.zh.md) · [Docs](README.md) · [Historical trials](evaluation-history.md)

Start with the question you want to answer. A reliable command runner, a model that chooses the right command, and a working patch are three different results.

## Latest Jeeves workbench regression

Use the `jeeves-after` arm (`66c8eb21`) of the [2026-12-21 four-CLI baseline](../evals/cross-agent/studies/flash-paired-20261221/README.md) for future DeepSeek Flash regressions on the six public repositories. It delivered five tasks with 55 requests, 50 tool starts, 403,876 tokens and 178.211 seconds. Keep all six tasks and per-task outcomes. Use the four tasks delivered by all products only to diagnose timing.

The [P0–P3 candidate study](../evals/cross-agent/studies/flash-p0-p3-20261221/README.md) reports the six tasks, the fixed four-task subset, independent grades for intermediate edits and a separate offline startup measurement. Keep the baseline above.

### Offline check after selecting the changes

The current workbench restores the baseline model instructions and Bash description. These [32 fresh CLI runs](../evals/cross-agent/studies/flash-selection-20261221/local.csv) use the [same eight commands](../evals/cross-agent/studies/flash-selection-20261221/protocol.json) and a local simulated provider. Alternate order, four runs per build and task, medians in seconds. The first request bytes matched after replacing each temporary path. The [offline verifier](../evals/cross-agent/studies/flash-selection-20261221/verify.py) checks the pairs, request hashes and timing. This test measures local execution only. The live results above apply to the earlier candidate.

| Workspace | Baseline first request | Current first request | Baseline total | Current total |
|---|---:|---:|---:|---:|
| pytest 10081 | 0.454 | 0.047 | 0.623 | 0.402 |
| Django 11133 | 5.075 | 0.052 | 5.665 | 2.286 |
| Django 11119 | 4.981 | 0.070 | 5.521 | 2.209 |
| SymPy 13647 | 1.234 | 0.058 | 1.473 | 0.956 |

The [workbench regression archive](evaluation-history.md#latest-jeeves-workbench-regression) holds the December 20 runs, matched comparisons and raw study links. Real-model delivery, independent acceptance and offline replay are reported separately.

### Offline comparison of checked edits and search previews

Using release builds, the same public repositories and scripted replies, we compared receipts sent to the model against `738a2f00`. Both builds retained all 1,598 locations in six search results. Complete lines rose from 534 to 611 and total receipt size rose from 52,042 to 54,444 bytes. Two long listings accounted for all extra lines. Only four hits fell in the original line ranges of the reference patch hunks. Both versions showed all four in full. In a separate replay, nine literal pairs from six known reference patches went through `replace` (since removed from the workbench) once per file. All files matched the expected bytes. All six targets and 257 regression checks passed. Providing the correct edits leaves autonomous delivery and request savings unmeasured.

For each workspace size we alternated the builds over seven cold-start pairs. Median time from CLI launch to the first request at the local fixture fell from 102.59 to 67.31 ms with eight 4 KiB files. With 9,000 files it went from 5.20 to 5.16 seconds. That comparison predates overlapping the first request with the snapshot and packing initial Git objects.

## Reproduce the local checks

Follow the [walkthrough](rehearsal.md) for interrupted commands, reminders and simulated receipts. For the [capability suite](../evals/capabilities/README.md), build `jeeves` (`cargo build -p jeeves-cli --bin jeeves`); the preference case uses `jeeves follow`. The default suite uses a local model fixture. No provider key is needed.

```sh
just check-harness
python3 -B evals/capabilities/run.py --suite harness --out "$(mktemp -d)"
```

Check the **applicable** count first. The full suite has 25 cases. Its 18 Harness cases cover three request histories, window settings, summary requests, overflow compaction preservation, interrupted receipts, suggestion deduplication, context edits, search previews, checked edits, shell facts, call groups, five delivery types and a missing reply after an edit. The other cases cover skills, MCP, memory, session isolation and preference removal. Scripted replies exercise real request and execution paths. Measure model judgment separately.

## Exercise the interface

Run from the repository root with Node.js 22.12+ and npm. Install the optional browser tools outside the checkout. The first two commands after `mktemp` download dependencies.

```sh
tools=$(mktemp -d)
npm install --prefix "$tools" playwright
"$tools/node_modules/.bin/playwright" install chromium
JEEVES_TEST_PLAYWRIGHT="$tools/node_modules/playwright" just check-ui
```

If you already have matching Playwright and Chromium versions, skip the downloads. Set `JEEVES_TEST_PLAYWRIGHT` to the absolute package path. Otherwise Node uses its normal resolution order and a local package can shadow external tools.

The [workbench test](../clients/web/tests/general-ui.cjs) goes from a request to a real file diff and a checked restore. It exercises narrow layouts, interrupted commands and queued messages. The [sign-in test](../clients/web/tests/general-auth.cjs) uses local identity fixtures. Real provider access, account entitlements and OS-level packaging need separate checks.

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

For DeepSeek, `entry-v1` and `complex-v1` explicitly request `medium` from Jeeves, FreeHand and Pi. The summary field `requested_cli_effort` records the CLI setting. Check actual provider requests before comparing products. The [public Flash meter](../evals/studies/decision-points/flash_trial.py) reuses the previous measured input count for reservation only when both the tool definitions and all prior messages match. It conservatively counts newly encoded bytes plus a 1,024-token margin. A changed prefix falls back to reserving the full request by byte length. Actual usage counts in full on every request against the same 192,000-token input cap. Archived protocols and reports retain their original accounting.

After exit, the [offline grader](../evals/studies/decision-points/observed_trial.py) records whether the first in-scope patch passed (`first_edit_verified`). The `after_first_pass` field counts received replies, proposed calls and tokens after the first passing patch, including the final reply and any later regression. It stays null if no patch passed. Blocked or unanswered requests are recorded separately.

Record the commit, executable digest, provider and model, task revision, environment, enabled capabilities and scoring rules. Report attempted, blocked, independently passing and delivered tasks separately. Count failures when reporting requests, time and tokens per delivery. Cached input is a subset of input. Keep any task used for tuning in the regression set.

Live runs may cost money and let agents execute commands. Use a disposable environment, an explicit spending limit and the intended provider’s credentials. Keep raw transcripts and sign-in material private. Share only sanitized, reproducible observations. See [Security](../SECURITY.md).
