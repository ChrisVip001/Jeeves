# DeepSeek Flash six-task regression baseline

[简体中文](README.zh.md) · [Evaluation guide](../../../../docs/evaluation.md) · [Summary](summary.csv) · [Trials](results.csv) · [Requests](requests.csv) · [Protocol](protocol.json)

**Use the 2026-12-21 `jeeves-after` arm for future comparisons.** The measured source was `738a2f00` plus local changes. A subsequent locked offline release build at `66c8eb21c3d15876f7f237c2cc342d370221213b` matched the CLI byte for byte. Its SHA-256 is `1225ae87e3d9c1351526b35340327888cd38186f15019aeccc342ea3daf355be`. The `base_commit` field in `protocol.json` identifies the earlier control. Keep new trials separate.

## Six tasks and verification

| Arm | Accepted / delivered | Requests | Tools proposed / started | Uncached input | Output | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| Earlier Jeeves | 5 / 5 | 74 | 69 / 69 | 62,661 | 24,922 | 680,863 | 215.621 |
| **Jeeves baseline** | **5 / 5** | **55** | **51 / 50** | **54,862** | **23,766** | **403,876** | **178.211** |
| FreeHand 0.1.6 | 4 / 4 | 53 | 49 / 49 | 73,495 | 16,560 | 514,503 | 126.768 |
| Pi 1.5.0 | 5 / 5 | 54 | 75 / 75 | 79,924 | 21,477 | 625,817 | 155.719 |

One trial per task and arm in rotating serial order, with native headless CLIs, isolated workspaces, identical public sources, prompts, Python tools and sandbox policy. The relay sent `deepseek-flash` with thinking enabled and `medium`. Each trial allowed 24 requests, 192,000 input tokens, 12,283 output tokens and 240 seconds. For unchanged tools and message prefixes, reserve the previous measured input plus new bytes and a 1,024 margin. Otherwise reserve full request bytes plus the margin. Count reported usage in full every time. Elapsed time includes failures and excludes staging and independent grading. All 24 trials and 236 replies are included without replacement.

Acceptance requires in-scope production changes, a passing target and all regressions on a clean copy. Delivery also requires normal CLI termination with a nonempty answer. All arms missed Django 11087. FreeHand also missed Sphinx 10466. Compare gains and losses by task before comparing all six and the common deliveries. One sample per public task cannot establish generalization.

Verify offline from the repo root. The second command compares another arm with the baseline. Substitute a directory and arm with the same protocol. The verifier checks the manifest, key settings, usage and timing identities. It makes no model calls and does not rerun tests. Check the candidate build, real entry point, sandbox and grader changes separately.

```sh
study=evals/cross-agent/studies/flash-paired-20261221
python3.11 -B "$study/verify.py"
python3.11 -B "$study/verify.py" --compare "$study" --arm freehand
```

## Why FreeHand finished the four common deliveries sooner

Both products produced identical final production paths and bytes on each task. Jeeves took 102.558 seconds and FreeHand 52.110. Deltas are Jeeves minus FreeHand. Model time covers connection setup through the complete response. Other time includes CLI, commands, workspace and storage.

| Task | Requests J / F | Seconds J / F | Model delta | Other delta | Total delta |
|---|---:|---:|---:|---:|---:|
| pytest 10081 | 9 / 11 | 29.179 / 23.534 | +7.359 | −1.714 | +5.645 |
| Django 11133 | 11 / 7 | 25.312 / 10.242 | +9.234 | +5.836 | +15.070 |
| Django 11119 | 8 / 5 | 21.127 / 6.059 | +8.403 | +6.665 | +15.068 |
| SymPy 13647 | 11 / 6 | 26.940 / 12.275 | +10.749 | +3.916 | +14.665 |
| Total | 39 / 29 | 102.558 / 52.110 | +35.745 | +14.703 | +50.448 |

