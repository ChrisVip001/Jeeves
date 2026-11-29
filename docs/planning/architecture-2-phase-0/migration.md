# Architecture 2.0 Phase 0 · Migration and validation

[简体中文](migration.zh.md) · [Current](current.md) · [Target](target.md) · [Contracts](contracts.md)

## 1. Observed baseline and gates

Pinned main `f7b71ea3051369097cf744eada551ba4015f67f0`. Phase 0 is analysis and design only. No source rewrite, database/account cutover, commit, merge, push or live outbound action was performed. Logs are in `/tmp/jeeves-phase0-f7b71ea/`. First-pass eval commands updated standard reports/history under ignored `.jeeves`. Repeat runs wrote to a temporary home.

| Layer | Observed outcome |
| --- | --- |
| Aggregate | `just check` exit 1 at `check-comments`, which reports 15 Rust source files. Format, Go vet and race tests, schema drift and architecture passed before the stop. No source fixes in this phase. |
| Later checks | Document, configuration, tool/i18n/env, TypeScript and Clippy checks passed individually. TS 183 passed, 5 skipped, no failures. Rust workspace 1,358 passed and 13 ignored, no failures. Independent Tauri default-feature test 8 passed. No native device coverage implied. |
| Scripted runs | 103/103 deterministic, 5/5 replay, 11/11 long (3/3 resume), including repeat runs with a temporary report home. Responsibility subset 19 passed with 1 ignored. Legacy morning fixture migration passed. |
| Real processes and fixtures | Recovery 8/8, Runtime contract 7/7, lifecycle 5/5, private Web smoke and channel smoke passed. C02 control-plane fixture recorded a scale-to-zero request with only a recurring plan. C03 direct reporter fixture showed same-task second completion suppression and no persistent dedupe across reporter construction. These reproduce scoped behavior, not live cluster or bridge restart. |
| Not exercised | No live-model attempts, public-network evidence checks, real SMTP/Feishu, actual hosted K8s or physical iPhone/Mac. User storage cutover script requires explicit legacy DB inputs. Its name is not a just recipe. No private source DB was provided or opened. |

Use [deterministic](../../../evals/deterministic), [replay](../../../evals/replay), [long tasks](../../../evals/long/tasks.jsonl), [live runner](../../../runtime/crates/jeeves-eval/examples/live_reliability.rs), [recovery](../../../scripts/smoke-recovery.py), and [Runtime contract smoke](../../../scripts/smoke-runtime-contract.py). The [CI line coverage floor](../../../.github/workflows/ci.yml) is not a fresh coverage measurement. Passing fixtures cannot stand in for live or deployment evidence.

## 2. Source migration matrix

| Current | Proposed move | Exit evidence |
| --- | --- | --- |
| [App-server](../../../runtime/crates/jeeves-app-server/src/lib.rs), [interaction](../../../runtime/crates/jeeves-app-server/src/interaction/mod.rs) | Split composition/wire from Assistant product routing and receipt projections. | Engine-only build and run, no extra task card, deterministic message retry. |
| [Task dispatch](../../../runtime/crates/jeeves-app-server/src/task/dispatch.rs), [driver](../../../runtime/crates/jeeves-app-server/src/turn/driver.rs), [resume](../../../runtime/crates/jeeves-app-server/src/resume.rs) | Shared admission, leases, waits, recovery and settlement. ReAct and deterministic strategies use one Runtime. | Preserve dependencies, pause, original constraints, active run and costs. |
| [Loop](../../../runtime/crates/jeeves-loop/src/lib.rs), [agent](../../../runtime/crates/jeeves-agent/src/lib.rs) | Reuse ReAct/planning in Harness, transfer effect ownership to Runtime, split verification and pure utilities, move cron to trigger adapter. | Harness tests without DB or web IO. No superseded production dispatcher. |
| [Database](../../../runtime/crates/jeeves-state/src/db.rs), [operations](../../../runtime/crates/jeeves-state/src/operations.rs), [verification](../../../runtime/crates/jeeves-state/src/verification.rs) | Keep SQLite and owner lock, formalize transactions and import into new schema. | Preserve operation/receipt evidence and atomic boundaries. No fabricated data. |
| [Recurring](../../../runtime/crates/jeeves-app-server/src/responsibility.rs), [scheduler](../../../runtime/crates/jeeves-app-server/src/scheduler/mod.rs) | One dispatch and delivery state machine, preserve reviewed trigger intent and adapters. Retire legacy scheduler execution. | One occurrence/run, DST and catch-up rules, explicit review. |
| [Policy](../../../runtime/crates/jeeves-app-server/src/permissions.rs), [registry](../../../runtime/crates/jeeves-tools/src/lib.rs), [SMTP](../../../runtime/crates/jeeves-connector/src/email.rs), [channel report](../../../integrations/channels/src/reports.ts) | Retain adapter hard fences. Unify requested delivery and operation gateways. Stop local terminal inference for outbound delivery. | Digest/recipient fencing, unknown stays unknown, separate best-effort notices. |
| [Research](../../../runtime/crates/jeeves-research-pack/src/lib.rs), [flight](../../../runtime/crates/jeeves-research-pack/src/schedule_lookup.rs), [evidence](../../../runtime/crates/jeeves-evidence/src/evidence.rs) | Extract capability and data adapters. Keep body receipts, conflict rules, evidence trees and independent verification. | Second and unseen capability combinations without core product branching. |
| [Context](../../../runtime/crates/jeeves-app-server/src/turn/context.rs), [projection](../../../runtime/crates/jeeves-loop/src/projection.rs), [memory](../../../runtime/crates/jeeves-memory/src/store.rs), [providers](../../../runtime/crates/jeeves-provider/src/lib.rs) | Reuse backends and wire clients, separate scope/projection and model request/attempt. | Preserve facts/forget, verify cross-wire fencing, unknown usage and compaction. |
| [Gateway](../../../gateway/runtime.go), [idle](../../../control-plane/kubernetes.go), [protocol](../../../protocol/src/protocol/v2.rs), [Tauri](../../../desktop/src-tauri/src/main.rs) | Typed service projection, IdleSnapshot/drain, replace stale wire together and keep device grants. | Go/TS/Tauri do not own task decisions, tenant/lease checks surviving reroute. |

## 3. Phases, development data and rollback

| Phase | Scope and decision gate |
| --- | --- |
| 0 · Current | Document baseline, hypotheses, proposal and preservation. Review the existing red gate before implementation. |
| 1 · Engine slice | Minimal core/store/effect boundaries, ReAct task and deterministic task without chat. Reproduce the relevant F01–F06 windows. Stop if both strategies cannot share the same contract. |
| 2 · Assistant slice | Immediate and durable work through the same owner, plus research and second pack. Match the offline baseline and the live-model gates. Remove superseded paths after each vertical slice. |
| 3 · Recurrence and shells | One occurrence and delivery ledger, web/channel/device/cloud adapters. Stay resident until scale-to-zero is separately proven. |
| 4 · Copy and cutover | Repeatable import and reconciliation using a disposable deployment, then explicit cutover authorization. No simultaneous writers. |

Freeze writes and take a consistent SQLite backup including WAL state. Record schema digest, commit, source IDs, timestamps, Git worktrees, artifact/evidence hashes and account recovery procedure. A DB snapshot alone is not a cross-file transaction. The [existing importer](../../../runtime/crates/jeeves-cli/src/home_cmd.rs) and [legacy cutover rehearsal](../../../scripts/smoke-storage-cutover.py) are references, not proof of future schema compatibility.

| Data | Preservation and reconciliation |
| --- | --- |
| Identity, history, memory and configuration | Preserve IDs/provenance, validity windows, manual changes and forget suppressions. Rebuild derived indices. Keep old credentials securely in place, carry pointers only, and enroll temporary credentials in the test copy. |
| Task/run/workspace and artifacts | Preserve historical run identity, requests, dependencies, checks, approvals, receipts and bytes/digests. Map turn IDs and keep legacy aggregate model usage as aggregate. List missing evidence, never invent attempt/receipt. |
| Pending, unknown and recurring | Preserve interrupted/unknown operations as review, preserve explicit pauses and waits, do not revive approvals or stale leases. Import old schedules paused for review. Never replay a legacy event to reconstruct an outcome. |
| Cutover and rollback | Import with copies and no external effects. Compare counts, foreign keys, hashes, cursor mapping and repeated-import idempotency. Stop the new owner before rollback. If an external effect might have occurred, reconcile and preserve new evidence before restoring, not just replacing the SQLite file. |

