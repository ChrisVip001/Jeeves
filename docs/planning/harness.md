# Execution plan after 0.2.0

[简体中文](harness.zh.md) · [Docs](../README.md) · [Evaluation](../evaluation.md)

**Baseline 98da5f44.** Focus on reliable complex work in General. The model chooses when to investigate, edit and verify. Aim for a [thin harness](../architecture.md#what-makes-a-harness-thin). The kernel owns pairing and state transitions. General exposes one `bash` tool with multiple calls per reply. Respect explicit model and reasoning settings. The host manages interaction, authority and evidence.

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

- L1 runs `just check`, `just smoke-native` and `just rehearse` for protocol, boundaries, execution and recovery.
- L2 uses loopback fixtures, fault injection, UI tests and replay to check actual model input.
- L3 keeps six familiar public tasks for regression. Score scope, target tests and specified regressions independently. Delivery also requires a final answer. Include failed attempts in time, requests and tokens per success. Report cache, failures, first changes and rereads. Never select retries by outcome.
- L4 uses new tasks withheld from tuning. Align protocol, inputs and grading to compare startup and resources with Pi, cost per success with FreeHand and complex repair performance. Sealed tasks and paid services require separate authorization.

Investigate regressions per task and keep failure traces. Reject duplicate effects, lost data and weakened permissions. Report isolation only on tested platforms. Prefer additive fields and retain the CLI exit contract.

## Implementation and adoption criteria

**Candidate status.** All eight changes are integrated. In the [six-task trial](../../evals/cross-agent/studies/harness-v1/README.md) five tasks passed independent checks and three were delivered. The previous combination scored four on each measure. Total tokens increased 15.6% and time increased 61.0%. Overall efficiency remains below the adoption target. Keep the historical combination as the comparison. No release was published.

| Item | Implementation and reproduction | Evidence |
|---|---|---|
| 1 | [Projection](../../context/src/lib.rs) · [Host](../../hosts/local/src/general/turn.rs) | Receipt two in request nine grew from 1,643 to 14,272 characters and retained the middle. Both pressure and overflow recovered the hidden line through the log with a single write. Three equal-output replays preserved 42 receipts and 252 native state positions across 38 requests. Request bytes grew from 1,255,680 to 1,527,124 |
| 2 | [Evidence](../../hosts/local/src/general/evidence.rs) · [Usage](../local-execution.md) | Covered answers, command failures, missing snapshots, blank replies, rejection after a write and restart. A 0.2.0 session resumed without inheriting an invented check |
| 3 | [Process execution](../../environments/digital/src/shell.rs) · [Dependency rules](../../scripts/layout.py) | Removed the alternate environment. Native instructions and the single `bash` interface remain unchanged. Rust including tests shrank by 1,159 lines in the previous iteration. Line count is descriptive only. Obsolete machine-local instructions were backed up and refreshed outside version control |
| 4 | [Journal](../../hosts/local/src/general/recovery.rs) | Covered durable writes, crashes, truncation, replacement and legacy records. Progress now appends while retaining support for previous sessions |
| 5 | [Skill assembly](../../hosts/local/src/general/instructions.rs) | Checked precedence, nested trust, symlinks, bounded descriptions, explicit reads and MCP correction |
| 6 | [Browser tests](../../clients/desktop/tests/general-ui.cjs) · [Artifact checks](../../evals/capabilities/run.py) | Chromium exercised the local service, narrow layouts, queues, interruption, restore, checks, preview boundaries and isolation. Cross-domain artifacts used scripted decisions |
| 7 | [Execution boundary](../../hosts/local/src/general_shell.rs) · [Security](../../SECURITY.md) | On macOS tested workspace writes, read-only logs, network denial and out-of-scope paths. Linux rejected unavailable isolation. Native remains the default |
| 8 | [Evaluation](../evaluation.md) · [Steps](../../evals/cross-agent/studies/harness-v1/steps.csv) | CI runs `just check-harness`. One paid attempt per task, usage reported for all 72 forwarded requests. No new held-out trials, other models or competitors |

### Long tasks and build cost

Run `cargo test --offline --locked --release -p agent-local --lib -- --ignored --test-threads=1 --nocapture`. These are single measurements on one Mac with 4,096 characters per simulated output. Cumulative bytes count the progress payloads written. They differ from the storage occupied at rest. Timings depend on machine load.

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

**2026-12-19. These findings and proposed changes are pending implementation.** Keep the 13 workspace packages. Remove extra decisions and duplicate state in existing modules first. There is no need for a top-level `harness/`, another crate or a supervising model. Reusable state operations can move into the kernel. Files, processes, authorization and crash recovery remain host concerns.

### Offline reproduction

The candidate `agent-general` ran against the [loopback fixture](../../evals/capabilities/run.py) in disposable sessions. All nine existing harness scenarios passed. These additional probes captured actual CLI and local Web requests. They used no live provider and do not establish the cause of the earlier six-task timings.

| Check | Observation | Regression to add |
|---|---|---|
| Short conversation | Send three short messages using `--resume` for the last two. Defaults sent 3 requests. With an 8,192-token window and proactive compaction still off, the same turns made 3 ordinary requests and 2 summary requests | Expect 3 requests for short messages. Exercise explicit compaction and actual overflow separately |
| Per-model settings | With compaction enabled and a global threshold of 90,000, setting the threshold to 1 for `openai-responses/gpt-eval` triggered no summaries. Setting 1 globally triggered two | Apply the same resolved settings to the trigger, request view and settings display |
| Failure count on interruption | One reply ran `exit 7` and `printf ok`. Copy the disposable session after both receipts are durable and before the final answer. The settled session reported 1 failure, the copy 0. Verification stayed unknown and resume was blocked with no new request | Both views must report 2 commands and 1 failure. Unconfirmed actions must remain blocked |
| Follow-up suggestions | After one answer, local Web state showed `next_question=true` and `suggestion_turn=null`. Manually requesting suggestions made one extra call and returned a `suggestions` array. The [client](../../clients/web/suggestions.js) expects a turn, status and a single text field | Keep ordinary answers free of suggestion calls. When explicitly enabled, match turn and response fields across client and service |

### Proposed sequence

1. **P0. Resolve context pressure once.** In [host configuration](../../hosts/local/src/general.rs), `compaction_budget` skips the per-model threshold. Subtracting the default 16,384 reserve in `needs_compaction` yields a trigger of zero on small windows. The [request path](../../hosts/local/src/general/turn.rs) caps that reserve at half the window. Give [context](../../context/src/lib.rs) one resolved window configuration. Preserve native history on the common path and prefer a recoverable request view under pressure. Meter summaries separately, preserving explicit compaction and recovery after genuine overflow. Leave external evaluation limits alone.
2. **P0. Preserve command outcomes.** The [environment](../../hosts/local/src/general_env.rs) knows the result. The [journal](../../hosts/local/src/general/recovery.rs) marks receipt as `observed`. The [evidence code](../../hosts/local/src/general/evidence.rs) infers failure from display strings. Use one typed outcome that separates receipt from success. Derive journal records, presentation, counts and folding eligibility from it. Treat missing information in old records as unknown. Preserve the text the model receives and keep existing sessions readable.
3. **P1. Consolidate state operations.** The [kernel](../../kernel/src/loop.rs) supports dispatching a whole group. [General](../../hosts/local/src/general/recovery.rs) journals each command. The [runtime](../../runtime/src/recovery.rs) checks leases, authority and environment versions. These are distinct paths. Start with checked operations on [AgentState](../../kernel/src/state.rs) for history length, pending state and adding input. Retire direct host access to serialized `history` and `phase` where possible. Share single-receipt validation only where the invariants match. Preserve batch dispatch, cancellation, interruption and recovery semantics.
4. **P2. Group related files and optional features.** [general.rs](../../hosts/local/src/general.rs) spans 3,046 lines including tests. It handles model configuration, accounts, queues, workspaces and context. Keep public exports stable and move each responsibility as part of a concrete fix. Test the [suggestions endpoint](../../clients/cli/src/general_web.rs) separately from the main loop.

### Proposed file ownership

| Current responsibility | Proposed location | Constraint |
|---|---|---|
| Connection settings, queues and workspace operations in `general.rs` | Move settings to `general/config.rs`. Use the existing `general/session.rs` and `general/workspace.rs` for queues and workspace operations respectively | Preserve the `GeneralHost` entry point. Credentials stay in the host |
| `SessionSlot::drive` in `general/recovery.rs` | Coordinate execution in `general/turn.rs`. Record intent, receipts and interruptions in `general/recovery.rs` | Reuse kernel call pairing and avoid another loop. Persist intent before effects |
| Command results in `general_env.rs` and delivery counts in `general/evidence.rs` | The environment owns command outcomes. Define delivery semantics in `agents/general/src/`. The host checks snapshots | Keep display text out of product decisions and Bash, Git and provider details out of the kernel |
| Host code reading and editing history and checking window pressure | State operations in `kernel/src/state.rs`, pressure checks in `context/src/lib.rs` | Handle legacy formats at the storage boundary. Preserve native reasoning state and pairing across multiple calls |

Change one path at a time. Replay identical replies and compare requests, call order, failure counts, restart and permission checks. The baseline for one reply making two `bash` calls followed by a final answer is two model requests and two ordered receipts. Continue scoring independent acceptance and completed delivery separately.

## Future products

Personal retains versioned commitments, rescheduling, revocation, forgetting and single delivery. Later, authorized commitments can trigger wakeups and delegation. Robot-use keeps simulation, unknown states and the hardware lock. Test observation, confirmed stops and human handoff. Keep personal data, physical operations and approvals outside the kernel.
