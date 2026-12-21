# P0–P3 regression on six public DeepSeek Flash tasks

[简体中文](README.zh.md) · [Totals](summary.csv) · [Trials](results.csv) · [Requests](requests.csv) · [Actions](actions.csv) · [Timing](timing.csv) · [Baseline](../flash-paired-20261221/README.md)

**Keep the baseline.** The four fixed tasks took fewer requests and less time. Over all six, the candidate lost one delivery and used 27.64% more tokens. The offline control supports faster cold starts. The live sample does not establish an overall improvement in decision efficiency.

The 2026-12-21 release build used the working tree based on `66c8eb21`. The measured CLI and the locally checked release binary were byte-identical, SHA-256 `2bccaaa3c5de0cc11c32d789234057ec46589fa8c91b84b5cf37d5d92dcd27ff`. The [protocol](protocol.json) records modified source hashes, compiler, task fixtures, tools and runner fingerprints. All 57 submitted requests have responses and usage. All trials count. No scope violations were observed.

## Six-task goals

| Metric | Baseline | Candidate | Goal | Outcome |
|---|---:|---:|---:|---|
| Independent passes | 5/6 | 5/6 | | Same |
| Deliveries | 5/6 | 4/6 | ≥5/6 | Short by 1 |
| Model requests | 55 | 57 | ≤45 | 12 over |
| Proposed / started tools | 51 / 50 | 58 / 58 | ≤42 starts | 16 over |
| Input (cached / uncached) | 380,110 (325,248 / 54,862) | 494,133 (430,464 / 63,669) | | Up 114,023 |
| Output | 23,766 | 21,376 | | Down 2,390 |
| Total tokens | 403,876 | 515,509 | ≤350,000 | 165,509 over |
| Seconds (model / other) | 178.211 (136.685 / 41.526) | 130.546 (93.828 / 36.718) | ≤145 | Met |

Including failures, tokens per delivery rose from 80,775 to 128,877. Seconds per delivery fell from 35.64 to 32.64. Model wait accounts for 42.857 of the 47.665 seconds saved. Service latency varies over time, limiting attribution to code. About 4.124 seconds of in-run workspace scans remain in the totals.

## Per-task changes

The baseline is on the left. The last column identifies the candidate replies producing the first observable edit and the first independently passing revision. Each group is observed once.

| Task | Delivered | Requests | Tool starts | Tokens | Seconds | Edit / pass |
|---|---|---:|---:|---:|---:|---:|
| pytest 10081 | yes → yes | 9 → 9 | 8 → 13 | 62,900 → 63,855 | 29.179 → 14.121 | 7 / 7 |
| Django 11087 | no → no | 9 → 13 | 8 → 13 | 130,863 → 183,174 | 57.622 → 45.601 | none |
| Sphinx 10466 | yes → no | 7 → 14 | 8 → 14 | 61,622 → 187,100 | 18.031 → 40.171 | 11 / 11 |
| Django 11133 | yes → yes | 11 → 5 | 10 → 4 | 60,890 → 22,575 | 25.312 → 8.095 | 4 / 4 |
| Django 11119 | yes → yes | 8 → 8 | 7 → 7 | 26,823 → 26,896 | 21.127 → 11.184 | 6 / 6 |
| SymPy 13647 | yes → yes | 11 → 8 | 9 → 7 | 60,778 → 31,909 | 26.940 → 11.374 | 6 / 6 |

### Why the four fixed tasks ran faster

The original code-01, 12, 14 and 17 still delivered 4/4. Requests fell from 39 to **30** (goal ≤30), starts from 34 to 31, tokens from 211,391 to 145,235 and time from 102.558 to **44.774 seconds** (goal ≤65). The previous FreeHand sample used 29 requests, 25 starts, 158,216 tokens and 52.110 seconds. Pi used 33, 41, 305,243 and 71.744 seconds. The candidate ran later without interleaved peers, so this cannot rank long-term speed.

- Django 11133 and SymPy account for all nine fewer requests. All five multi-call replies occurred on pytest, where requests stayed flat and starts rose by five. Batching frequency alone is a poor goal.
- Model wait fell by 42.339 seconds. Per task, multiplying the request difference by mean latency and the latency difference by mean request count attributes 11.366 and 30.973 seconds respectively. This is an arithmetic decomposition. Other time fell by 15.445 seconds.
- The [offline control](local.csv) uses the same eight commands, four fresh runs per task and medians. On the two Django tasks, first requests arrived after 0.058 / 0.053 seconds versus 5.101 / 5.138 seconds. Total times fell from 5.664 / 5.686 to 2.470 / 2.413 seconds. pytest fell from 0.699 to 0.433 seconds and SymPy from 1.488 to 0.967 seconds. Commands still wait for the snapshot.

