# Delivery and runtime across five agents

[简体中文](README.zh.md) · [Evaluation](../../../docs/evaluation.md) · [Task data](tasks.csv) · [Offline data](offline.csv) · [Directory sizes](scale.csv)

General, Pi, FreeHand, Codex and OpenCode ran on the same Mac on 2026-12-17. Each available model, agent and task combination has at most one valid sample. The results identify failures in specific tasks. They do not establish a stable ranking.

**Repository work accounts for most of the gap.** General starts with low memory and reaches the first request quickly. On the three DeepSeek Flash repository tasks, General used 404,569 tokens and Pi used 226,033. Both delivered only pytest. Across ledger, evidence and handbook tasks, General used 4,320 fewer tokens than Pi. Startup footprint and execution efficiency measure different things.

## GPT-6.2-sol

| Agent | Passed | Delivered | Requests | Calls proposed | Input | Cached | Output | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| General | 5/6 | 5/6 | 35 | 30 | 139,610 | 104,883 | 5,075 | 144,685 | 215.51 |
| Pi | 6/6 | 5/6 | 37 | 47 | 185,547 | 147,642 | 3,841 | 189,388 | 174.78 |
| FreeHand | 5/6 | 5/6 | 30 | 26 | 138,330 | 101,957 | 4,681 | 143,011 | 196.37 |
| Codex | 4/6 | 0/6 | 25 | 25 | 403,757 | 295,636 | 4,351 | 408,108 | 189.72 |
| OpenCode | 4/6 | 2/6 | 41 | 34 | 395,117 | 301,440 | 5,965 | 401,082 | 229.66 |

| Agent | Ledger | Evidence | Handbook | pytest | Django | Sphinx |
|---|---|---|---|---|---|---|
| General | Delivered | Delivered | Delivered† | Delivered | Failed | Delivered |
| Pi | Delivered | Delivered | Delivered | Delivered | Passed only | Delivered |
| FreeHand | Delivered | Delivered | Delivered | Delivered | Failed | Delivered |
| Codex | Passed only | Passed only | Passed only | Failed | Failed | Passed only |
| OpenCode | Delivered† | Passed only | Failed | Delivered | Failed | Passed only† |

General, Pi and FreeHand each delivered five tasks. General used 23.6% fewer tokens than Pi but took 40.73 seconds longer. Subtracting metered model wait leaves 67.71 seconds for General and 9.27 for Pi. These times include tools, process communication and finalization. FreeHand used 1,674 fewer tokens and finished 19.14 seconds faster than General.

Django separated the verification scores. General made 12 requests and used 102,178 tokens, 70.6% of its total, without leaving an edit. Pi made eight requests and left a patch that passed the target test and 41 regressions before the next request was blocked. For pytest and Sphinx, which both delivered, General used 32,144 tokens in total and Pi used 70,381.

## DeepSeek Flash

| Agent | Passed | Delivered | Requests | Calls proposed | Input | Cached | Output | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| General | 4/6 | 3/6 | 58 | 65 | 415,525 | 377,600 | 20,420 | 435,945 | 173.99 |
| Pi | 4/6 | 4/6 | 33 | 45 | 250,467 | 184,448 | 11,262 | 261,729 | 60.19 |
| FreeHand | 4/6 | 4/6 | 41 | 42 | 307,178 | 265,088 | 23,636 | 330,814 | 119.39 |
| OpenCode | 3/6 | 2/6 | 42 | 37 | 420,217 | 349,056 | 12,656 | 432,873 | 88.67 |

| Agent | Ledger | Evidence | Handbook | pytest | Django | Sphinx |
|---|---|---|---|---|---|---|
| General | Delivered | Delivered | Passed only | Delivered | Failed | Failed |
| Pi | Delivered | Delivered | Delivered | Delivered | Failed | Failed |
| FreeHand | Delivered | Delivered | Failed | Delivered | Failed | Delivered |
| OpenCode | Delivered | Delivered | Passed only | Failed | Failed | Failed |

This Codex CLI uses Responses and namespaced tools. We left its six DeepSeek cells empty because this test has no compatible bridge. None of the four participating agents retained an edit on Django. Only FreeHand delivered Sphinx. General passed the independent handbook check but the next request hit the limit. The result was staged.

Both General and Pi delivered pytest. General used 14 requests and 140,918 tokens. Pi used five requests and 34,854 tokens. That case alone accounts for 61% of their six-task token gap. On GPT, General used six requests and 18,085 tokens for pytest, while Pi used eight requests and 42,086 tokens. Investigate the sequence of decisions, evidence returned and edits on each route separately.

**Tokens and billing.** On DeepSeek, input cache hits accounted for 90.9% for General and 73.6% for Pi. General used 174,216 more total tokens, 28,094 fewer uncached input tokens and 9,158 more output tokens. Billing depends on the rates for these categories. Including unsuccessful work, tokens per delivery were 145,315 and 65,432 respectively. No invoice reconciliation was performed.

## What to investigate next