- **Model waits explain 70.9% of the gap.** Model time was 73.340 / 37.595 seconds. Replies proposing tools took 67.560 / 31.244 seconds. Final replies took 5.780 / 6.351 seconds. Shorter final messages would address little of this gap.
- **Request count and latency differ.** For each task multiply the count difference by the mean of the two per-request times. Multiply the per-request time difference by the mean count. These terms sum to the exact model-time difference. They total 11.391 and 24.354 seconds across tasks. This arithmetic cannot establish independent causal savings. On pytest, Jeeves issued two fewer requests and still waited 7.359 seconds longer.
- **The gap starts before tool feedback.** First requests totaled 4,371 / 271 input / output tokens for Jeeves and 4,940 / 362 for FreeHand. They took 7.458 and 2.637 seconds respectively. [Connection setup](connections.csv) differed by just 8 ms. The relay buffered full replies, so time to first token, queueing, reasoning and generation cannot be separated. Rotating order cannot eliminate service variation.
- **Average input size was similar.** Input per request was 5,210 / 5,232. Uncached input totaled 26,953 / 27,059 and cached input 176,256 / 124,672. Cached prefixes account for almost all 51,478 additional input tokens. Neither product proposed multiple calls in one reply. All 35 / 25 follow-ups retained the previous messages and tools. There is no evidence of history rewriting saving turns.
- **Identify the additional actions.** Jeeves used 4, 3 and 5 more requests on the Django tasks and SymPy, and 2 fewer on pytest. SymPy reply 7 used `replace` with a confirmed edit, followed by three tool proposals and the final answer. Ten calls were proposed and nine started. The archive lacks raw commands and intermediate revisions. It cannot identify duplicate reads, failed checks, avoidable verification or the first correct revision.

## Local cost with fixed commands

[32 offline measurements](local.csv) are separate from the paid runs. The same CLIs and fixtures ran in fresh directories and sessions with alternating order. Each cell is the median of four runs. Scripted replies ran head, wc, sed, tail, appended a newline, then ran wc, head and tail on the same file before answering. Timers cover launch to first local request, eight command round trips, then shutdown. Git Trace2 time counts top-level processes to avoid double counting children. After one cleanup interruption, completed rows were retained and missing rows filled in. No live trial was repeated.

| Workspace | Files | Before first request J / F (s) | Total J / F (s) | Jeeves Git (s) |
|---|---:|---:|---:|---:|
| pytest | 571 | 0.50 / 0.81 | 0.70 / 1.91 | 0.46 |
| Django 11133 | 6,067 | 5.10 / 0.83 | 5.66 / 1.92 | 5.19 |
| Django 11119 | 6,069 | 5.14 / 0.79 | 5.69 / 1.89 | 5.22 |
| SymPy | 1,507 | 1.24 / 0.81 | 1.49 / 1.98 | 1.20 |

Jeeves creates a [snapshot](../../../../jeeves/src/workbench/snapshot.rs) [before the first request](../../../../jeeves/src/workbench/turn.rs). The Django copies had no project Git objects to borrow. Git add and commit across the turn took about 3.4 and 1.6 seconds respectively. Eight light command round trips took about 0.11 seconds in Jeeves and 1.03 in FreeHand on Django. This identifies a cold-start cost. It cannot price individual commands in the live runs. On SymPy even the order of finish changed.

## What to borrow

All 80 files of the measured FreeHand source matched `src/freehand` at `e4bfb390e25f8eba3b4c84c55d342aa4ec1b617c`. Priorities for follow-up work are below.

1. **Locate avoidable decisions.** Reuse the [revision observer](../../../studies/decision-points/observed_trial.py) outside the agent. Record fresh evidence, repeated results, command timing, test startup failures and final replies. Grade distinct revisions only after exit. Separate location to first change, faulty change to repair, and first pass to delivery. Pair correct and faulty starting patches with matched evidence to test stopping and repair together. Keep all six as the primary cohort.
2. **Make one action informative.** Borrow the single Bash interface, explicit completion semantics and concise feedback in FreeHand's `prompt.md` and `runtime/agent.py`. The model can group independent reads and chain dependent checks with `&&`. Provide changed locations, check status and focused diagnostics when they remove a follow-up question. Leave sufficiency to the model. Isolate status feedback in evaluation. Avoid mandatory batching, reasoning truncation and forced completion. These four tasks cannot establish a gain from status lines or editable history.
3. **Overlap independent work.** FreeHand's measured `ui.py::run_headless` bypasses interactive undo snapshots. Its interactive `checkpoint_async` and `tools_gate` are relevant examples. Jeeves could establish ownership and essential environment facts, then overlap the first request with snapshot creation. Gate commands and writable hooks on the checkpoint, preserving cancellation, failure, recovery and undo semantics. Both Django first requests together took just 1.933 seconds. Overlap alone cannot hide roughly ten seconds of snapshot work. Reduce duplicate work on initial capture as well.
4. **Measure service latency separately.** Alternate order within task, recording first and last response chunks, reported reasoning usage and cache hits. Treat streaming instrumentation as a distinct experiment and keep this protocol frozen. Track whether request count and per-request time both fall on matched tasks.
