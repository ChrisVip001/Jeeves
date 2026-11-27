# Architecture 2.0 Phase 0 · Execution contracts

[简体中文](contracts.zh.md) · [Current](current.md) · [Target](target.md) · [Migration and validation](migration.md)

## 1. Entities, identities and ownership

These are proposed internal contracts. Type and table names must survive the Phase 1 slice. IDs resolve within authenticated tenant/workspace and owner boundaries, without a fallback to the latest object.

| Entity | Authoritative owner and invariants |
| --- | --- |
| Conversation / Request / Turn | Conversation application. A request preserves human input, origin, digest and idempotency key. A Turn belongs to a Conversation and may link a Run. A Task need not belong to a Conversation. |
| Task / GoalRevision | Task Runtime. Durable objective, constraints, workspace, dependencies, budget and verification spec. Append revisions. Human authorization activates a draft goal. One task can have multiple runs and immutable past deliveries. |
| Run / Step | Execution Runtime. A Run has a typed parent of Interaction, Task, Occurrence or authorized ParentRun. RunId is not TurnId. It pins admission/profile revision and useful step boundaries, not each streamed token. |
| Operation / Observation | Effect Gateway. Operation identity is derived from run, step and stable ordinal, with prepared input digest. Provider call IDs are correlation only. Reads can have observations. Model reasoning is not an external operation. |
| Checkpoint / ModelAttempt | Runtime and Model Gateway. Checkpoints pin versions, consumed inputs and evidence watermarks. Model invocations and physical attempts are counted separately. Reported usage is charged once. |
| Artifact / Evidence / Delivery | Artifact, Verification and Delivery services through the Runtime transaction. Content version and provenance are immutable. Delivery binds proof and destination to a run. Produced-unverified is not verified. |
| Responsibility / Occurrence | Trigger Service owns reviews, definition revisions and event/schedule admission. Runtime executes one run per admitted occurrence. The occurrence records revision and trigger key, but dedupe also fences across revisions. Pause/expiry block new admission without rewriting the record. |
| AgentDefinition / ProfileSnapshot | Host registers definitions and Runtime pins versions of strategy, capabilities and verifier, model/tool needs, permissions reference, memory scope and budget. Add an AgentInstance only for independent authority or persistence. Descriptors cannot grant permission. |

## 2. Commands, lifecycle and transactions

- `AdmitRun(origin, revision, idemKey, profileRef)` checks actor, tenant, objective, dependencies, workspace, capacity and budget before routing or tool use. Claim, run, checkpoint and admitted event are atomic. Matching retries return the same run, mismatched payloads are rejected. Lightweight chat has the same pre-dispatch guarantees.
- `AcquireLease / Renew / Pause / Cancel / Resume` use expected revision or an increasing epoch. Only one owner can mutate a runnable run. Stale workers cannot overwrite later state. Run distinguishes queued, running, waiting(reason), paused, needs_review and terminal(result). User pause wins over background events.
- `Strategy.decide(RunInput, CheckpointView, Observations, BudgetView) → DecisionBatch` returns proposals, not permission. The Runtime validates and drives model, operations, waits, verification and delivery. Independent verified reads can run concurrently, with observations returned in proposal order, before dependent work can act.
- `CommitBoundary` couples operation results, checkpoint/usage cursor, events and subsequent state. Final settlement couples delivery and approved evidence, run/task terminal state and durable outbox. Files and external endpoints are not in this transaction. Capture verifiable bytes first and reconcile orphan/missing references.
- `CheckpointEnvelope` carries version, strategy identity, run, input revision, lease epoch, sequence, consumed keys, pending decisions, observation refs, budget cursor and bounded strategy state. An optional provider continuation reference stays pinned to wire/model. Unreadable or unsupported state stops for review. No guessing from chat summaries or replaying effects.

## 3. Permissions, effects and human decisions

| Stage | Rule |
| --- | --- |
| Propose/prepare | Validate schema, resolved resource and immutable parameters. Record class, tool version, digest, destination and redacted preview. Preserve the hard fences for workspace, sandbox, network and executor leases. Tool descriptions or untrusted content cannot prove a read class. |
| Authorize | Intersect workspace policy, actor, origin, connector gate and resource scope. Bind human approval to operation, prepared digest, principal, destination, policy revision and expiry. Revalidate after waiting and consume once under a fence. Preserve distinct once, session and persistent consent. |
| Dispatch | Durably record `DispatchAuthorized` with generation and declared idempotency capability before calling the adapter. Keep never-dispatched distinct. A committed intent is not evidence of receipt. Retry only known non-dispatch or the same guarantee-backed idempotency key. |
| Observe | The executor emits typed success, known failure or unknown plus evidence and optional lookup handle. No string-prefix inference. Interrupted in-flight writes and partial changes require evidence. No implied multi-file rollback. |
| Reconcile/continue | A human supplies operation ID, expected checkpoint digest, typed resolution and evidence ref. Reconciliation does not execute or resume. Read-back uses the same account/resource boundary. A write retry needs a fresh valid decision or the same safe key. |

Separate `BestEffortNotice` from `RequestedDelivery`. Best effort can be loss-tolerant or at-least-once if declared. A requested delivery has a durable ID/version/destination, explicit run dedupe and reconciliation. Local queue acceptance, HTTP acknowledgement, receipt lookup, human verification and readership are separate facts. Do not upgrade historical unknowns.

## 4. Context, budgets and verification

- Context is derived from immutable request, amendments, remaining work, evidence references and live decisions. Add scoped memory, skill and summary data without turning it into authority. Compression cannot change those contracts. Tool spill is addressable or explicitly unavailable. Record estimates separately from observed usage and avoid logging unnecessary sensitive content.
- The Model Gateway records logical purpose and physical attempts, including routing, planning, execution, compaction, judge, title, delegation, memory, recurring and vision. Separate estimated/reserved/known/billed/unknown. Reconcile hosted proxy and provider records by ID where supported. Fail closed before a tool when usage cannot be safely accounted. Do not infer missing usage.
- `Verify(spec@rev, candidate, committedEvidence) → VerificationReport` publishes independent per-check evidence and failure reasons. Separate fact checks from model review, route command checks through normal effect controls and bind immutable outputs to the exact run and contract. Only corresponding receipts can release dependent work.

## 5. Wire and deployment boundary

Map the domain to Rust DTOs and generate TS/JSON. Generate or contract-test necessary Go envelopes rather than implementing another state machine. Use wire versions, discriminated states, and cursors/resync for durable data. Pings are not confirmed delivery. Keep authenticated user, channel, device and control-plane allowlists distinct and verify object ownership in Runtime.

`IdleSnapshot` exposes only generation and necessary summaries of active work, unsettled effects and next wake. `PrepareDrain(epoch)` fences new claims and either settles admitted work or records uncertainty. New events invalidate the pending drain. Keep ongoing subscriptions/timers resident until a waking protocol is verified. Swift/Tauri/TS executors carry target handles, permission evidence and observations, not workflow state.

Reusable primitives live in [operations](../../../runtime/crates/jeeves-state/src/operations.rs), [checkpoints](../../../runtime/crates/jeeves-state/src/checkpoints.rs), [grants](../../../runtime/crates/jeeves-state/src/grants.rs), [request accounting](../../../runtime/crates/jeeves-state/migrations/0003_request_accounting.sql) and [wire](../../../protocol/src/protocol/v2.rs).