### Why the full sample missed its goals

The two undelivered tasks used **370,274 tokens**, more than the entire six-task goal. Their increase of 177,789 outweighed savings of 66,156 on the other four. They also used 12,102 of 14,893 reasoning tokens. All five tasks with observable edits passed on their first revision.

1. **Django 11087 stopped before making an edit.** Request 3 already showed all 20 identifiable reference lines. Six of the ten later requests showed no new source or test line matches. Action 12 took 8.477 seconds. Input reached 175,757 and the next reserve of 26,006 exceeded the remaining allowance under 192,000. Seeing relevant text does not imply understanding the fix.
2. **Sphinx 10466 stopped after a passing edit.** Action 11 edited and ran checks with six passes visible. Independent grading later confirmed the target and all six regressions. Action 12 carried a failure signal, 13 exited nonzero and 14 succeeded with no nonempty output. These used 75,500 more tokens without another revision. Input reached 179,513 and the next reserve was 32,931. Some investigation may have been justified given the failure signals. There was no final answer.
3. **Measure information gain and check scope next.** None of the 58 starts repeated a command or nonempty output exactly. None used native replace. Their behavioral benefits remain unmeasured. Prioritize decisions after relevant source is available and after a focused pass followed by an additional failure. Distinguish regressions, setup errors and unrelated failures, and retain a wrong-edit control to guard against premature completion. Independent grades are unavailable to the model.

## Implementation and checks

- **P0 measures each decision.** The [external observer](../../../studies/decision-points/public_trace.py) captures workspace changes after each group of actions, on the next request or at exit. Only after exit does the independent grader test each distinct in-scope revision on a clean copy. Identical content reuses the grade. The final workspace gets a separate grade. CLI events time actual tool starts and finishes. Commands and outputs use trial-local ordinal IDs. The relay records request arrival, response headers, first and last body bytes, and provider-reported reasoning tokens. Buffered JSON cannot measure time to the first generated token. Reasoning is included in output.
- **P1 improves the evidence returned by one action.** The [workbench](../../../../jeeves/src/workbench/env.rs) exposes one Bash tool. Independent lookups can share a reply and still execute in order. Dependent checks can use `&&`. Native `replace` (historical `jeeves/src/workbench/replace.rs`) shows the complete line for one short inline substitution and up to two relevant lines on a missed match. It never retries a write. For failed commands with a truncated log and no stderr excerpt in the gap, the preview looks for diagnostics in the first 192,000 omitted bytes and samples at most 2,048 bytes. The exit code and full log remain available.
- **P2 leaves completion with the model.** The [contract](../../../../jeeves/src/workbench/contract.rs) explicitly allows a final answer once evidence suffices and retains the obligation to name unverified work. Consecutive complete nonempty inline receipts with the same exit and output get a brief repeat marker. No result is removed, no prefix changes, and the host adds no inference or forced step. [Scripted controls](../../../capabilities/run.py) apply the same edit with two different check results. One path ends in two requests and the other repairs and finishes in three. These controls verify the information and execution path only.
- **P3 reduces startup waits.** [Turn admission](../../../../jeeves/src/workbench/turn.rs) holds the workspace lease and overlaps snapshot creation with the first request. The first reply must wait before entering the kernel. A failed capture blocks commands and hooks. Missing Git retains the existing mode without file snapshots. [Snapshots](../../../../jeeves/src/workbench/snapshot.rs) try to pack objects only for workspaces without a project repository or index and with at least 512 files. Filtered, non-regular and unsafe paths bypass packing. Ordinary Git add and commit still determine the saved tree. Undo, recovery, cancellation and journal persistence remain in place.

## Scope and verification

The [protocol](protocol.json) preserves the reference panel in `tasks.order` for the baseline verifier. Only the candidate in `actual_arms` ran this time. One serial trial per public task used the [baseline](../flash-paired-20261221/README.md) model, reasoning level, prompts, sources, Python tools, sandbox, usage reserves and grading rules. No peer reruns or replacement samples. Wall time includes startup, in-run observation, model and commands. Preparation, post-exit analysis and grading are outside the clock.

Each [step](steps.csv) records incoming evidence before the reply and the workspace revision after the whole action group. Transient versions inside a group are unobserved. [Source overlap](decisions.csv) counts normalized lines unique in the original production sources that also occur as context or removed lines in the reference patch. It cannot establish model understanding. Command classifications and test signals are heuristic. [Independent grades](grades.csv) determine acceptance. Post-pass cost includes useful verification and the final answer.

Run the offline verifier from the repository root to reconcile file integrity, requests, tool starts, grades, timing and targets. It does not call a provider or execute the public repository tests again.

```sh
python3.11 -B evals/cross-agent/studies/flash-p0-p3-20261221/verify.py
```
