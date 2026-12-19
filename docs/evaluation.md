# How to evaluate Jeeves

**English** · [简体中文](evaluation.zh.md) · [Docs](README.md) · [Historical trials](evaluation-history.md)

Start with the question you want to answer. A reliable command runner, a model that chooses the right command, and a working patch are three different results.

## Latest General regression

[Six public tasks against the archived combination](../evals/cross-agent/studies/harness-v1/README.md) yielded five independent passes, up from four, and three deliveries, down from four. Repeated matches fell while cost per delivery rose. The [execution plan](planning/harness.md) tracks acceptance evidence and open issues.

## Reproduce the local checks

Follow the [walkthrough](rehearsal.md) for the shared loop, interrupted commands, reminders and simulated receipts. For the [capability suite](../evals/capabilities/README.md), build both CLIs so the Personal case is included. The default suite uses a local model fixture. No provider key is needed.

```sh
just check-harness
python3 -B evals/capabilities/run.py --suite harness --out "$(mktemp -d)"
```

Look at the number of **applicable** checks. The full suite has 16 cases. The Harness subset covers three request histories, five delivery types and a lost reply after an edit. It distinguishes answering, changing the expected files, passing the chosen check and invalidating that check after a later edit. The full suite also covers skill visibility, MCP, context, isolation between sessions and forgetting preferences. Scripted responses exercise the path without measuring model judgment.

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

These commands check existing data without starting agents. In one historical [complex-task study](../evals/cross-agent/studies/complex-v1/README.md), General passed all six fixtures. In the [repository regression](../evals/cross-agent/studies/reliability/README.md) it delivered two of six. Different cases and grading rules explain why one number cannot stand in for the other. Neither is a fresh 0.2.0 model evaluation.

## Report a new experiment

Record the commit, executable digest, provider and model, task revision, environment, enabled capabilities and scoring rules. Report attempted, blocked, independently passing and delivered tasks separately. Count failures when reporting requests, time and tokens per delivery. Cached input is a subset of input. Keep any task used for tuning in the regression set.

Live runs may cost money and let agents execute commands. Use a disposable environment, an explicit spending limit and the intended provider’s credentials. Keep raw transcripts and sign-in material private. Share only sanitized, reproducible observations. See [Security](../SECURITY.md).
