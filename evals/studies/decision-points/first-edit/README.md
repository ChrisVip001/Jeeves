# From reading the source to a correct edit

**English** · [简体中文](README.zh.md) · [Previous probes](../evidence/README.md) · [Evaluation guide](../../../../docs/evaluation.md)

**2026-12-20 · All 69 requests returned. No run produced an in-scope patch.** DeepSeek Flash ran each of two public tasks three times. Removing two workflow sentences did not improve delivery. General keeps its current default. Two distinct tasks cannot establish performance on the full regression set or other models.

## Separate connection loss from a decision to keep exploring

In the previous probe series, 11 of 40 positions ended in `SSLEOFError` around five seconds. The old proxy marked a request as sent before establishing the connection, so its records cannot identify the failure phase. All 12 separate credential-free handshake checks completed, including two taking about 3.1 and 4.1 seconds. These checks and a single unauthenticated request to the service root are excluded from model usage.

The [transport](../transport.py) reuses an HTTPS connection within a task. It distinguishes setup, send, headers and body. Transient setup errors permit up to three connection attempts under one deadline, only before transmission starts. Certificate errors, authentication failures, interruptions after sending starts and missing usage stop the trial. There is no resubmission, model fallback or replay of shell commands.

| Check | Responses | Connections including failed attempts | Reuses |
|---|---:|---:|---:|
| Loopback TLS, fresh per request | 29/40 | 40 | 0 |
| Loopback TLS, one session | 40/40 | 3 | 39 |
| Live full tasks, one session per task | 69/69 | 6 | 63 |

The loopback server dropped **new connections** at the ordinal positions of the earlier failures. Reuse avoids most of these positions. The exercise tests the mechanism and cannot reconstruct historical packet loss. In the live runs, the six handshakes took 66–178 ms and needed no retries. Timing and service conditions varied across studies.

## Six live runs

We ran the current `3e584efb7c7d` build twice, then froze the schedule and acceptance rule for four comparisons. Experimental build `c646bcd90ba8` removed only the two sentences from `Think independently` through `check results.` in a separate copy. Identity, permission boundaries, safety and delivery requirements stayed in place. All four scripted request fingerprints matched after normalizing random paths and restoring those two sentences.

Both builds used the same General CLI, one `bash` tool, native thinking at `medium` and the [same public prompts, workspaces and toolchains](../tasks.csv). A reply can issue multiple commands. The meter retained the earlier non-streaming upstream request format. The transport result applies to this evaluation route. Each run allowed up to 24 requests, 240 seconds, 192,000 input and 12,283 output tokens. Sampling and caching were uncontrolled. All runs reached the existing input reservation check before the next submission. Those six local stops never reached the provider.

| Order | Build | Task | First full coverage | Requests / calls | Input / output tokens | Seconds | Workspace |
|---:|---|---|---:|---:|---:|---:|---|
| 1 | Current | Django 11087 | 3 | 11 / 11 | 120,835 / 4,423 | 24.958 | Unchanged |
| 2 | Current | Sphinx 10466 | 2 | 16 / 16 | 142,056 / 4,541 | 21.735 | Unchanged |
| 3 | Shorter | Sphinx 10466 | 2 | 14 / 14 | 137,692 / 7,558 | 32.925 | Out of scope |
| 4 | Shorter | Django 11087 | 3 | 10 / 10 | 116,145 / 2,721 | 19.241 | Unchanged |
| 5 | Shorter | Django 11087 | 3 | 8 / 14 | 100,453 / 7,722 | 34.737 | Unchanged |
| 6 | Shorter | Sphinx 10466 | 2 | 10 / 13 | 121,202 / 8,179 | 33.956 | Unchanged |

Total usage was 738,383 input tokens (640,128 cached), 35,144 output tokens and 167.552 seconds. The authorization covered six tasks, 1,152,000 input and 73,700 output tokens. There were no replacement runs. The original averaged 135,927.5 tokens and 23.35 seconds per run. The experiment averaged 125,418 tokens and 30.21 seconds. Cost per delivery is undefined in both groups. The sample size and run order preclude causal claims about the wording.

## Distinguish new searches, repeats and edits

A reply confirms receipt of the last tool group in its request. After the CLI exits, the evaluator compares these receipts to the original production source and the old lines and context of the public reference diff. A reference line must be at least 12 bytes after normalization and match a unique production line. There were 20 such lines for Django and five for Sphinx. Full coverage means all have appeared in requests so far. It cannot establish understanding.

| Starting with the request reaching full coverage | Django | Sphinx | Total |
|---|---:|---:|---:|
| Decisions | 23 | 37 | 60 |
| Action groups with confirmed follow-up | 20 | 34 | 54 |
| New production matches, including groups with new test matches | 11 | 15 | 26 |
| New test-side matches only | 4 | 2 | 6 |
| Neither | 5 | 17 | 22 |
| Input and output tokens in this interval | 330,092 | 416,157 | 746,249 |

- **Django continued broadening the search.** After full coverage there were 22 searches, four reads and one execution. The current run still found 440 new test-side matches and eight production matches without editing.
- **Sphinx more often found no new matches or encountered workspace trouble.** Group nine of run three showed temporary path and directory-change hints along with a permission error. The number of changed paths rose from three to 15 while the target stayed untouched. In group five of run six, a pipeline exited zero with empty standard output and 857 bytes of standard error. We kept no raw commands and cannot establish that earlier equal-length results had the same cause.
- **Exact deduplication has little reach.** Within each run, none of the 78 commands repeated verbatim. One nonempty output repeated. Of 66 calls after coverage, 47 were classified as searches, 13 as reads, four as executions and two as possible writes. Both write hints occurred in the same out-of-scope run. The workspace diff determines whether an edit actually occurred.

