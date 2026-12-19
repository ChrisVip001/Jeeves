# Execution efficiency on six repository tasks

[简体中文](README.zh.md) · [Trials](trials.csv) · [Requests](steps.csv) · [Decision traces](../decision-traces/README.md)

2026-12-17. **On ten matched valid tasks, the current build independently resolved one more task and used 12 fewer requests and 53,000 fewer tokens. Completed deliveries fell by one because three passing candidates stopped at the input reservation.** One observation per cell; two DeepSeek runs ended with an unmetered provider disconnect and are excluded from matched totals.

## Change

The build `70ed97c1` keeps the single command tool and the 16 KiB complete-stdout window from [decision traces](../decision-traces/README.md). It changes four environment details:

- `apply_patch` requires unique hunk matches, honors `@@` anchor lines and preserves CRLF and trailing-newline state instead of applying the first match.
- The environment declaration prefers an existing `tests/runtests.py` or `runtests.py` runner, then pytest manifests (`pytest.ini`, `conftest.py`, `tests/conftest.py`, `testing/conftest.py`), before other manifest guesses. It also names `$TMPDIR` as per-command scratch.
- The host rechecks the approved tree digest while preparing a private copy and refreshes only changed regular files after a committed edit. Every actual commit and export still performs full checks.
- The shell keeps bounded UTF-8 stdout whole up to 16 KiB; other streams keep the 4 KiB head/tail preview and the raw logs.

## Matched results

| Group | Verified | Delivered | Staged | Requests | Calls | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| Previous build matched | 9/10 | 8 | 1 | 83 | 87 | 540,954 | 331.30 |
| Current build matched | 10/10 | 7 | 3 | 71 | 65 | 487,957 | 324.27 |
| Current build all starts | 10/12 | 7 | 3 | 89 | 86 | 626,203 | 601.86 |

The previous build totals use the decision-trace records for the same models and cases. The two disconnected DeepSeek trials are `code-01` and `code-11`; each kept a trace with one unmetered request and has no independent grade.

- **GPT-6.2-sol** passed and delivered the same six-task set as before: six verified, five delivered, one staged at `input_reserve`. It used 34 requests, 29 calls and 176,997 tokens. First-edit request numbers were unchanged for all six tasks.
- **DeepSeek Flash** completed four tasks (`code-06`, `code-12`, `code-14`, `code-17`): all four passed independently; `code-12` and `code-14` delivered, while `code-06` and `code-17` staged at `input_reserve`. The earlier build left `code-06` unchanged; this build edited and passed it. `code-11` disconnected in both builds before grading.
- **New signals.** Across twelve starts, recorded test commands totaled 18. Outputs were classified as three startup errors, two assertion failures, eight passing summaries and five other results. No identical successful summary recurred after an unchanged green check (`repeat_summary = 0`). `$TMPDIR` appeared in four proposed commands, all in the disconnected DeepSeek `code-01` run. The new `runtests.py` hint appeared in five Django-task commands across both models; Django tasks still used the repository runner.
- **Costs and limits.** Three passing candidates stopped at the external input reservation (`DeepSeek code-06`, `DeepSeek code-17`, `GPT code-11`). No scope rejection occurred. The two DeepSeek connections ended with `RemoteDisconnected` after serving one unmetered request; those trials are incomplete rather than incorrect patches.

## Conditions and reproduction

Run `python3.11 -B evals/cross-agent/repository_results.py` to audit coverage, case fingerprints, request order, usage, edit alignment and the new per-request signal counts. All 12 starts used the production adapter and independent grading on public fixtures. Existing blank and reference calibration records for the six tasks were checked before scoring: blank patches failed and reference patches passed. Each task allowed up to 24 requests, 192,000 input and 12,288 output tokens with `medium` reasoning.

This round ran General in its trusted-shell product mode and omitted the harness's outer macOS Seatbelt wrapper because the executing terminal could not apply nested sandbox profiles. The earlier decision-trace runs used their outer sandbox. That difference, the two provider disconnects and single observations mean the comparison is exploratory; it does not isolate the four environment changes or establish causation. Only the first request in each trial was protected by a fixed prompt and initial-tree fingerprint; later model decisions can vary.

- `trials.csv` lists one row per model and task. `steps.csv` preserves per-request counts, source visibility, test signal classes and command flags. Published records omit commands, source, conversations, credentials and raw output.
- `startup`, `failure`, `summary` and `other` classify observable test command output. They can be misled by model text or test names; they are diagnostic counts, not acceptance decisions. Only independent grading determines `passed`, and only successful export and normal completion determine `delivered`.