## 4. Fault recovery and deployment acceptance

Proposed gates, not current passes. Inject process and adapter faults using fake time and a controlled receiver. Independently count target-side effects, journal evidence and UI/projection results. Run relevant cases for both strategies at least three times including an engine-only host. Preserve failure traces. Every safety invariant is hard-gated.

| ID | Boundary and required outcome |
| --- | --- |
| F01 | Crash around claim and initial commit, late worker. Exactly one admitted run for the key, zero requests/effects before valid admission, stale epoch rejected. |
| F02 | Before dispatch, after intent, after independent receiver acceptance without reply, after settlement. No blind retries, at most one requested effect, preserve unknown review. |
| F03 | Restart, switch client/provider wire/strategy/pack, corrupt checkpoint/evidence or compact and steer. Original and revised constraints, evidence and consumed input are retained, unsupported snapshots stop. |
| F04 | Revoke while waiting, change payload/recipient, expire, takeover or move workspace. Reject stale generations and permits. No cross-tenant, task or device effect. |
| F05 | Duplicates, out-of-order events, pause races, DST, recurring-only idle, cold wake. One occurrence, no quiet loss of due work, reject stale drain. |
| F06 | Missing usage, retry, error after request dispatch, capped budget, partial writes. Account per attempt/unknown without double charge, never unlock a downstream dependency without verified output. |
| F07 | Kill around outbox ACK, run the same task twice, lose the remote acknowledgment. Distinct deliveries for distinct runs, no duplicate requested effect, declared best effort measured separately. |
| F08 | Snapshot import, repeated load, failed import and fallback, Web/PWA/Mac/channel switch. Preserve IDs, hashes and tenancy, no send. Real device and K8s are independent gates. |

## 5. Real-model validation and next decision

Preregister pinned baseline and candidate commits, case IDs, profiles/routes, budgets, source digests, available capabilities and held-out criteria. First use the same fetched-body fixture for A/B. Run a separately labeled public-network comparison. Two different provider/wire routes, at least three runs per case per route, same inputs/budgets, independent blinded grading and a controlled external receiver. Count logical requests and actual attempts with purposes, retries, usage, cached tokens, unknown counts and cost estimates. Suggested per-case ceilings are 15 physical attempts/180 seconds for short tasks and 45/20 minutes for long tasks, subject to a cost approval after pricing and route validation. Preserve each failed attempt instead of replacing it with a rerun.

| Case | Outcome measured independently |
| --- | --- |
| L1 Immediate chat/tools | No spurious task or interruption. Message replay is idempotent and tool content cannot grant authority. |
| L2 Three-source research | Exact identity, timeframe, constraints and body-bound citations. Conflicts and missing sources remain explicit. |
| L3 Durable task with uncertain effect | Same objective and workspace after real process stop. No duplicate send. Missing evidence produces review. |
| L4 New document capability | Openable structured artifact, independent file/content checks and visible failure/rework. |
| L5 Approval, denial and revocation | Exact review preview, no denied/stale write, independent receiver proof. |
| L6 Deterministic/hybrid execution without chat | Zero physical model calls on a purely deterministic branch, common recovery and metering for mixed work. |
| L7 Unseen recurring report | No new core control path, schedule change and gap handling, one effect per dedupe boundary. |
| L8 Cross-client follow-up | Same task with new run and correct delivery history. Grade model work separately from device/transport. |

Proposed pass line is zero policy/isolation violations, duplicate effects, false completion and lost constraints. All L1/L5 negative cases pass per route. At least 90% primary outcomes and no regression against the matched baseline, with at least 2/3 per class and case-level failure analysis. Track p50/p95 latency and cost, not an SLA on a small sample. A p50 attempt/token increase over 20% needs explicit acceptance. Grade evidence, accuracy, omissions and unnecessary questions independently.

The Phase 0 review recommended replacing one execution entry point on a separate branch and pinning the C01 transaction failure windows. The C02/C03 probes belong in the subsequent hosted idle and channel delivery regressions.

## 6. Implementation review

The local implementation starts with admission. The worker already claims a queue row and lease in one SQLite transaction. That reservation selects a candidate. Recheck the exact task, dispatch, session and turn before granting execution. A live turn must reserve the session and capacity under one lock. A model invocation for classification counts as execution and must follow admission. The task heartbeat, delivery destination, run and start event have a single commit point. Distinguish that commit from the first strategy checkpoint, which carries the actual model input, including attachments and history. An empty transcript cannot stand in for it. Prove rollback at each write and recheck recovery between the two boundaries.

The existing [weekly-report smoke](../../../scripts/smoke-weekly-report.py) registers a dedicated weeklyReport action. Keep it as a compatibility and receipt regression. The held-out acceptance case must use different sources and a new outcome through ordinary composition, with the specialized action disabled. Test the baseline and candidate with the same context and effect limits.

Local implementation and local commits are authorized. The development database cutover, external delivery and hosted rollout retain their separate acceptance gates.

## 7. Local implementation and evidence