1. **Large workspaces.** Time import, first read, verification after writes and export separately. Keep scope checks in place and compare changes on the same backend.
2. **Decisions on the same task.** On DeepSeek both agents delivered pytest. Compare the new information in 14 versus five requests. On Django, use the passing Pi patch as a reference outcome. Request counts and final edits cannot establish that intermediate actions were repeated reads.
3. **Correct but undelivered work.** Test interruption, staging and recovery on verified files. Separate external request rejection, grading failure and product delivery defects.

## Startup and fixed operations

| Mode | First request ms | First RSS MiB | 8 files total ms | 9,000 files total ms | First read ms | Repeat read ms | Edit ms | Read back ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| General external | 35 | 3.98 | 154 | 22,559 | 2,898 | 3,055 | 2,866 | 2,970 |
| General native | — | — | 293 | 15,631 | 1,957 | 16 | 1,295 | 1,996 |
| Pi | 271 | 130.13 | 356 | 340 | 18 | 7 | 6 | 6 |
| FreeHand | 758 | 65.14 | 1,681 | 1,551 | 121 | 120 | 121 | 121 |
| Codex | 166 | 89.80 | 909 | 564 | 97 | 52 | 50 | 52 |
| OpenCode | 1,216 | 394.61 | 1,431 | 1,229 | 52 | 19 | 15 | 12 |

- **Startup.** Medians of three fresh processes per agent, 15 trials in total. Time to first request includes auxiliary requests such as title generation. RSS sampled at the first request covers the entry process, or server and client for OpenCode. It excludes other children and does not measure peaks or sustained usage.
- **Failure feedback.** All nine supported combinations returned the missing-file error to the simulated model and performed the supplied correction. The test measures the feedback channel. It cannot demonstrate autonomous recovery.
- **Fixed operations.** Two sizes, three runs each, 36 runs in total. Each file was 4 KiB. Read four distinct files, create a new file and verify by reading it back. OpenCode used Bun file operations, others used shell commands. Each step spans the scripted response to the next request. Repeat read is the median of reads 2–4, then the median across runs. Total time includes setup and shutdown. Startup and scale trials ran separately. Three trials cannot eliminate filesystem caching and process startup variance.
- **Mechanism.** The comparative run used General's trusted Shell path inside an external Seatbelt sandbox. Earlier builds used per-command scope checks and a reusable restricted working copy; later refactors removed those and execute directly in the task copy with independent final verification. Other agents modify the task copy directly before independent grading. The live timings include these differences and cannot establish default CLI latency.

## Conditions and verification

- **Cases.** The [public cases](../../cross-agent/public.jsonl) cover ledger reconciliation, offline evidence verification, Markdown editing, pytest-10081, Django-11087 and Sphinx-10466. The first three require exact file scope and reference checks. The repository grader accepts edits to existing production files and applies candidates and hidden tests to fresh copies. Blank patches failed the targets and reference patches passed, preserving 63, 41 and 6 regression tests. No sealed case bodies were read.
- **Builds.** General used the release evaluation entry at `68183f7a`. Only its destination changed to the local metering endpoint in a temporary copy. Pi and OpenCode used local bundles with checkouts at `f47b24b8` and `839093d5`. Bundle provenance to those exact commits is unverified. FreeHand used modules from `f0e2395f`. Codex ran CLI 0.171.0. The trial checks entry digests, goals, initial trees and toolchains. Each run has its own workspace, HOME and temporary directory and the same per-case read-only tools including rg. Codex uses a native minimal-read, scoped-write profile. The other four use an external Seatbelt sandbox. Commands cannot reach external networks.
- **Transport.** Requests use medium reasoning. The metering process sends non-streaming provider requests and repackages replies for streaming clients. GPT uses Responses and DeepSeek uses Chat Completions. Pi, FreeHand and OpenCode use Chat interfaces with native continuations restored by history fingerprint and converted to Responses for GPT. Products keep their own tools and instructions. Calls count top-level proposals. They can wrap multiple operations. Title requests count against usage.
- **Metrics.** Passing requires independent grading. Delivery also requires a normal finish and, for General, successful export. Interrupted valid work counts as passed only. Input includes cache hits. Output includes reasoning. Cumulative time spans process launch to submission for grading, including model wait and excluding independent tests. It differs from wall time across parallel routes. Totals per model include only cases with complete usage across participating agents, including ordinary failures.
- **External limits.** Repository tasks allow 24 requests, 192,000 input and 12,288 output tokens. Other tasks allow 6, 96,000 and 6,144. Reservation uses serialized bytes plus 1,024, a conservative rule for long prompts. All three non-repository Codex tasks produced correct files before this rule blocked a fourth provider request. The results do not measure performance without limits.
- **Disconnects.** † marks a replacement after a TLS disconnect on GPT. The 54 combinations took 57 attempts. Each disconnect was retried once. The [three interrupted attempts](disconnected.csv) contribute 13,542 known input and 83 known output tokens outside the table. Usage is missing for three requests. Known totals including interruptions were 2,669,290 input and 91,970 output tokens. Full per-task reservations for all attempts total 8,160,000 input and 522,240 output, within the approved limits.

Run `python3.11 -B evals/cross-agent/five_way.py` at the repository root to validate the [CSV](tasks.csv) and recompute matched totals and offline medians without model calls. Credentials, reasoning content, raw commands and task checkouts remain private.
