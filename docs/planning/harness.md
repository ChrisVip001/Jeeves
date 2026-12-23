# Execution plan after 0.2.0

[简体中文](harness.zh.md) · [Docs](../README.md) · [Evaluation](../evaluation.md)

**Use [66c8eb21](../../evals/cross-agent/studies/flash-paired-20261221/README.md) for future six-task regressions.** This plan originally started from `98da5f44`. Focus on reliable complex work in the Jeeves workbench. The model chooses when to investigate, edit and verify. Aim for a [thin harness](../architecture.md#what-makes-a-harness-thin). The kernel owns pairing and state transitions. The workbench exposes one `bash` tool with multiple calls per reply. Respect explicit model and reasoning settings. The host manages interaction, authority and evidence.

The [P0–P3 candidate study](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md) found that five first observable edits passed independent grading and four tasks delivered. Keep the [external observer](../../evals/studies/decision-points/public_trace.py), edit and failure receipts, overlapping snapshot and model work, and initial object packing for large workspaces. Git still creates the checkpoint when packing fails. Keep paired tests for delivery after a pass and repair after a failure.

The workbench uses the baseline instructions and tool description again. The model may group calls. Repeated receipts have no added marker. Next, examine why edits stall after relevant source appears and whether failures after a focused pass affect the task. Include undelivered tasks in cost totals.

## Scope

Items 1–3 address three reproduced problems. The harness covers information in 1 and 5, execution in 3 and 6, evidence in 2 and 8, recovery in 4 and authority in 7. Run the checks in 8 throughout. Allow the kernel to own shared mechanisms. Avoid supervisory models and production turn limits.

A historical build passed and delivered four of six repository tasks. Of 461 repeated source matches on the two unchanged tasks, 453 occurred at requests 9 and 10. The previous view clipped the middle of long outputs beyond six groups. Test the association. This sample predates 0.2.0.

## Priority and acceptance

| Order | Work | Evidence required | Rejection or rollback |
|---|---|---|---|
| 1 · P0 | Context | Replay a fixed window, stable history and pressure-based compaction. With room available retain the middle of result 2 at request 9. Preserve raw history, native state and pairing under pressure | Reject lost receipts or state. Simulation alone cannot establish task gains |
| 2 · P0 | Completion | CLI, Web and desktop share command, edit and verification evidence. A claim after a failed command cannot prove a check. Invalidate outdated checks | Show missing snapshots, verification gaps and uncertain effects. Never replay writes to infer outcomes |
| 3 · P0 | One command path | Retire the unused parallel environment. Keep pipes, timeouts and process cleanup. Back up and refresh obsolete local instructions | Reject a second tool, incompatible parameters or lost coverage |
| 4 · P1 | Long tasks | Measure journal growth at 10, 50, 100 and 300 commands, 100-turn sessions and 1,000-file snapshots. Optimize measured bottlenecks | Block on unconfirmed effects or corrupted records. Test restart and compatibility |
| 5 · P1 | Skills and MCP | Stable order, compact descriptions and locations, explicit body reads, existing project trust and authorization | Reject cross-project leaks, eager body loading and duplicates |
| 6 · P1 | Workbench | Exercise code, data, research, documents and files using existing previews, queues and sessions. Show artifacts and verification gaps | Preserve queued input, enforce preview roots and describe background lifetime |
| 7 · P1 | Execution boundary | Retain native behavior. Offer explicit isolation with documented filesystem, network, hook and platform limits | Refuse unavailable isolation. Test outside reads and writes, network, credentials and working files |
| 8 · P2 | Evaluation | Freeze inputs first. Separate deterministic, paid regression and unseen tasks. Grade outside the product | Report missing usage and blocked rows. Avoid attribution across incompatible builds |

## Delivery sequence

1. **0.2.1 candidate**. Pin sources, requests and evaluation. Remove obsolete instructions and the duplicate environment. Measure the baseline and retain legacy journal tests.
2. **0.2.2 candidate**. Check visibility, prefix reuse, uncached input, first useful change, repeated matches and delivery.
3. **0.2.3 candidate**. Expose execution evidence. Test failure, missing text, edits after verification, cancellation, receipt loss and restart.
4. **0.2.4 candidate**. Measure storage, streamline capability discovery and check both execution boundaries.
5. **0.3.0 candidate**. Test CLI and graphical clients on one build, including cross-domain artifacts. Register model, environment, tasks, limits and binary digest. Milestones do not publish releases.

## Four levels of evaluation

- L1 runs `just check` and `just smoke-native` for protocol, boundaries, execution and recovery.
- L2 uses loopback fixtures, fault injection, UI tests and replay to check actual model input.
- L3 keeps six familiar public tasks for regression. Score scope, target tests and specified regressions independently. Delivery also requires a final answer. Include failed attempts in time, requests and tokens per success. Report cache, failures, first changes and rereads. Never select retries by outcome.
- L4 uses new tasks withheld from tuning. Align protocol, inputs and grading to compare startup and resources with Pi, cost per success with FreeHand and complex repair performance. Sealed tasks and paid services require separate authorization.

Investigate regressions per task and keep failure traces. Reject duplicate effects, lost data and weakened permissions. Report isolation only on tested platforms. Prefer additive fields and retain the CLI exit contract.

## Implementation and adoption criteria

**Candidate status.** All eight changes are integrated. In the [six-task trial](../../evals/cross-agent/studies/harness-v1/README.md) five tasks passed independent checks and three were delivered. The previous combination scored four on each measure. Total tokens increased 15.6% and time increased 61.0%. Overall efficiency remains below the adoption target. Keep the historical combination as the comparison. No release was published.

| Item | Implementation and reproduction | Evidence |
|---|---|---|
| 1 | [Projection](../../engine/kernel/src/context.rs) · [Host](../../jeeves/src/workbench/turn.rs) | Receipt two in request nine grew from 1,643 to 14,272 characters and retained the middle. Both pressure and overflow recovered the hidden line through the log with a single write. Three equal-output replays preserved 42 receipts and 252 native state positions across 38 requests. Request bytes grew from 1,255,680 to 1,527,124 |
| 2 | [Evidence](../../jeeves/src/workbench/evidence.rs) · [Usage](../local-execution.md) | Covered answers, command failures, missing snapshots, blank replies, rejection after a write and restart. A 0.2.0 session resumed without inheriting an invented check |
| 3 | [Process execution](../../environments/digital/src/shell.rs) · [Dependency rules](../../scripts/layout.py) | Removed the alternate environment. Native instructions and the single `bash` interface remain unchanged. Rust including tests shrank by 1,159 lines in the previous iteration. Line count is descriptive only. Obsolete machine-local instructions were backed up and refreshed outside version control |
| 4 | [Journal](../../jeeves/src/workbench/recovery.rs) | Covered durable writes, crashes, truncation, replacement and legacy records. Progress now appends while retaining support for previous sessions |
| 5 | [Skill assembly](../../jeeves/src/workbench/instructions.rs) | Checked precedence, nested trust, symlinks, bounded descriptions, explicit reads and MCP correction |
| 6 | [Browser tests](../../clients/web/tests/general-ui.cjs) · [Artifact checks](../../evals/capabilities/run.py) | Chromium exercised the local service, narrow layouts, queues, interruption, restore, checks, preview boundaries and isolation. Cross-domain artifacts used scripted decisions |
| 7 | [Execution boundary](../../jeeves/src/workbench/shell.rs) · [Security](../../SECURITY.md) | On macOS tested workspace writes, read-only logs, network denial and out-of-scope paths. Linux rejected unavailable isolation. Native remains the default |
| 8 | [Evaluation](../evaluation.md) · [Steps](../../evals/cross-agent/studies/harness-v1/steps.csv) | CI runs `just check-harness`. One paid attempt per task, usage reported for all 72 forwarded requests. No new held-out trials, other models or competitors |

### Long tasks and build cost

Run `cargo test --offline --locked --release -p jeeves --lib -- --ignored --test-threads=1 --nocapture`. These are single measurements on one Mac with 4,096 characters per simulated output. Cumulative bytes count the progress payloads written. They differ from the storage occupied at rest. Timings depend on machine load.

| Commands | Previous bytes | Candidate bytes | Write ms (before → after) | Load µs (before → after) |
|---:|---:|---:|---:|---:|
| 10 | 418,852 | 42,527 | 114 → 57 | 102 → 345 |
| 50 | 10,443,972 | 212,487 | 572 → 260 | 389 → 982 |
| 100 | 41,762,874 | 424,939 | 1,199 → 513 | 423 → 548 |
| 300 | 375,829,074 | 1,275,139 | 3,885 → 1,595 | 971 → 2,380 |

A 100-turn session grew from 236,832 to 236,849 bytes. Median time across nine 1,000-file snapshot pairs went from 37.34 to 42.46 ms with changes and 15.48 to 19.02 ms without. We retained the snapshot strategy and observed no speedup. Only CLI release builds use a single code generation unit to avoid duplicate large asynchronous entry points. Default macOS release size went from 11,856,896 to 10,604,560 bytes. Applying the same setting to the old build gave 10,575,440 bytes, 29,120 smaller than the candidate.

### Next decision

1. Use offline replay to distinguish repairs, broader testing and redundant checks after the first SymPy edit. In a future trial capture command durations, exit categories and change indicators without command text. Group timings alone cannot justify skipping verification.
2. Separate the missing Django 11087 edit from the undelivered Sphinx patch. Hold the single tool, external limits and task instructions fixed. Avoid rules that force an edit or stop based on a task ID or command name.
3. Measure independent passes and deliveries over matched repeated runs. Count failures when comparing cost per delivery. Declining delivery rules out an overall efficiency claim. After public regressions, test generalization on independently frozen unseen tasks.

## Thin harness review

**2026-12-19 · Four stages implemented and tested with a loopback provider.** The workspace is consolidated into seven packages. The workbench declares one `bash` action and accepts multiple calls per reply. The model chooses what to read, edit and verify and when to answer. The host controls permissions, processes and recovery. No supervisor model or new top-level harness package is involved.

### Reproduction and acceptance

The original nine Harness cases missed the following boundaries on `e507c9a9`. The [offline suite](../../evals/capabilities/run.py) adds five cases. They inspect actual requests, executions and persisted files using the CLI, a local Web service, disposable workspaces and scripted replies.

| Case | Finding at review | Current assertion |
|---|---|---|
| `window_settings` | An 8,192-token window caused two extra summaries with proactive summarization disabled. The per-model threshold was ignored | Three short turns make 3 answer requests and no summary requests for both disabled and automatic thresholds. A threshold of 1 only for this model yields 3 answers and 2 summaries |
| `summary_requests` | Request projection and proactive summarization used different pressure rules | Shorten the older recoverable output first and retain the latest group. If a proactive summary fails and the provider rejects the input, never request the same summary twice in one turn |
| `interrupted_evidence` | An interruption after both receipts of `exit 7` and `printf ok` lost one failure in the restarted view | Both copies show 2 commands and 1 failure. The normal session makes 2 model requests. The interrupted copy has unknown verification and cannot replay the work |
| `context_integrity` | Summaries built from the display transcript could bring back local commands and edited content | Reject mismatched receipts and invalid partial deletions. Editing the second call preserves native pairs. Neither the summary request nor retained messages contain `!!` output or replaced arguments |
| `optional_requests` | The default switch appeared on without a turn key. The endpoint returned only an array | Default off, with fresh consent for legacy defaults. Only later completed replies get a key. Stale keys, cancellation, refresh and restart cannot cause duplicate requests. Suggestion usage is counted separately |

### Order and ownership

1. **P0 · Context pressure.** [Configuration](../../jeeves/src/workbench/config.rs) resolves overrides for the routed `provider/model`. [Context](../../engine/kernel/src/context.rs) computes headroom, input room and the proactive threshold together. Keep the newest group, errors and previews whose backing log is missing. Explicit summaries and recovery from a real rejection remain available.
2. **P0 · Command outcomes.** The [environment](../../jeeves/src/workbench/env.rs) produces typed results. The [journal](../../jeeves/src/workbench/recovery.rs) writes intent and matching receipts in sequence. Only legacy records use old output headers to recover status. Ambiguous results remain unknown. [Workbench delivery](../../jeeves/src/workbench/delivery.rs) distinguishes answers, failures, unresolved effects and verification. The [host](../../jeeves/src/workbench/evidence.rs) compares file revisions.
3. **P1 · Shared state.** [AgentState](../../engine/kernel/src/state.rs) owns input, checked edits, complete exchange removal and checkpoint prefix restoration. The [loop](../../engine/kernel/src/loop.rs) pairs groups and handles cancellation between decisions. The [workbench command journal](../../jeeves/src/workbench/recovery.rs) keeps command intents and receipts paired, retaining authority and cancellation checks. [Adapters](../../engine/models/src/history.rs) keep native replay fields consistent after edits.
4. **P2 · Host and optional requests.** [GeneralHost](../../jeeves/src/workbench/mod.rs) remains the public entry point. Separate modules own [connections](../../jeeves/src/workbench/connections.rs), [sessions and queues](../../jeeves/src/workbench/session.rs), [workspaces](../../jeeves/src/workbench/workspace.rs), [context](../../jeeves/src/workbench/context.rs) and [suggestions](../../jeeves/src/workbench/suggestions.rs). [Turn execution](../../jeeves/src/workbench/turn.rs) reuses the kernel loop. Suggestions use recent model-visible conversation text and fill the draft only when accepted.

### Verification limits

Run `just check`, `just smoke-native`, `just check-harness` and `just check-ui`. The full offline suite has 25 cases, including 18 Harness cases. Browser tests require local Playwright. A separate upgrade check used temporary conversations from the older binary to test continuation, branching at an old checkpoint and reopening the result with the old binary.

### From locating code to delivery

[One live round](../evaluation-history.md) missed the goals of delivering more tasks or using fewer tokens per delivery. These checks cover four changes.

1. **Location.** [Log previews](../../environments/digital/src/lib.rs) factor consecutive paths and keep the raw log. Across six fixed public repository searches, visible locations rose from 532 to 1,598. Complete lines rose only from 530 to 534. Middle line numbers cannot replace the source text.
2. **Grouped calls.** The [kernel](../../engine/kernel/src/loop.rs) checks the group before dispatch and pairs each rejected call with its reason. The live model produced 11 multi-call replies. All 83 calls received ordered receipts, with pairing and native reasoning state intact across 69 follow-ups. The older build could also execute valid groups. One round cannot explain the change in grouping.
3. **Verification.** [Explicit checks](../../jeeves/src/workbench/evidence.rs) pin the revision and validate it again under ownership. Long output reports byte ranges and can show a clipped stderr sample. Split testing by source revision before judging whether long checks are redundant.
4. **Delivery.** When inference fails on a saved turn, the [CLI](../../clients/cli/src/main.rs) returns that turn's evidence and reported usage with a nonzero exit code. All three undelivered tasks retained their records. Count independent acceptance, command success and a final reply separately.

On Django 11087 and Sphinx the third request already contained all uniquely matchable source lines from the original side and context of the reference changes, 20 and 5 respectively. Matching ran after the process exited. The reference patch never entered the requests. Neither task produced a source change. Next, measure interactions from relevant context to first edit, and check the scope of tests between revisions. Keep one tool and the original instructions. Avoid replaying writes, skipping tests or claiming completion on the model's behalf.

### Combined build and checks

1. **Preserve context.** With room available, never fold based on age alone. Under pressure start with successful receipts that have logs and precede the six most recent groups. If necessary, shorten more from oldest to newest. Protect the last group, errors, unbacked previews and raw records. With eight scripted groups and enough space both versions kept all eight. At the same pressure the previous build retained one complete group and the combined build retained six. A simulated provider rejection reduced the request without re-executing any of the eight commands.
2. **Reduce receipt size.** Measure savings on short runs of repeated paths after counting the log reference. A reversible 20-line example fell from 1,409 to 735 bytes. Both versions showed the same 1,598 locations and 534 complete lines across the six fixed search results. No extra tool, system instruction or background model call was added.
3. **Report execution facts.** Reuse Git discovery to report an explicit absence of a repository. Measure the process separately from login setup and hooks. The model chooses the commands, verification scope and when to answer. All six initial live requests had the directory fact. Exit code 128 fell from six occurrences to zero. No live request folded history. The three grouped outputs each exceeded 1,593 bytes before rendering. Character counts were not logged, so use of the short-list path is uncertain.

In the [matched results](../evaluation-history.md), commands containing test terms on SymPy fell from eight to three, taking 37.89 seconds instead of 209.95. Both patches passed independent acceptance. Counting from the request that completed the source matches, Django 11087 and Sphinx used eight and twelve decisions without an edit. The local reserve check stopped the next request on each. Next, compare the first testable change from identical prefixes, then measure verification and response costs after an edit separately. Keep transport failures, absent edits, failed patches and accepted work without a reply separate.

## Decision research and release criteria

Following the [ten-task and fixed-node study](../../evals/studies/decision-points/README.md), a [second study](../../evals/studies/decision-points/evidence/README.md) calibrated the grader and completed both Flash probe comparisons. Of 40 slots, 29 produced valid replies and 11 ended with TLS interruptions. This tests only the next decision. The earlier HTTP 429 responses from GPT-6.2-sol left the cross-model comparison open.

**Independent checks added.** The [grader adapter](../../evals/studies/decision-points/controls.py) uses fresh isolated copies of the same patch. All 16 calibrations were reproduced. The original suite accepted both a loss of Sphinx identifiers and incorrect Django memory view slices. Report both grades and keep diagnostics out of the model request.

**Full-run follow-up.** The [two-task study](../../evals/studies/decision-points/first-edit/README.md) received 69/69 replies. All six attempts stopped before the next submission without an in-scope edit. Keep the per-task connection and independent revision checks in evaluation. Reject the workflow deletion as a default change. Sixteen offline checks exposed two plausible errors, but the original Django code returned identical outputs for both inputs.

**Exit-status comparison complete.** In [four fixed-start continuations](../../evals/studies/decision-points/exit-status/README.md), neither Django arm edited in the first seven replies. The earlier correct Sphinx edit later regressed. Keep one `bash` action and the default shell options.

**Post-edit grouping comparison complete.** In [four live pairs](../../evals/studies/decision-points/post-edit/README.md), all four correct patches survived but only two were delivered. Two faulty starts reached a passing state and one held through delivery. There is no evidence for automatic command splitting.

**Import calibration, assertion comparison and post-pass analysis complete.** The [four pairs on two tasks](../../evals/studies/decision-points/assertions/README.md) used 68 live requests. Raw and assertion each delivered 1/4. All 12 offline launches passed. Two of three runs with strict passing summaries still made redundant queries. Retain a single `bash` action and independent grading. Next use offline counterexamples to check whether public examples distinguish faulty behavior before testing preservation and repair.

1. **P0 · First edit.** Among five complete pairs, reproduction alone produced one target write hint and showing two alternative outcomes produced none. Keep one `bash` action and autonomous choices. In full runs, distinguish discovery without action from exploration without new evidence and measure time to a correct edit.
2. **P0 · Delivery after editing.** Of 81,774 additional post-edit tokens on three matched historical deliveries, 53,386 came from requests with test-related terms. With identical pipeline exit codes, five complete triples yielded one, zero and three target write hints for narrow passes, import errors and assertion failures. Track repairs, broader checks and repeats by revision. Grade actual repairs independently.
3. **P1 · Acceptance.** Report the original six and four additions separately. Keep full runs and one-step probes distinct. Compare independent acceptance, scope and delivery before total cost per success, including failures. Keep interruptions in raw scores. Exclude them symmetrically from matched comparisons and state the denominator. Require repeatable full-task benefits before promoting changes.

## How this supports one Jeeves product

The [local workbench](../products.md) in item 6 now supports **Check later** for code and documents. The [follow-up tests](../../clients/web/tests/follow-ui.cjs) use temporary files and a local model fixture to check version matching, recovery after restart and review of a proposed replacement. Track those checks alongside items 2, 4 and 7. Keep ordinary coding requests on their existing path and continue measuring the first correct edit and final delivery separately.

The [unified product plan](unified-agent.md) describes how one task uses the commitments module for scheduling, preference revisions and local delivery, then the handoff module for a simulated handoff. Track device receipts and confirmed stops separately. Hardware stays locked. Personal data, device actions and approval policy stay outside the kernel.
