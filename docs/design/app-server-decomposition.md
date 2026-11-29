# Jeeves App-Server Decomposition and Module Boundary Design

English | [简体中文](app-server-decomposition.zh.md)

This document defines the target decomposition of `applications/engine-server` (`jeeves-app-server`) into a thin JSON-RPC host aligned with [architecture.md](../architecture.md), `Codex app-server`, `OpenCode`, and `pi` layering principles.

**Status.** Stage 1a and the `dispatch.rs` half of stage 2 have landed on `codex/architecture-2-execution`: the edge hosts live under `hosts/` without `&Server`, `image_meta` sits in `jeeves-provider`, and every one of the 110 RPC methods is routed through one thin domain file under `rpc/`. The stage 1b modules turned out to be RPC handlers over infrastructure that already lives in its owning crates, so they are relocated through `rpc/` rather than moved as crates; moving their handler bodies out of `models.rs`, `route.rs`, `capability.rs` and `connector_*` is still open, as are stage 3 and stage 4. All production SQL statements in `rpc/`, `hosts/`, `interaction/`, `task/`, `responsibility/` and the remaining Runtime modules now live in `jeeves-state`; only test fixtures still create their own rows. `Server` itself is now composed of `EngineHandles`, `SessionControls` and `HostConfig` from `server/context.rs`; the model, capability and connector handlers are slice-taking domain functions and the routes only parse, call and respond. Sections 1–4 below describe the starting baseline and the plan.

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
| `browser/` (7 files), `desktop/` (4 files), `approval_push/` + `devices.rs` (5 files) | ~3,391 | Independent executor / device host crates under `infrastructure/executors/` or `clients/` | Extract browser process supervision, Mac desktop control, and VAPID Web Push + device pairing behind an `ExecutorHost` / RPC extension interface. |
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

### Phase 4: Sink Core Turn/Task/Jobs into `engine/` and Unify Hosts (~10,000 prod lines out)

* Move `turn/` orchestration (history folding, compaction, fallback routing, checkpoint/settlement wiring), generic `task/` lifecycle/worktree/wait/reconcile logic, `jobs*`, `subagent.rs`, and `approval.rs` into `engine/runtime` and `engine/harness`.
* Unify `applications/engine-local` and `applications/engine-server` onto the same underlying turn/task engine; decouple `evaluation/runner` (`jeeves-eval`) from `jeeves-app-server` where testing pure engine invariants.
* **Exit gate**: `applications/engine-server` shrinks to ~1,500–2,000 production lines as a pure JSON-RPC host; `check_architecture.py` enforces the clean layering across all crates.

## 5. Non-Negotiable Invariants During Migration

1. **Single `state.db` ownership**: One advisory OS daemon lock (`lock.rs`) per `JEEVES_HOME` remains enforced before recovery.
2. **Protocol stability**: All wire contracts remain defined exclusively in `protocol/` (`jeeves-protocol`), verified via `write_schema.py --check`.
3. **One-way dependencies**: `engine/*` never depends on `capabilities/*`, `applications/assistant`, `applications/ops`, or `applications/engine-server`.
4. **Zero silent regressions**: Every phase ends with green `check_architecture.py`, `clippy -D warnings`, `cargo test --workspace`, `jeeves eval`, and `jeeves eval --replay`.