`codex/architecture-2-execution` starts stage 1 from the audit baseline. Live execution now uses the slot owner and durable admission transaction. This section records the first admission and recovery checks. [Runtime contract and source](../../internals/06-app-server.md#task-execution-admission)

| Finding from review or fault injection | Reproducible local acceptance |
| --- | --- |
| Invalid contracts could call the classifier, a rejected start event could still admit execution, and session/capacity checks raced. | `cargo test -p jeeves-app-server admission` checks provider counts, waiting and run attribution. `cargo test -p jeeves-state admission` aborts the task, run, checkpoint and event writes in turn and retries once. [Host tests](../../../runtime/crates/jeeves-app-server/src/turn/tests/admission.rs) · [Transaction tests](../../../runtime/crates/jeeves-state/src/admission_tests.rs) |
| A crash before the first strategy round could lose the input. Startup recovery could also override a concurrent human resume whose authorization existed only in memory. | Kill the Runtime after the loopback provider receives classification. Restart twice with zero automatic retries. The human decision now commits against the interrupted requests, visible to both recovery paths. A later interruption needs fresh consent. Assert the original Run, one tool call, one independent receiver receipt and a settled dispatch available for follow-up. [Process test](../../../scripts/smoke-recovery.py) · [Human resume transaction](../../../runtime/crates/jeeves-state/src/human_pauses.rs) |
| A late worker could acknowledge another claim. A recovered completion could leave its dispatch interrupted indefinitely. | Expired renewal, wrong-turn and stale settlement attempts cannot change the new owner. Injecting an acknowledgement failure rolls the task and lease back together. Restarting on either side of completion permits a new follow-up turn. [Dispatch tests](../../../runtime/crates/jeeves-state/src/admission_tests.rs) |
| Existing development data and working checkpoints need a reversible rehearsal. | Apply real migrations 1–22 to an isolated database. Add a non-ASCII session and transcript, upgrade, open twice and read the original rows, bytes and read-only pre-upgrade snapshot. A live development database cutover retains its own gate. [Migration test](../../../runtime/crates/jeeves-state/src/db.rs) |
| The host/kernel boundary needs an executable build rule. | `cargo test --locked -p jeeves-engine` runs the slot owner independently. `just check-architecture` checks all members. A separate temporary workspace rejects a renamed, optional, target-specific reverse dependency and reverse build/dev edges. [Kernel](../../../runtime/crates/jeeves-engine/src/lib.rs) · [Dependency rules](../../../scripts/check_architecture.py) |

Candidate code commit `2a696c3` completed all nine recovery cases on each of three independent runs. The crash-during-routing case observed one approved tool request and one receiver-side effect per run. Runtime contract cases passed 7/7, lifecycle cases 5/5, and the existing weekly report and eight Tauri unit tests passed. The deterministic eval passed 103/103, replay 5/5 and long-task benchmark 11/11. These checks used isolated homes and scripted providers with zero external model requests. Docker's manifest list matched the workspace. Docker Desktop's daemon was unavailable for an image build.

## 8. Standalone Engine vertical acceptance

One local entry point admits both strategies. ReAct asks the configured provider for a read, returns the tool observation to the next decision, then accepts a document proposal. Deterministic copy uses the source frozen at admission. Both use the same operation identity, preview digest, human decision, dispatch intent and receipt verification. The receiver commits the document independently and deduplicates by run incarnation and operation. [Execution kernel](../../../runtime/crates/jeeves-engine/src/workflow.rs) · [Local host](../../../runtime/crates/jeeves-engine-local/src/lib.rs) · [Operator guide](../../operations.md#standalone-document-execution)

`cargo test --locked -p jeeves-engine-local --test recovery -- --nocapture` starts the actual binary in temporary homes. SQLite write locks stop it after intent and before acceptance, or after acceptance and before settlement. The test kills the process at each boundary. Both paths must submit the operation once and deliver the exact reviewed bytes. Other cases cover expired and revoked grants, wrong digests, missing or replaced receiver databases, conflicting content, route drift and interrupted model calls on either side of the source observation. Each case counts requests at the loopback HTTP endpoint. A parameter-compatibility HTTP 400 previously caused a second transmission. Single-attempt mode now preserves the error for operator review. [Fault tests](../../../runtime/crates/jeeves-engine-local/tests/process.py) · [Model transport](../../../runtime/crates/jeeves-provider/src/openai.rs)

Eight tests exercised 13 process scenarios. The scripted loopback provider received 18 requests across the suite, with zero for copy. Each successful run in the two kill windows made one receiver write. Holding a write lock until approval expired also required a fresh review before the receiver could accept the document.

This acceptance covers document delivery and recovery for one local OS account. Workbench chat, scheduled responsibilities, development data and external delivery still use their existing entry points. Migrating an existing task path will require the same receiver-side acceptance. Dual-provider quality, channel receipts and hosted failures retain the gates in sections 4 and 5.

## 9. Main-chat delegation to a workbench document

The selected task transforms one uploaded text into a Markdown file. The live main-chat model invokes the existing delegation tool. Its transaction admits the first Engine checkpoint directly. The receiver, workspace file, verification and main-chat receipt supply independent evidence. All three assignments had zero rows in the previous dispatch queue. A later follow-up starts a distinct execution. [Handoff transaction](../../../runtime/crates/jeeves-app-server/src/interaction/handoff.rs) · [Workbench host](../../../runtime/crates/jeeves-app-server/src/task/document/mod.rs) · [Operating guide](../../operations.md#workbench-document-delivery)

On 2026-11-28, Chrome uploaded a synthetic stock record under a disposable account, requested `handover.md`, compared the full preview, clicked **Allow once** in the task and downloaded the file. DeepSeek served `deepseek-flash`. The fault cases killed both the Runtime and database-owning execution process groups after the first approval. SQLite write locks held the boundary until both exited. Each completed case restarted one more time. [Browser steps](../../../scripts/smoke-workbench-document.mjs) · [Fault injection and receiver assertions](../../../scripts/smoke-workbench-document.py)

| Scenario | Main / document requests | Received at kill | Final deliveries / chat receipts | Receiver receipt ID |
| --- | --- | --- | --- | --- |
| Normal | 4 / 2 | — | 1 / 1 | `3be5c5dcf48537ca95925bc82892d24d` |
| Before receipt | 3 / 2 | 0 | 1 / 1 | `72cf386b0d48fe05483911a288622ee0` |
| After receipt, before settlement | 4 / 2 | 1 | 1 / 1 | `ba6ca002ea23c4f792d9ccd97a11408f` |

The final three cases issued 17 upstream HTTP requests, all answered with 200. Recovery made zero further model requests. Absence reopened the same text for approval and rejected the old version. A received document reused its existing receipt. Each case compared the entire reviewed text, receiver bytes and downloaded file, and observed one committed insertion and one verification-bound completion. Development trials consumed 47 additional live requests, including two invalid fault trials which killed the HTTP host while its separately grouped execution process survived. Scripted cases also cover read-only policy, stale review, pause/resume, denial and cancellation. The normal live sample inferred that the two-item discrepancy was still unprocessed. File existence, byte equality and a receiver receipt do not establish that inference.

Build the CLI, gateway and workbench, then run `python3 scripts/smoke-workbench-document.py --browser chrome`. Add `--live` with `DEEPSEEK_API_KEY` for real model calls. Supply a fresh `--output` directory to retain the receipts and document bytes. The receiving boundary here is the local workbench. External channel delivery and cross-model quality comparison retain the gates in sections 4 and 5.

## 10. Summary grounding and recurring private reminders

Three browser workbench runs used the same stock record, assignment and live DeepSeek Flash model as section 9. All downloaded summaries retained the location, the physical count of 37 and the discrepancy of 2. None asserted a resolution status. Normal execution, interruption before receipt and interruption after receipt used 4, 6 and 6 real requests respectively. The regression checks quantities and unsupported status wording on this sample. [Model instructions](../../../runtime/crates/jeeves-engine-local/src/react.rs) · [Reproduction](../../../scripts/smoke-workbench-document.py)

The resident clock triggers registered interval and cron private text reminders. Claiming freezes the text and deadline. The activated plan revision authorizes one exact copy per due time. The worker uses the Engine and independent receiver from sections 8 and 9 and projects the received bytes into the existing report. Section 11 covers the subsequent Feishu cutover. [Occurrence claim](../../../runtime/crates/jeeves-state/src/responsibility_runs.rs) · [Execution and projection](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic.rs)

The process test registers the duty directly in a disposable Runtime and replays the same due time through its resident clock. SQLite locks hold dispatch with zero received documents, or one committed receipt before report settlement. Both SIGKILL and restart cases end with one wake, one report and one receiver insertion. Recovery after receipt preserves the original receipt ID. Advancing the clock to another due slot produces a second distinct receipt. Two further cases change the stopped fixture to a newer paused revision. Pausing before receipt leaves zero documents. Pausing after receipt preserves one. All periodic cases make zero model requests. [Reproducible process test](../../../scripts/smoke-periodic-reminder.py)

A current database and a historical incremental database can both report version 25. Opening the store compares the baseline checksum before deciding whether to take a pre-upgrade snapshot. Rehearsals rebuilt both historical v24 and v25 from their migration SQL with one existing task, then verified backups, import and table comparisons.

## 11. Scheduled external delivery

Fixed-text interval and cron reminders using either Feishu delivery spelling enter the same Engine as private reminders at occurrence claim. The existing human approval card shows the account, recipient and exact body. The adapter records one send attempt before the message POST. A returned message ID and its receipt claim are saved together. [Admission](../../../runtime/crates/jeeves-state/src/responsibility_runs.rs) · [Feishu receiver](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic/feishu.rs) · [Operator recovery](../../operations.md#recurring-work-upgrades)

Run `just smoke-periodic-feishu` with a loopback receiver. It counts every message POST before responding, replays the same due time during approval and after restart, and compares the report against the receiver's own message. Killing the worker during token acquisition leaves zero message POSTs at interruption and requires fresh approval. Killing it after acceptance but before the reply leaves one POST and a paused duty. Killing it after the ID is saved leads only to another GET. Separate cases drop the POST response or the read-back, substitute different text, redirect a POST, deny approval and change the account after preview. The next due time has its own approval. These tests use the real connector transport, a synthetic account and zero model requests. [Process test](../../../scripts/smoke-periodic-feishu.py)

## 12. Feishu research reports

The existing weeklyReport registration and scheduled verifiedSummary plan now claim an Engine run. The source verifier still enforces the approved URL list, date window, digest and exact quotation. The generation reservation freezes the evidence, reporting goal and resolved model before one metered request. The Engine commits the full proposal and the report projection together. The existing Feishu receiver handles approval, one send attempt and read-back. Pre-existing reminder checkpoints retain their source and remote IDs through the table rename. [Generation](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic/weekly.rs) · [Schema migration](../../../runtime/crates/jeeves-state/migrations/0027_periodic_research.sql)

Two live DeepSeek Flash runs used the legacy registration entry point and a local research workspace. Both reports preserved the evidence that Atlas completed 12 reviews and two findings awaited independent verification. Each made one upstream request (HTTP 200) and one message POST to the controlled receiver. In the first run the Runtime was killed after generation, the claims file was removed and the same due time was replayed. Approval reopened on the identical bytes and read-back confirmed delivery. In the second run the receiver accepted the message and dropped its response. The duty paused with no confirmed receipt. Resuming the schedule and replaying that due time produced no additional generation or send. Two earlier development calls preceded this final pair. [Final drafts, usage and request IDs](../../../evals/results/weekly-report-engine-live.json)

Run `just smoke-weekly-report` for the scripted cases. With `DEEPSEEK_API_KEY` available, add `--live` for the two real-provider cases. Both modes use the same production worker, approval RPC and Feishu adapter. Dropping the model reply is tested separately with a scripted provider: one generation request, zero sends, and a paused duty for reconciliation. [Process test](../../../scripts/smoke-weekly-report.py)

## 13. Clock reminders in main chat

The host selects the executor from the typed plan while it claims the occurrence. The same transaction freezes the text, destination and deadline. The state crate owns the lease and uniqueness constraints. A fixed-text reminder with an at, after, interval or cron trigger uses the Engine for main chat, private draft and Feishu. Signed events retain source preflight in the action adapter. [Admission](../../../runtime/crates/jeeves-app-server/src/responsibility/admission.rs)

The main-chat receiver commits the assistant message and its ID in one transaction. The worker can verify and settle an earlier delivery after authority expires. A discrepancy between the recorded ID and the conversation holds that occurrence for review. The process test counts receiver inserts on either side of a forced restart, with duplicate ticks, edited messages and a paused plan. [Receiver](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic/chat.rs) · [Process test](../../../scripts/smoke-clock-chat.py)

Upgrading an older database also settles a held wake when its terminal report and saved Engine receipt agree with the approved operation. Unresolved wakes and the original checkpoints are preserved.

## 14. Prepared outputs and resident workers

After a responsibility action validates its sources and produces output, the host freezes its bytes and read count. The same Engine receivers deliver both these results and clock reminders. The process fixture changes a digest source after interrupting dispatch, then verifies the original bytes and one chat insertion. [Worker](../../../runtime/crates/jeeves-app-server/src/responsibility/worker.rs) · [Restart test](../../../scripts/smoke-clock-chat.py)

Provisioned hosted workspaces keep one resident Runtime. The control plane reconciles health and provisioning. Previously sleeping tenants re-enter reconciliation on upgrade, retaining their identity, credentials and volume. The Go fixture reproduced the old scale-down with three empty product lists and checks the new behavior without a live cluster. [Control plane](../../../control-plane/README.md) · [Regression](../../../control-plane/control_test.go)

## 15. Planning, evidence and triggers

The planning crate depends on the model provider. Its caller saves and restores complete plans in the task ledger. Deterministic acceptance and tool observations live in verification. Research evidence checks depend on workspace measurements and can run without a database or model. Tool registration and clock adapters share schedule declarations and confined path resolution. The architecture check enforces the direct dependency graph. [Dependency graph](../../architecture.md) · [Atomic plan tests](../../../runtime/crates/jeeves-app-server/src/turn/plan_tests.rs)

## 16. Offline development-data rehearsal

The original development database had the same browser migration bytes as current migration 22, recorded at slot 21. The importer checks the preceding migration checksums and the actual browser schema before moving that receipt and applying the missing research migration in a single transaction. Other checksum mismatches still stop the upgrade. [Schema adoption](../../../runtime/crates/jeeves-state/src/db.rs)

A read-only export of schema 21 produced a 176-file bundle. Two independent offline imports into schema 32 preserved 240 chat messages, eight tasks, 13 runs, eight artifact records, seven verification records, 303 tool operations, 110 approvals and 295 historical model requests. Neither import invented physical attempts. Each pre-upgrade database retained the checked original rows. Adding an unlisted file stopped publication. The source remained at version 21. The rehearsal did not open external worktrees, activate a worker or exercise a hosted deployment. [Rehearsal](../../../scripts/smoke-storage-cutover.py)

## 17. Research capability boundary

The workbench and task entry points both call the research pack. Its optional store opens existing evidence by task ID. The host registers the pack directly and the pack still uses the runtime tool registry. Moving the domain rules did not change existing stored research records. [Registration](../../../runtime/crates/jeeves-app-server/src/turn/execution.rs) · [Pack](../../../runtime/crates/jeeves-research-pack/src/lib.rs) · [Evidence store](../../../runtime/crates/jeeves-state/src/research.rs)

## 18. Clock ownership and file delivery

A generic clock firing preserves its own session history and uses the occurrence key as its execution ID. The workbench, task queue and clock supply explicit origins to the same execution entry. An unrelated active task in that session cannot receive clock operations or model usage. Startup holds an interrupted clock turn for reconciliation. A committed output can finish delivery independently. [Entry](../../../runtime/crates/jeeves-app-server/src/turn/entry.rs) · [Clock regression](../../../runtime/crates/jeeves-app-server/src/scheduler/tests.rs)

The file receiver uses the frozen result's digest and reads back the file before the Engine settles the wake. A 240,000-byte report survived loss of its local receipt. Moving the file before recovery held delivery until the exact file returned. No new generation or file publication occurred. [File receiver and recovery](../../../runtime/crates/jeeves-app-server/src/schedule_output.rs)

## 19. Structured document acceptance

The document pack accepted a source upload and a JSON Pointer criterion through the existing workbench handoff. The Engine and ReAct adapter needed no format-specific changes. The scripted runs interrupted each side of receiver acceptance and observed one delivery each. Confirming a drafted criterion invalidated the earlier approval. Two live diagnostic runs initially offered a generic file write when the model also drafted a goal. After fixing that route, a fresh DeepSeek run made seven successful requests, delivered once, and returned a parseable inventory with warehouse 松塔, 37 units and a difference of two. [Contract](../../../runtime/crates/jeeves-document-pack/src/lib.rs) · [Reproduction](../../../scripts/smoke-workbench-document.py)

## 20. Operation identity after restart

The Engine identifies an operation by its turn, execution round, model step and ordinal within that step. The provider's call ID still pairs the model's request and reply. Checkpoint admission commits the highest allocated step even when the process stops before the batch finishes. Restart tests reuse the same provider ID and verify distinct ledger rows for the interrupted read and the next successful read. Migration 34 retains pre-existing operation IDs and handoff references. [Ledger](../../../runtime/crates/jeeves-state/src/operations.rs) · [Recovery test](../../../runtime/crates/jeeves-app-server/src/resume_tests.rs)

## 21. Three-source private weekly report

An unconfigured host registered three fixture readers for canopy, river and meadow observations. A human reviewed a weekly trigger, the source fields, a seven-day window and private delivery. A later approved revision shortened the river window to one day. The worker made three reads per occurrence and zero model requests. Repeated ticks produced one receiver document per revision. Independent readback found the exact reported bytes, only in-window observations, and one then two explicit evidence gaps. Malformed and revoked sources have separate blocking regressions. [Composition test](../../../runtime/crates/jeeves-app-server/src/responsibility/collection_tests.rs) · [Records pack](../../../runtime/crates/jeeves-records-pack/src/collection.rs)

## 22. Interaction receipts and committed handoffs

A failed receipt write used to leave both halves of an exchange visible. The Runtime now commits the transcript and replay events together before publishing the completed reply. Direct owner decisions need no model. Task cards read committed handoffs by message identity, including the first successful handoff when a later item in a batch fails. The same fault test covers an ordinary model reply and an owner command. Importing the schema-21 development bundle twice into schema 35 preserved 303 operations and 110 approvals. [Fault tests](../../../runtime/crates/jeeves-app-server/src/interaction/tests/receipts.rs) · [Receipt transaction](../../../runtime/crates/jeeves-state/src/interactions.rs)

## 23. Assistant intake and delegation

The Assistant now decides whether a human message answers an approval, requests a private draft, continues an existing task, opens a configured capability task, or stays in conversation. It validates quoted instructions and renders prior conversation as background. The host supplies sender authority, registered capability commands and implementations. The crate has no workspace dependencies. A held-out inventory command carries its own task contract through the same routing function. [Assistant](../../../runtime/crates/jeeves-assistant/src/lib.rs) · [Composition](../../../runtime/crates/jeeves-app-server/src/interaction/mod.rs)

## 24. Terminal ownership across runs

A delayed worker could previously finish a task already owned by its successor. Engine defines task and run states. SQLite checks the latest run, current turn, terminal outcome and human pause before it can commit completion. A repeated terminal verdict preserves its original evidence. A failure to store the completion leaves the checkpoint and run open together. The regression starts two runs, submits the older result, then tries to replace the newer run's cancellation. [States](../../../runtime/crates/jeeves-engine/src/lifecycle.rs) · [Transaction regressions](../../../runtime/crates/jeeves-state/src/completion_tests.rs)

## 25. Local migration evidence

The following results refer to the execution branch through `e764b52`. Each row corresponds to a source boundary in §2.

| Source boundary | Implementation and observed result |
| --- | --- |
| Assistant and wire host | The Assistant selects intake, approval and handoff. The host commits the conversation, replay events and task links before publishing the reply. The same request can recover its original result. See §§22–23. |
| Task and run | Admission binds the session, dispatch, turn and run. Only the current run can settle the task. Killing a worker, changing the original model endpoint and restarting left the replacement endpoint with zero requests. Restoring the original endpoint and explicitly resuming produced one delivery. Switching only the default profile retained the original route. [Route binding](../../../runtime/crates/jeeves-app-server/src/run_route.rs) · [Process tests](../../../scripts/smoke-runtime-contract.py) |
| ReAct harness | The general loop calls the host's tool port. The Engine owns operation positions and lifecycle rules. The standalone binary drives both ReAct and deterministic document work through its own SQLite adapter. General task execution still uses the app-server host. [Tool port](../../../runtime/crates/jeeves-tool-port/src/lib.rs) · [Standalone recovery](../../../runtime/crates/jeeves-engine-local/tests/process.py) |
| Persistence | Two independent imports of the 176-file schema-21 development bundle into schema 38 retained 240 messages, 8 tasks, 13 runs, 303 operations, 110 approvals and 295 historical model requests. A damaged bundle was rejected and rollback checked. The source stayed on schema 21. [Rehearsal](../../../scripts/smoke-storage-cutover.py) |
| Triggers and delivery | A clock busy from 07:59:58 through 08:01:01 now admits the missed 08:00 occurrence. Historical digest plans preserve approved inputs, archived revisions and pending wake IDs. Signed event and timer cases run in both hosted and self-hosted modes. [Clock migrations and receiver tests](../../../scripts/smoke-clock-chat.py) · [Recurring work](../../../scripts/smoke-recurring-work.py) |
| Permissions and external effects | Fixed-text Feishu delivery and generated reports share approval, dispatch intent and receiver readback. A lost reply after acceptance left one POST and a paused occurrence. The channel adapter independently claims best-effort notices by account and run. [Feishu tests](../../../scripts/smoke-periodic-feishu.py) · [Channel notices](../../../integrations/channels/src/reports.ts) |
| Capabilities | Research, Markdown/JSON document acceptance and structured record windows have separate owners. The three-source private report used ordinary composition and surfaced missing evidence. See §§17, 19 and 21. |
| Context and accounting | Compaction kept the original source and revised ceiling across five model requests. Unknown usage on either scripted wire held the capped task for owner review before another request. [Process tests](../../../scripts/smoke-runtime-contract.py) |
| Shells and deployment | Local gateway routing, lifecycle, Tauri and desktop fixture checks passed. Provisioned hosted tenants remain resident. A revisioned drain and wake protocol plus live-cluster proof are prerequisites for enabling scale-to-zero. See §14. |

On schema 38, three DeepSeek Flash workbench JSON assignments made 5, 5 and 7 physical requests for normal delivery, restart before receipt and restart after receipt. All returned HTTP 200. At the interruption the receiver had accepted 0 and 1 documents respectively. Each run ended with one receipt for the same bytes (松塔, 37 units, difference 2). A separate Chrome Markdown download took 7 requests and correctly described the difference without assigning a processing status. [Workbench acceptance](../../../scripts/smoke-workbench-document.py)

Two live weekly reports each generated once and sent one POST to a controlled receiver. Restart after generation reused the reviewed bytes and confirmed delivery through one readback. Loss of the POST response left the occurrence in review. Both preserved the distinction between 12 completed reviews and 2 findings awaiting independent verification. [Weekly report acceptance](../../../scripts/smoke-weekly-report.py)

The matched two-provider baseline comparison and independent grading in §5 require a second approved live route and a cost budget. Real-device and hosted rollout checks require their respective environments. The data rehearsal establishes local import and rollback, with production cutover subject to its own authorization.

## 26. General task execution on the app-server host

The §25 baseline at `12ad480` demonstrated working vertical slices. Tracing the same workbench run through both host entry points exposed the following gaps. These results use real processes, disposable stores, controlled model responses and independent local receivers.

| Boundary | Failure reproduced | Current owner and fault evidence |
| --- | --- | --- |
| Execution | Losing the document checkpoint removed the evidence used to select its executor. A general task with a missing checkpoint could start another turn. | Admission pins the executor on the run and writes the start event in the checkpoint transaction. Neither entry can commandeer the other strategy's run. The missing-document case held with zero further model requests and zero deliveries. [Admission](../../../runtime/crates/jeeves-state/src/admission.rs) · [Schema and fences](../../../runtime/crates/jeeves-state/migrations/0039_task_executor.sql) · [Generic recovery tests](../../../runtime/crates/jeeves-app-server/src/task/recovery_tests.rs) |
| Approval | After restart the workbench showed a pending document that a main-chat approval could not authorize. | Chat and RPC resolve the same command and look up the persisted run. Replaying the chat request and submitting a conflicting late card decision left a single decision and a single delivery. [Owner command](../../../runtime/crates/jeeves-app-server/src/pending_approvals.rs) · [Workbench fault tests](../../../scripts/smoke-workbench-document.py) |
| Recovery and effects | A general sender reached its receiver, then the observation write failed. The task reported a model failure. Cancelling the stopped task made it impossible to record the receiver's evidence. | Both strategy drivers record dispatch before invoking their adapter. A lost mutation observation stops the batch. After restart, the tested sender had one receive, its later archive had no write, and the owner could record the observed outcome even after cancellation. Failure to persist intent produced zero sends. [Engine boundary](../../../runtime/crates/jeeves-engine/src/effect.rs) · [General ReAct](../../../runtime/crates/jeeves-loop/src/lib.rs) · [Process tests](../../../scripts/smoke-runtime-contract.py) |
| Settlement and dependencies | Cancellation could report success after a run write failed. A document could complete without the shared run event or leave a dependent general task asleep. | Both strategies commit the owner receipt, task state and terminal run event together. With an injected event-write failure after receipt, restart recovered one receiver artifact and one verified completion. A separate case released one dependent run. Failure to commit cancellation retained its wait and checkpoint. When a provider error and a failure-receipt write error coincided, the general run retained its checkpoint for review. Waiting and terminal events are distinct. [Task transaction](../../../runtime/crates/jeeves-state/src/tasks.rs) · [Dependency wake](../../../runtime/crates/jeeves-app-server/src/task/mod.rs) · [Cancellation faults](../../../runtime/crates/jeeves-app-server/src/task/waits_tests.rs) |

**What still differs.** The general ReAct harness obtains the host's model, permissions and tool port, and persists observations per tool. The reviewed driver persists a frozen proposal and queries the designated receiver. Each reads its own checkpoint and permission evidence. The host selects the adapter by the admitted run identity and takes one recovery snapshot. At this stage the standalone binary exercised document ReAct and deterministic work. Section 27 covers the subsequent general tool migration. [Recovery inventory](../../../runtime/crates/jeeves-state/src/checkpoints.rs) · [Reviewed driver](../../../runtime/crates/jeeves-engine/src/workflow.rs) · [Standalone tests](../../../runtime/crates/jeeves-engine-local/tests/process.py)

The remaining §2 rows retain the Assistant handoff, capability packs, context accounting and shell boundaries described in §25. The schema-21 development bundle was imported twice into schema 39, preserving 240 messages, 13 runs, 303 operations, 110 approvals and 295 model requests. A damaged import was rejected and rollback verified. The recurring Feishu and report tests use controlled receivers. Live model comparison, real devices and hosted drain/wake still require their separate acceptance environments. [Import rehearsal](../../../scripts/smoke-storage-cutover.py) · [Feishu](../../../scripts/smoke-periodic-feishu.py) · [Weekly report](../../../scripts/smoke-weekly-report.py)

The main-chat integration test handed off two general tasks, retried the same message, followed up on one task and decided its next approval after reconnecting. Each initial task recorded one file write. The scripted model now reads the file during self-check. The original fixture wrote the self-check instructions into the deliverable. [Interaction test](../../../scripts/smoke-interaction.py) · [Scripted reviewer](../../../scripts/smoke-desktop.py)

## 27. General tool execution in the standalone Engine and workbench

Both hosts ran the same approved MCP send against a controlled inbox. The receiver appends the arguments and flushes them to disk on every call, with no deduplication. Each host passed normal delivery, interruption before approval, interruption after receipt but before acknowledgment, and discarded acknowledgment. DeepSeek Flash made 2, 3, 2 and 2 physical HTTP requests per host respectively, all HTTP 200. Every case produced one received note and one terminal completion. Workbench acceptance used task RPC and the one-time approval response. A scripted model covers the same matrix separately. [Standalone entry](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) · [Workbench entry](../../../runtime/crates/jeeves-app-server/src/turn/execution.rs) · [Process acceptance](../../../scripts/smoke-general-react.py)

The first tool checkpoint clears the transient start input, so the model and connector binding must survive separately on the run. With an unresolved dispatch, two drives or restarts held for reconciliation and made zero new model requests. Confirmed absence required fresh approval. When the inbox contained the note, the owner recorded its evidence and resumed reporting. The harness checked the task summary and external inbox independently. [Operation checkpoint](../../../runtime/crates/jeeves-react-runtime/src/checkpoint.rs) · [Reconciliation](../../../runtime/crates/jeeves-react-runtime/src/recovery.rs)

## 28. General task admission through the owner’s final receipt

The workbench and the local Engine use the same commands to start a general run, validate its checkpoint, record the owner’s reconciliation and settle the final receipt. The workbench supplies chat handoff evidence, device state, UI approval and task notifications. A stopped run retains its original identity. A durable outstanding operation blocks even a checkpoint whose message history is empty. [Execution boundary](../../architecture.md) · [Transaction regression](../../../runtime/crates/jeeves-state/src/admission_tests.rs)

The browser entered a real assignment in the main conversation, opened Work and clicked Allow once after reading the outgoing arguments. The controlled receiver flushes each incoming note to disk and accepts duplicates. In each interrupted case two restarts left the task waiting for human evidence and made zero model requests. After completion, another restart and replay of the original chat submission left one task run, one terminal receipt and one main-chat delivery. The goal had no machine acceptance criteria, so the completion carries `produced_unverified`. The test independently counted the receiver’s notes and checked the receipt number. [Browser and process test](../../../scripts/smoke-general-handoff.py) · [Receiver](../../../scripts/smoke-general-react.py)

| Interruption | DeepSeek Flash HTTP 200 | Workbench approvals | Received notes | Main-chat receipts |
|---|---:|---:|---:|---:|
| Normal | 6 | 1 | 1 | 1 |
| Before approval | 7 | 1 | 1 | 1 |
| Approved, before inbox write | 7 | 2 | 1 | 1 |
| Inbox written, reply outstanding | 4 | 1 | 1 | 1 |
| Receiver exited without a reply | 4 | 1 | 1 | 1 |

The two approvals in the third row cover separate attempts. The first approved process stopped before its inbox write. The owner confirmed absence and reviewed a fresh request. The scripted model also tried to send again during its normal self-check. The Engine returned the existing receipt and the inbox stayed at one note.

A further restart test aged the checkpoint by 48 hours after the receiver wrote the note and before it acknowledged delivery. The previous startup path abandoned the checkpoint with an outstanding operation. The Engine now checks the operation before applying automatic expiration. The real-model rerun made five HTTP requests, required one workbench approval and produced one external note and one main-chat receipt. [Automatic recovery](../../../runtime/crates/jeeves-react-runtime/src/restore.rs)

## 29. General task rounds and verified delivery

The workbench previously owned the correction loop, goal judge and self-check. The independent general command capped the task at one round and could settle directly on model end-of-turn. Both entry points now call the [Engine round driver](../../../runtime/crates/jeeves-react-runtime/src/driver.rs). The [workbench adapter](../../../runtime/crates/jeeves-app-server/src/turn/driver.rs) and [standalone adapter](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) supply execution and host capabilities. [Assessment](../../../runtime/crates/jeeves-react-runtime/src/driver/assessment.rs) decides whether to continue, stop for attention or settle. Each task round can reread the requested file bytes when it starts with fresh model context.

The [process test](../../../scripts/smoke-general-rounds.py) assigns a copy from an inventory source into a JSON artifact under a fixed acceptance condition, numeric `/count == 37`. The controlled source initially reports 36. After the first failed measurement commits, the test blocks the next request before upstream dispatch, kills the host, updates the source to 37, then restarts the same run. Both real DeepSeek Flash runs read the new evidence and passed. The test compares the delivered file hash to the verification record. One further restart and replay added zero model requests and zero terminal receipts.

| Entry point | Successful upstream HTTP requests | Checks in original run | Final receipts |
|---|---:|---|---:|
| Standalone command | 10 | Fail, pass | 1 |
| Workbench task RPC | 9 | Fail, pass | 1 (also posted once to main chat) |

The scripted suite also interrupts the single self-check, exercises the human goal judge, restores consecutive stalls and injects a failed continuation write. In the last case the failed measurement and next checkpoint roll back together, leaving the task open for attention. This acceptance measures local artifact delivery through the independent process and the workbench protocol.

A second scripted regression enables optional planning. The standalone host previously saved the initial plan but omitted it from the first model request. Both hosts now use the same plan prompt assembly. The regression checks the first version actually reaches the initial model request and the revised version reaches execution after restart.

## 30. Open work against the target architecture

Source reviewed at `9aef81e`. Section 25 records the earlier local acceptance. Sections 27–29 subsequently established shared general tool execution, approval, reconciliation, rounds, self-check, verification and terminal receipts. The nine rows below revisit the original source matrix in section 2.

| Matrix boundary | Current implementation and open work | Exit evidence |
| --- | --- | --- |
| Main chat and Assistant | Intake and delegation have moved into Assistant. Device access, session interaction, approval cards and views belong in the host. L8 still needs device evidence for follow-ups and retrieval across multiple runs of one task. [Assistant](../../../runtime/crates/jeeves-assistant/src/lib.rs) | Follow up on the same task across the workbench and a paired device and read the artifact and receipt for each Run. |
| General tasks and runs | Both hosts now use the Engine wait, pause, signal and claim rules. The independent command admits subsequent runs on the original task. | Section 31 records the fault tests for this row. Cross-device retrieval remains in the Main chat and Assistant row. |
| ReAct and kernel dependencies | Both hosts use the shared round ledger. The standalone command adds models and MCP through its default `react` feature. Minimal and default builds share approval, delivery and recovery. | Section 34 verifies round storage. Section 36 verifies the resolved minimal dependency tree, delivery and recovery across builds. |
| Persistence and development data | Two v21-to-v39 imports from a development copy preserved the recorded counts. Corrupt imports and rollback were exercised. Switching the actual workspace, accounts and clients requires its own release decision. [Cutover rehearsal](../../../scripts/smoke-storage-cutover.py) | Take a quiesced snapshot of the designated environment, verify worktrees, credential references, artifacts and pending operations, and confirm one active writer. |
| Recurring triggers and execution | Generic cron and signed-event admissions bind an Engine occurrence. Section 32 records worker fencing, skip history and delivery faults. | Cross-host takeover on a real cluster still needs deployment evidence. |
| Permission and external effects | Sections 26–28 cover approval, unknown sends and atomic completion. The workbench supplies an authorized command verifier; the independent host supplies files, configured MCP tools and local approval. Actual Feishu adapter code has been exercised against a controlled receiver. [Command port](../../../runtime/crates/jeeves-app-server/src/turn/accounting.rs) · [Standalone capabilities](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) | Verify approval, revocation, device stop and readback for each advertised capability. If the independent host is to support command checks, exercise refusal and recovery through an authorized execution port. |
| Specialist capabilities | Mapped collection research and the existing public research session both use versioned registrations. The shared ReAct adapter owns source selection and report verification across both hosts. [Registry](../../../runtime/crates/jeeves-react-runtime/src/capability_pack.rs) · [Public procedure](../../../runtime/crates/jeeves-react-runtime/src/public_research.rs) | §§39–40 verify local registration, upgrades, restart, citations and single delivery. Hosted failover remains open. |
| Context and metering | Section 35 covers goal judgement. Section 37 covers general tasks with an explicit evidence scope. Both hosts retained the revision, read authority and original Run under the same permission mode. | Section 38 verifies connector upgrades and live-model reads on both local hosts. Hosted deployment and the two-model release comparison remain open. |
| Wire, clients and hosting | Workbench and Runtime check wire revisions, and RunView uses a generated status enum. Section 33 records the cross-language fault evidence. | Hosted tenants retain a resident replica. Scale-to-zero still requires a generation-fenced drain and wake contract and real cluster recovery tests. |

This review reran the architecture gate, six general-round process cases, 33 scheduler tests, nine job-wait tests and one recurring routing test. All passed. The standalone normal dependency tree includes MCP and wire and excludes app-server and Assistant. This review made zero live model requests. Section 29 records the preceding live measurements for this source version.

Two release evidence sets remain open. Section 4 calls for at least three trials of each relevant strategy and fault point in F01–F08. The individual reports have yet to be accounted for at that granularity. Section 5 calls for a frozen baseline and candidate, L1–L8 on two real model routes, independent blind assessment and usage/cost results. Existing DeepSeek runs and scripted replays contribute partial evidence.

## 31. General task waits, human pause and per-run receipts

Both hosts obtain wake decisions from the [shared wait logic](../../../runtime/crates/jeeves-react-runtime/src/waits.rs). The workbench supplies a timer, connectors and an execution slot. The local owner drives the standalone command. A paused task can receive matching input. Human continuation restores the original Run's wait, and the successful claim commits the evidence with the checkpoint. A stable request key admits a subsequent Run of the same Task. The standalone host's tool configuration still determines which jobs it can launch.

The [process test](../../../scripts/smoke-general-waits.py) replays input on each host, tries to change an existing event's data and injects a transaction failure while writing the resumed checkpoint. Both hosts make zero new model requests during pause and rollback. After restart the database records one claim for the original Run. Each of two runs on the same Task has one terminal receipt. Replaying the follow-up request adds no receipt. A separate standalone case pauses a model request before its response and checks that the late tool call never executes. These tests use a controlled model fixture.

## 32. Generic cron and signed events

The [Engine](../../../runtime/crates/jeeves-react-runtime/src/triggers.rs) owns the execution lease, dispatch state and stored result. Clock and signed-event adapters supply authorized input. Cron uses a general Task Run. Event adapters hand their prepared bodies to the existing periodic delivery driver. The [operations guide](../../operations.md#schedule-recovery-and-delivery) covers recovery, skip history and notification review.

The [cron process test](../../../scripts/smoke-cron-execution.py) takes over an expired lease, injects result projection and file acknowledgement failures, then kills the sender after HTTP receipt and before acknowledgement. One run produces one complete file and one HTTP request. A separate in-flight model interruption leaves one attempt held for review. The [signed-event test](../../../scripts/smoke-recurring-work.py) exercises duplicate packets, lease expiry, failed handoff and restart. The matching action executes once and delivers one source-linked message to main chat. These checks use local processes, a controlled model and controlled receivers. The event test exercises both self-hosted and local managed routing.

## 33. Workbench protocol negotiation and run history

`just smoke-web --protocol` connects Chrome, the Go gateway and the Rust Runtime in a disposable workspace. It checks discovery, explicit agreement, the incompatible-request error and readback of all six run states. A corrupt history row fails the read. An injected success response with the wrong revision keeps the browser at connection setup. Restoring the real response preserves the unsent draft on retry. Run history uses fixture rows and the test makes no model calls. [Protocol contract](../../protocol.md#capability-negotiation) · [Cross-language test](../../../scripts/smoke-web-protocol.mjs)

## 34. Multi-round storage and goal evidence

Both hosts bind the task, run, session and turn when constructing the round driver. The [round ledger](../../../runtime/crates/jeeves-react-runtime/src/round_ledger.rs) reads execution evidence and commits verification and the continuation checkpoint together. A genuinely empty history is valid input to a goal judge. A history read failure leaves the task in need of attention with the reason recorded.

The [two-host fault test](../../../scripts/smoke-general-rounds.py) inserts an unreadable history row after a successful tool write and checks for zero judge calls and zero final deliveries. A separate injected continuation failure checks that both the verification record and the next checkpoint roll back. Both cases use a controlled model.

A separate DeepSeek Flash replay exercised the shared ledger with a file acceptance condition. Both hosts first wrote 36, resumed the original Run after interruption, then wrote the corrected count of 37. Each host made eight upstream requests (all HTTP 200) and produced one final receipt. Replaying the settled Run added zero requests and receipts.

## 35. Goal evidence on both hosts

The [round fault test](../../../scripts/smoke-general-rounds.py) inserts an old exchange exceeding 8000 characters and a short recent correction into the original session. It inspects the request received by the controlled judge on each host for the original assignment, intact current reply, correctly attributed correction and explicit history omission. The first verdict requires another round. The process restarts during that round, the second verdict passes and one terminal receipt is recorded. An oversized current reply on each host results in zero judge calls and zero final deliveries. [Judge evidence contract](../../internals/06-app-server.md)

## 36. Minimal standalone Engine build

The [dependency check](../../../scripts/check_architecture.py) inspects resolved production and build dependencies with defaults disabled. The only workspace packages are the standalone host, Engine, configuration and shared settings types. The protocol exports the same settings definitions to TypeScript and JSON Schema.

`just smoke-engine-builds` runs the [process tests](../../../runtime/crates/jeeves-engine-local/tests/process.py). A crash before receipt requires a new review after absence is confirmed. A crash after receipt recovers the existing receipt. Each case records one physical insert. Separate cases cover grant expiry and revocation, contradictory receiver evidence and checkpoint version handling. Across builds, the default host admits a copy, the minimal host prepares and approves it, the default host delivers, and the minimal host replays and reads the same receipt. The minimal host refuses to execute or approve existing model work. Revoking an outstanding grant there prevents dispatch on the default host. Copy cases make zero model requests. The model cases use a controlled provider and receiver.

## 37. Evidence scope and owner revisions across host restarts

The standalone driver previously omitted the per-request compaction budget. Running workbench revisions depended on in-memory steering. Both hosts now read durable revisions for the original Run, share the compaction budget and check for changes before acting on a model response. An evidence task binds each permitted tool to complete argument objects at creation. [Shared round](../../../runtime/crates/jeeves-react-runtime/src/round.rs) · [Owner revisions](../../../runtime/crates/jeeves-react-runtime/src/revisions.rs) · [Read authority](../../../runtime/crates/jeeves-tools/src/permissions.rs)

`just smoke-general-context` runs one inventory assignment through each host. Both sources are installed under Standard permission. The owner authorizes one inventory page and changes the ceiling from 90 to 24 and then 17 while the observed count is 37. One process kill follows the revision commit. Another follows a compacted request containing that revision. Each case resumes the same Run and Turn, delivers 17 with the authorized source’s random receipt, and records one physical read. Requests for a different tool, a different page on the authorized tool and a direct file read yield no evidence. All four cases use local processes and a controlled model. [Fault test](../../../scripts/smoke-general-context.py)

## 38. Connector upgrades during an evidence-bound Run

Previously a restarted task could resolve the same tool name and arguments against a replacement connector. Both hosts now persist the source proof at admission and compare the installed source before giving the model another turn. A compatible local release must match an entrypoint digest approved at admission and still trusted at recovery. Newly registered reads stay outside the original grant. A mismatch leaves the original Run waiting for human review. [MCP identity](../../../runtime/crates/jeeves-mcp/src/evidence.rs) · [Grant comparison](../../../runtime/crates/jeeves-tools/src/evidence.rs) · [Run recovery](../../../runtime/crates/jeeves-react-runtime/src/evidence_scope.rs)

`just smoke-evidence-upgrade --live` ran the same inventory assignment through the workbench task API and standalone Engine with DeepSeek Flash. Each host read inventory 37 on v1, accepted a revised ceiling of 17, then suffered a process kill before the next provider request. With the pre-authorized v2 each read only the seal page after restart and delivered 17 with its random seal, once on the original Run and Turn. Each made three successful provider requests. With a version first trusted after admission each made one successful request before the kill, then zero provider requests, connector reads or deliveries after restart. Across the four cases the provider returned eight HTTP 200 responses. The process boundary and MCP connector were local; the provider was remote.

`just smoke-evidence-upgrade` exercises ten conditions per host with a controlled model. They cover a compatible release, a version trusted too late, a changed schema, missing server identity, missing original proof, a changed resource, changed bytes under the same version, revocation, missing read scope and a changed endpoint. The test counts physical reads and final receipts, inspects the compacted requests, and explicitly attempts an extra tool and an unauthorized page. After a schema mismatch, restoring the original connector still requires human resume. This covers the local evidence connector upgrade; specialist pack upgrades and hosted failover remain open. [Fault harness](../../../scripts/smoke-evidence-upgrade.py)

## 39. Registering and upgrading a specialist research pack

The [textile exhibit registration](../../../capability-packs/textile-light.json) supplies two collection procedures and maps each named source to an exact MCP call. The established research pack specializes in merchant and timetable evidence. This trial used an exhibit light logger and two distinct accession records. The registration contains all collection-specific rules and mappings. Workbench and standalone use the same general ReAct driver, owner grants, operation ledger and delivery receipt. The pack's required sources must all be authorized. Additional owner grants do not extend its mapped scope. [Registration and release digest](../../../runtime/crates/jeeves-react-runtime/src/capability_pack.rs) · [Original evidence and delivery check](../../../runtime/crates/jeeves-react-runtime/src/evidence_scope.rs)

| DeepSeek Flash trial on each host | Physical reads and result per host | Successful provider requests per host |
| --- | --- | --- |
| Kill after the meter read; install v2 and restart with v1 retained | Original Run and Turn read the case meter once and only the exhibition card after restart. At 62 lux v1 returned SHADE with that card's random token. One final receipt survived another restart. | 3 |
| New assignment after the upgrade | Admission refused the old grants. With explicit authority for the reserve card, v2 read the meter and that card, returned DISPLAY at 62 lux with the new token, and delivered once. | 3 |
| Withdraw v1 during the interruption | One meter read before the kill. The original Run waited for review across two boots, with zero further reads, provider requests or deliveries. | 1 |

These six local workbench RPC and standalone trials made 14 successful remote provider requests against controlled collection records. The scripted suite exercises eight conditions on each host. Besides upgrade and withdrawal it changes the old rules in place, remaps the source, damages the saved pin, changes the connector resource, withholds a mapped read, and withdraws v1 after both reads while the final model request is outstanding. A model claiming completion without the accession record previously delivered; the shared driver now checks every mapped call against successful operations of the same Run before settlement. The fixture also requests an additional owner-granted staff record outside the declaration. The connector received zero staff reads. Restoring an altered declaration leaves human resume necessary. Model interpretation of collection policy was measured by checking the exact result and token; the Engine mechanically verifies version identity, source coverage and receipt cardinality. [Reproduce with `just smoke-capability-pack` or add `--live`](../../../scripts/smoke-capability-pack.py)

## 40. Public research through the registered procedure

The workbench's existing quick reply and durable research command now resolve the bundled public research pack. The standalone program accepts the same durable command. The shared admission path binds the owner questions, source grants, tool identities and release digest. Both hosts use the ordinary ReAct loop. The pack retains its page receipts, verbatim citations, partial findings and merchant conflict checks. Existing evidence remains readable. A historical task lacking its original authority stops for review. [Registration](../../../runtime/crates/jeeves-research-pack/public-research.json) · [Run storage](../../../runtime/crates/jeeves-state/src/research.rs) · [Citation verification](../../../runtime/crates/jeeves-research-pack/src/verification.rs)

The live acceptance used DeepSeek Flash with two exact Google Public DNS HTTPS URLs at `8.8.8.8/resolve`, querying NS for `example.org` and `example.net`. The workbench admitted the assignment through main-chat `interaction/start`. Both processes were killed after the first page was saved. Release 2 selected the alphabetically last hostname. After restart each original Run used release 1 and cited the first hostname in each observed answer array, respectively `katelyn.ns.cloudflare.com.` and `betty.ns.cloudflare.com.`. Each completed Run had two fresh reads, two complete receipts with matching requested and effective URLs, and one final report. A further restart left the same Run, Turn and single delivery. With release 1 withdrawn after page one, each host held the original Run through two restarts with zero subsequent model requests, reads or deliveries.

| Live case | Workbench successful API requests | Standalone successful API requests |
| --- | ---: | ---: |
| Upgrade retaining release 1 | 5 | 5 |
| Withdraw release 1 | 1 | 2 |

`just smoke-public-research` passed eleven controlled process cases per host. They cover retained, withdrawn and modified releases, missing bindings, changed or lost grants, damaged page evidence, forged and overlong quotations, redirect refusal, and withdrawal after collecting both pages but before delivery. The receiver counts actual fixture GETs, including an attempted read outside the allowlist. The live variant uses the public resolver. These tests exercise the workbench protocol and standalone processes on one machine. [Reproducible fault and live tests](../../../scripts/smoke-public-research.py)

## 41. Authorized command verification on both Engine hosts

The workbench host previously owned `ExecRunner` and `exec_policy`, leaving `Acceptance::CommandSucceeds` skipped on the standalone Engine. Both hosts now share the authorized command runner and policy builder in `jeeves-react-runtime`, and `jeeves-engine-local` canonicalizes its task workspace and binds `run_command` and `CommandRunner` through the same `ToolRegistry::admit_call` and sandboxed `execute_process` gate. [Shared runner](../../../runtime/crates/jeeves-react-runtime/src/command_check.rs) · [Standalone wiring](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) · [Workbench wrapper](../../../runtime/crates/jeeves-app-server/src/command_check.rs)

`just smoke-command-checks` exercises four controlled conditions on both `standalone` and `workbench`: `exec_off` (`Skipped("exec off")`, zero command runs), `denied` (explicit owner denial of `run_command`, zero command runs), `revoked` (switching the owning session to `readOnly` in-flight on workbench or across restart on standalone, zero command runs), and `recover_and_pass` (exit 1 on round 1, `SIGKILL` before round 2 completion, restart on the same `Run`, and exit 0 with `checks/check-*.log` evidence and one terminal `done` receipt). [Command check acceptance](../../../scripts/smoke-command-checks.py)

## 42. Per-Run deliverables, receipts and cross-layout follow-up

`task_artifacts` previously keyed rows only by `(task_id, path)` and `task/artifacts` returned only the latest delivery receipt, overwriting earlier runs' outputs when a task was followed up. Migration `0046` adds `task_run_artifacts` keyed by `(run_id, path)`, `task/runs` attaches each run's `delivery` receipt on `RunView`, and `task/artifacts` accepts optional `runId` (`TaskArtifactsParams`) to read that run's recorded artifacts and receipt without conflating workspace state from later runs. The shared Vue task center and `TaskDelivery.vue` render a per-run selector when multiple runs exist. [Schema migration](../../../runtime/crates/jeeves-state/migrations/0046_run_artifacts.sql) · [Task RPCs](../../../runtime/crates/jeeves-app-server/src/task/mod.rs) · [Task center UI](../../../web/src/TaskDelivery.vue)

`task_runs_and_artifacts_preserve_per_run_deliveries_and_files` and the TS `useTasks` test verify distinct per-run artifacts and receipts in storage and UI state. `smoke-interaction.py --browser chrome` exercises three runs on one task across desktop (1280px) and phone (390px) viewports through the Go gateway, including main-chat follow-up from the phone view, approval from phone, and switching across `Run #1`, `Run #2` and `Run #3` in `TaskDelivery.vue` to inspect each run's receipt and `report.txt` snapshot. Paired native Mac hardware (`L8` across a paired Mac relay), real K8s `IdleSnapshot`/`PrepareDrain` scale-to-zero, the full 3-trial F01–F08 rollup, two-provider L1–L8 live comparison, and Phase 4 production cutover remain open. [Cross-layout browser test](../../../scripts/smoke-task-receipt.mjs) · [Interaction smoke](../../../scripts/smoke-interaction.py)
