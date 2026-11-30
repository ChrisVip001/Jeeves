# Jeeves App-Server Decomposition and Module Boundary Design

English | [简体中文](app-server-decomposition.zh.md)

This document defines the target decomposition of `applications/engine-server` (`jeeves-app-server`) into a thin JSON-RPC host aligned with [architecture.md](../architecture.md), `Codex app-server`, `OpenCode`, and `pi` layering principles.

**Status.** Stages 1 and 2 have landed on `codex/architecture-2-execution`. The edge hosts (task browser, selected Mac window, paired devices and approval push) live under `hosts/` and never receive `&Server`; `image_meta` sits in `jeeves-provider`. All 110 RPC methods are routed through thin per-domain files under `rpc/`, each under 150 lines and doing only parse–call–respond. `Server` is composed of `EngineHandles`, `SessionControls` and `HostConfig` from `server/context.rs`; the model, capability and connector handlers are slice-taking domain functions, with thin delegates only where the CLI still needs them. Every production SQL statement is now in `jeeves-state`; only test fixtures create their own rows. Stage 3b–3d have landed: completion delivery, recurring responsibilities and the resident scheduler now live in `applications/assistant` and are mounted through `AssistantExtension` with narrow `AssistantHost`/`EventOutlet` injection. The `assistant` Cargo feature is default-on; `--no-default-features` leaves `engine/*`, `applications/engine-local` and headless `applications/engine-server` (Session/Turn/Task/Memory JSON-RPC) compiling without the product crate. The assistant-gated main-chat interaction, document delivery and pending-approval helpers remain in `applications/engine-server` and are the remaining stage 3 move. Stage 4 has begun: background jobs (`jobs.rs`, `jobs_buffer.rs`, `jobs_worktree.rs`, `job_delivery.rs`) and their tests now live in `jeeves-runtime`, with the host injecting only an opaque execution-owner handle; `approval.rs` also lives in `jeeves-runtime` behind injected approval-sink and push traits, followed by `agents_md.rs` and `ledger_writer.rs`; `subagent.rs` now lives in `jeeves-harness` behind a `SubagentHost` that assembles tools and prompt text. Turn-local capability derivation, attachment loading and session naming (`turn_capability.rs`, `turn_attachments.rs`, `turn_title.rs`) now live in `jeeves-runtime`; callers pass a home path or a `Chat` handle rather than `&Server`. Generic coding worktree creation and Git checkpoint mechanics (`task_worktree.rs`, `task_git.rs`) also moved to `jeeves-runtime`; the host keeps only task locks, protocol views and event publication. Session policy notes, permission views and approval-broker assembly also moved into `jeeves_runtime::permissions`; the host retains only permission-change side effects. Startup recovery age parsing and reporting (`resume_timing.rs`) also moved to `jeeves-runtime`; checkpoint-driven `resume.rs` orchestration remains host-owned. Stage 4i moved the single-writer event frames and the `EventOutlet` contract into `jeeves-runtime`, together with turn context/interruption, history loading and folding, prompt assembly and the context budget; the host implements `TurnStores` over its existing state slices. Stage 4j moved generic task files, review snapshots, workspace roots, notices, human reconciliation and coding integration behind `TaskHost`. Stage 4k moved ordinary-chat operations, task inputs, turn accounting, failure finalization, settlement and the shared `FinishedTurn` shape behind `TaskInputHost`/`SettlementHost`, plus lifecycle IDs and retry outlets. Non-test Rust source under `applications/engine-server/src/` was 19,142 lines at `f582f26` under the same non-test-file count. Stage 4l moved the browser, desktop and approval-push host cores, shared control leases and task binding into `jeeves-assistant`; the server retains only RPC-side adapters. Stage 4m moved task contract admission/recovery guards, Git checkpoint RPC mechanics, durable handoff reconstruction, worker dispatch and wait polling behind expanded `TaskHost`/`AssistantHost` ports. Stage 4n moved full turn execution into `jeeves-harness` behind `TurnHost`/`TurnExecutionHost`; product-specific routing, receipts, model resolution and research capability checks stay in the host. Stage 4o moved turn entry, initial execution, finalization, lifecycle guards and the round-driver adapter behind the same ports. Stage 4p moved checkpoint reconciliation and recovery into `jeeves-harness` behind `ResumeHost`; the workbench keeps only a spawn facade. Stage 4q moved generic task views, history queries and artifact projection into `jeeves-runtime::task_service` behind `TaskServiceHost`; human task lifecycle commands remain host-owned. Capability cards and their probes now live in `jeeves-mcp` behind `CapabilityHost`, and model-routing policy, profile administration and run-route bindings now live in `jeeves-provider` behind `RoutingHost`, `ModelAdminHost` and run-route helpers; the server keeps only thin adapters. Workbench schedule, approval and usage views live in `jeeves-assistant::admin`. The background memory worker and memory-center views now live in `jeeves-memory` behind `MemoryMeter`, `MemoryCenterHost` and `CompactHost`. Native connector settings, MCP tool switches and OAuth target resolution now live in `jeeves-mcp` behind thin host slices. Stage 4w moved the remaining host assembly, interaction and task lifecycle into `jeeves-assistant::workbench`. The per-domain `rpc/` routes have since been restored to `applications/engine-server`, so the JSON-RPC host owns transport, routing and thin parse–call–respond files while `Server` and product implementations stay in `jeeves-assistant::workbench`, engine crates or infrastructure crates. Non-test Rust source under `applications/engine-server/src/` is now 1,706 lines, with every route file under 150 lines. Broader host modules and final host unification stay open. Sections 1–4 below describe the starting baseline and the plan.