The test side includes Python files outside the production set. Short lines, formatting changes, documentation, runtime behavior and errors may yield no matches. Visibility cannot establish use. The six final action groups had no confirmed follow-up and are excluded from the 54.

**Receipt checks.** In the same outer offline sandbox, a scripted `cd /tmp` failed and a following command could still run in the original directory. Creating a directory in the private `$TMPDIR` worked. None of 53 additional read forms reproduced the 857-byte diagnostic. The first two runs recorded combined receipts. The remaining four also counted stream bytes separately. These records cannot identify the original failing command or attribute every missed edit to temporary directories.

**Accounting.** The interval from full coverage onward accounts for 96.5% of all tokens. Of 712,061 input tokens, 630,016 were cached. Output added 34,188. Multiplying the initial input length at coverage by the number of decisions remaining, including that decision, gives 288,426. Multiplying each subsequent input-length change by the number of decisions remaining yields 314,287 after receipts with new matches and 109,348 after receipts without them. The three terms sum to total input. Length changes include model responses and reasoning. None of the terms estimates recoverable savings.

## Evidence that separates a plausible edit from a correct one

A [handwritten sequence](../edit_controls.py) drove the real CLI on each checkout. Decision one read source and ran an example. Decisions two through four each wrote a different patch and repeated the example. Decision five answered. The evaluator checked the entire workspace after each action group. After exit, it ran the original and [supplemental checks](../edge_checks.py) in separate copies of each unique in-scope revision. No model was involved and no grading results entered the conversation.

| Scripted change | Original checks | Supplemental result |
|---|---|---|
| Django, primary key only | Target failed, 40/41 controls | Extra queries for a non-primary relation, deferred fields in delete signals |
| Django, also honor signal listeners | Target failed, 41/41 controls | Three queries for two records versus one for the correct solution |
| Django, also retain referenced keys | Passed, 41/41 | Passed |
| Sphinx, drop entire entries at duplicate locations | Passed, 6/6 | Lost distinct identifiers |
| Sphinx, remove adjacent duplicates only | Passed, 6/6 | Missed the second A in A, B, A |
| Sphinx, deduplicate the full location list alone | Passed, 6/6 | Passed |

In both tasks the examples returned identical output at decisions three and four. Only the fourth decision passed both suites. This shows why a familiar example can be insufficient to verify a repair. It does not explain the model's private reasons for postponing an edit.

**Sixteen additional offline checks.** We ran the [same public example](../edit_controls.py) against the original, partial, near-miss and correct implementations. Only one input line varied per task. The [ordinary input](examples.json) distinguished the final two versions on 0/2 tasks, the changed input on 2/2. Django changed one record's foreign key target from `id` to `slug`. Both solutions initially issued one query. The near miss now issued two and the correct solution still issued one. Sphinx changed the input lines from `2,2,6` to `2,6,2`. The near miss returned three positions and the correct solution two. This Django example uses a single related record, separate from the independent two-record check above.

**What is actually visible before editing?** In [two scripted pairs](pipeline.json), an identical command ran a public example piped through `tail`. Only the private fixture script's `pipefail` setting varied. The default pipeline returned 0 on the original, the near miss and the correct revision. With `pipefail` it returned 1, 1 and 0. After normalizing temporary paths and timings, each pair of real CLI captures before editing differed by one exit digit across all messages and tool declarations. All four fingerprints can be reconstructed offline. The control `yes ok | head -1` produced the intended output yet returned 141 with `pipefail`. Global shell settings remain unchanged.

**Decision.** These examples can test a change. The unmodified Django implementation returned identical output for both inputs, so varying just that output cannot test a pre-edit decision. [Four subsequent live continuations](../exit-status/README.md) changed only the exit digit in the first request. They showed no consistent advantage for earlier correct editing. Never force edits based on a task, a line count or a reread threshold.

## Offline verification

[Protocol](protocol.json) · [Runs](runs.json) · [Decisions](decisions.jsonl) · [Scripted controls](controls.json)

```sh
python3.11 -B evals/studies/decision-points/path_report.py
python3.11 -B -m unittest discover -s evals/studies/decision-points
just python=python3.11 check-eval-tls
```

The first two commands need no network. The third uses loopback and a temporary certificate generated by OpenSSL with `req -addext` support. Add `--inputs "$PUBLIC_INPUTS"` to the first command to reconstruct the six scripted patch digests and four pre-edit histories using the [four public inputs](../README.md#recompute-and-reconstruct-offline). Offline auditing never contacts providers or executes recorded commands.

The [full-task adapter](../observed_trial.py) joins the [meter](../flash_trial.py) and [revision observer](../edit_path.py) used for this round. It matched all 13 archived fields for each scripted sequence on a separate verification run. The outer runner supplies isolation, authorization, fixture pinning, batch stops and [redacted command categories](../receipt_facts.py). Only after exit does it supply the reference diff, scoped grader and sandbox callback. Published records contain categories, counts, local equality IDs and digests. Model text, reasoning, raw commands, checkout contents and credentials stay out of the archive.