## 1. Current Baseline and Bottleneck

As measured on branch `codex/architecture-2-execution`, `applications/engine-server/src/` contains **189 Rust files totaling 51,413 lines** (**28,807 production lines** and **22,606 test lines**). Instead of acting as a transport and assembly shell, it currently acts as a five-layer monolith bound together by two structural bottlenecks:

1. **The `Server` God Object** ([lib.rs](../../applications/engine-server/src/lib.rs#L160-L271)): holds 40+ fields spanning SQLite stores, model routing tables, MCP live state, browser/desktop executors, approval queues, active turns, and background workers. Because nearly every internal module accepts `&Server`, core execution logic cannot be reused by `applications/engine-local` or tested without booting the full server.
2. **A single-file RPC switchboard** (`dispatch.rs` (since split into `rpc/` by stage 2)): 1,163 lines handling 110 JSON-RPC methods with inline parameter validation, direct SQL queries, and cross-domain branching.

## 2. Module Ownership and Target Mapping

Every production module currently inside `applications/engine-server/src/` maps cleanly to one of five architectural owners:

| Current `engine-server` module(s) | Prod lines | Target architectural owner | Extraction strategy |
| --- | ---: | --- | --- |
| `turn/` (16 files), generic `task/` lifecycle/worktree/review/dispatch/waits/inputs/operations (15 files), `jobs*` (4 files), `approval.rs`, `pending_approvals.rs`, `resume*`, `subagent.rs`, `ledger_writer.rs`, `agents_md.rs`, `control_lease.rs`, `completion_delivery.rs` | ~10,257 | `engine/runtime` & `engine/harness` | Replace `&Server` arguments with focused service handles (`TurnFrame`, `TaskStore`, `ApprovalBroker`, `SubagentHost`, `TurnPromptContributor`) so `engine-local` and `engine-server` share one core. |
| `responsibility/` + `responsibility.rs` (17 files), `interaction/` (5 files), `task/document/` (4 files), `scheduler/` + `schedule_output.rs` + `wake.rs` (6 files) | ~7,104 | `applications/assistant` | Move personal-assistant workflows (recurring duties, digests, main-chat delegation, document review, local cron outbox) behind an `AssistantExtension` mounted onto the server host. |
| `browser/` (7 files), `desktop/` (4 files), `approval_push/` + `devices.rs` (5 files) | ~3,391 | Independent executor / device host modules under `applications/engine-host` or `integrations/browser/` / `clients/` | Extract browser process supervision, Mac desktop control, and VAPID Web Push + device pairing behind an `ExecutorHost` / RPC extension interface. |
| `models.rs`, `route.rs`, `run_route.rs`, `memory_worker.rs`, `memory_center.rs`, `connector_*` (5 files), `capability.rs`, `mcp_renewal.rs`, `image_meta.rs` | ~3,320 | `infrastructure/providers`, `infrastructure/memory`, `infrastructure/connectors`, `infrastructure/mcp` | Sink stateful infrastructure managers (model profiles/routes, background memory worker, connector OAuth/settings, MCP renewal) back into their owning `infrastructure/` crates. |
| `stdio.rs`, `lock.rs`, `rpc_error.rs`, `server/*` host assembly, and `dispatch.rs` | ~3,714 (target **~1,500–2,000**) | `applications/engine-server` | Keep only process ownership lock, NDJSON stdio transport, single-writer event sink, thin domain-split `rpc/` routers, and extension assembly. |

## 3. Target `jeeves-app-server` and Extension Contracts

Once decomposed, `jeeves-app-server` retains only four lightweight responsibilities:

```text
applications/engine-server/src/
├── lib.rs              # Lightweight AppServer holding CoreHandles + optional registered extensions
├── transport/
│   ├── stdio.rs        # Newline-delimited JSON-RPC stdio framing
│   ├── events.rs       # Single-writer notification/response channel
│   ├── lock.rs         # Exclusive state.db advisory daemon lock
│   └── error.rs        # Protocol ErrorObject mapping
├── host/               # Settings/store boot, EngineCore assembly, optional executor & assistant mounting
└── rpc/                # Thin domain routers (80-150 lines each: parse -> call service -> serialize)
    ├── session.rs
    ├── turn.rs
    ├── task.rs
    ├── memory.rs
    ├── config_models.rs
    └── extensions.rs
```

To preserve strict one-way dependencies (`check_architecture.py`), interaction across boundaries uses trait injection rather than reverse crate edges:

* **Engine prompt & tool hooks**: `TurnPromptContributor` and `ToolExtension` allow `applications/assistant` and device executors to contribute per-turn prompt context and tools without `engine/*` importing `applications/assistant` or `capabilities/*`.
* **Executor & device registration**: Browser, Mac desktop, and push/device hosts register their own tool adapters and JSON-RPC method handlers at server boot.
* **Domain test co-location**: Unit and module-level tests (such as `models_tests.rs`, `jobs_tests.rs`, `approval_tests.rs`, `responsibility/tests.rs`) move alongside their owning crates/modules instead of accumulating inside `applications/engine-server/src/`.

## 4. Four-Phase Incremental Execution Roadmap

Each phase must leave the workspace compiling cleanly with `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `check_architecture.py`, `cargo test --workspace`, `jeeves eval`, and `jeeves eval --replay` passing.

### Phase 1: Extract Device Executors and Sink Infrastructure Managers (~6,700 prod lines out)

* Extract `browser/`, `desktop/`, and `approval_push/ + devices.rs` out of `Server` internals into dedicated host modules/crates behind clean service handles.
* Sink `models.rs`, `route.rs`, `run_route.rs`, `memory_worker.rs`, `memory_center.rs`, `connector_*`, `capability.rs`, and `mcp_renewal.rs` into their owning `infrastructure/*` crates by replacing `&Server` parameters with explicit state/config/client dependencies.
* **Exit gate**: `Server` no longer embeds raw executor process logic or model/connector business rules; all existing tests and smokes pass.

### Phase 2: Split `Server` God Object and Decompose `dispatch.rs`

* Group the remaining `Server` fields into focused sub-contexts (`EngineHandles`, `SessionControls`, `HostConfig`) so internal modules take only the slice they actually read/write.
* Split `dispatch.rs` (1,163 lines, 110 methods) into thin domain-grouped files under `rpc/`, moving inline SQL queries into `infrastructure/storage` (`jeeves-state`) or domain services.
* **Exit gate**: Every RPC handler is a thin parse-call-respond adapter (<150 lines per router file); `just check` passes.

### Phase 3: Move Assistant Product Domain to `applications/assistant` (~7,100 prod lines out)

* Migrate `responsibility/`, `responsibility.rs`, `interaction/`, `task/document/`, `scheduler/`, `schedule_output.rs`, and `wake.rs` (plus their unit/integration tests) out of `applications/engine-server` into `applications/assistant` (or dedicated assistant sub-crates).
* Mount assistant behavior via an `AssistantExtension` trait/adapter at server boot.
* **Exit gate**: Disabling or removing `applications/assistant` leaves `engine/*`, `applications/engine-local`, and core `applications/engine-server` (Session/Turn/Task/Memory JSON-RPC) compiling and passing engine tests independently.

Landed in this phase: `schedule_output.rs`, `wake.rs`, `completion_delivery.rs`, `responsibility/`, `connector_settings/publish.rs`, and `scheduler/`. `AssistantExtension` owns the responsibility RPCs and scheduler startup; `AssistantHost` and `EventOutlet` carry the host slice. Remaining: `interaction/`, `task/document/`, and `pending_approvals.rs` are still gated by the default-on `assistant` feature and use headless fallbacks when it is off.

### Phase 4: Sink Core Turn/Task/Jobs into `engine/` and Unify Hosts (~10,000 prod lines out)

* Move `turn/` orchestration (history folding, compaction, fallback routing, checkpoint/settlement wiring), generic `task/` lifecycle/worktree/wait/reconcile logic, `jobs*`, `subagent.rs`, and `approval.rs` into `engine/runtime` and `engine/harness`.
* Unify `applications/engine-local` and `applications/engine-server` onto the same underlying turn/task engine; decouple `evaluation/runner` (`jeeves-eval`) from `jeeves-app-server` where testing pure engine invariants.
* **Exit gate**: `applications/engine-server` shrinks to ~1,500–2,000 production lines as a pure JSON-RPC host; `check_architecture.py` enforces the clean layering across all crates.

Landed so far: the background-job registry, bounded ring, worktree evidence capture, completion delivery and their tests moved to `jeeves-runtime`. `applications/engine-server` now constructs the runtime `Jobs` and injects a type-erased execution-owner handle instead of lending its `DaemonLock` type to the engine. The approval bridge moved next, with `ApprovalSink` and `ApprovalPush` carrying only the host capabilities it needs. Project-instruction discovery and ledger projection moved unchanged with their tests. The subagent loop moved into `jeeves-harness`, with `SubagentHost` supplying only host-owned tool and prompt assembly. Later slices moved turn capability/attachment/title support, coding worktree and Git checkpoint mechanics, session permission presentation and broker assembly, and resume timing helpers into `jeeves-runtime`. Stage 4i added the event frame outlet, turn context and interruption helpers, history loading/folding, prompt assembly and the shared context budget; `TurnStores` is the host port for those slices. Stage 4j added generic task file serving, review capture, workspace roots, channel notices and operation reconciliation behind `TaskHost`. Stage 4k added chat operation review, task inputs, turn accounting, failure finalization, settlement, the shared `FinishedTurn` shape and pure lifecycle helpers; `TaskInputHost` and `SettlementHost` keep product hooks in the host. Stage 4n added `TurnHost`/`TurnExecutionHost` and moved full turn execution into `jeeves-harness`. Stage 4o added shared turn entry, initial execution, finalization, lifecycle guards and the round-driver adapter. Stage 4p added `ResumeHost` and moved checkpoint reconciliation and recovery into `jeeves-harness`. Stage 4q added `TaskServiceHost` and moved generic task views, history queries and artifact projection into `jeeves-runtime::task_service`. Stage 4r moved capability cards and probes into `jeeves-mcp`; `CapabilityHost` carries only the host slice a probe may read. Stage 4s moved model-routing policy into `jeeves-provider::routing`; `RoutingHost` carries the settings, profiles, catalog, secrets and route cache. Stage 4t moved profile administration and run-route binding fingerprints into `jeeves-provider`, and workbench schedule/approval/usage views into `jeeves-assistant::admin`. Stage 4u moved the memory worker and memory-center views into `jeeves-memory`; host ports carry only the meter, ownership guard and active state those operations need. Stage 4v moved connector settings, MCP tool switches and OAuth target resolution into `jeeves-mcp`. Stage 4w moved the remaining workbench host, product interaction, task lifecycle and RPC routes into `jeeves-assistant::workbench`; the process crate now supplies only transport and process ownership.

## 5. Non-Negotiable Invariants During Migration

1. **Single `state.db` ownership**: One advisory OS daemon lock (`lock.rs`) per `JEEVES_HOME` remains enforced before recovery.
2. **Protocol stability**: All wire contracts remain defined exclusively in `protocol/` (`jeeves-protocol`), verified via `write_schema.py --check`.
3. **One-way dependencies**: `engine/*` never depends on `capabilities/*`, `applications/assistant`, `applications/ops`, or `applications/engine-server`.
4. **Zero silent regressions**: Every phase ends with green `check_architecture.py`, `clippy -D warnings`, `cargo test --workspace`, `jeeves eval`, and `jeeves eval --replay`.
