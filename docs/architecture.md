# Architecture

English | [简体中文](architecture.zh.md)

One Runtime per task store handles everyday conversations and delegated work, including assignments that span multiple runs. Its `JEEVES_HOME` holds persistent task state on the chosen host. The Runtime calls configured model providers and routes tool operations to their executors. This document describes the
current implementation. The design baseline is the [Jeeves target architecture](architecture-target.zh.md).
Running and configuring Jeeves live in
[operations.md](operations.md) and [configuration.md](configuration.md). The
per-layer implementation tutorial is under `docs/internals/`.

## Design principles

1. **Rust owns logic and state.** The agent loop, memory, tools, and the
   SQLite state store live in Rust; crates are split by responsibility.
2. **The protocol has one definition.** `jeeves-protocol` is the single
   source of truth for the cross-language contract: `ts-rs` emits TypeScript,
   `schemars` emits JSON Schema, and the artifacts are checked in.
3. **One engine, many shells.** `jeeves-app-server` is the personal workbench host and composes strategies and adapters. Independent Agents may supply their own host. Only one Runtime may execute on a given `state.db`. The memory MCP opens the same database for memory operations. The private HTTP API (`jeeves-ops`) spawns it as a subprocess
   and speaks newline-delimited JSON-RPC over stdio; the chat gateways reach it through its
   private HTTP endpoint (`/api/gateway/rpc`). The local CLI clients (the terminal REPL,
   `jeeves memory` and `jeeves schedule`) connect to the resident `jeeves runtime` over the
   owner-only socket `<home>/runtime.sock` (mode 0600) and fail with a hint when no Runtime is
   running; the remaining native CLI commands embed the same runtime in-process. A runtime takes an OS advisory lock on the canonical database path
   before recovery, so a second execution runtime on the same database fails visibly.

Platform differences live only in the shell/adapter: no `#[cfg(target_os = …)]`, capability
checks or state in the engine. No shell importing another shell is the target; see [current gaps](#gaps-against-the-target-architecture). The only engine
exceptions are the two OS-capability adapters allowlisted by `check_architecture` (credential
storage in `jeeves-config` and the OAuth browser in `jeeves-connector`); adding another needs
a reason in AGENTS.md. All WebView frontends live under `products/web/` and share the dashboard's
`src/ui` components and generated protocol types. Native mobile shells will reuse the same
engine and contract through FFI, not the Vue components: adding a platform adds a shell, never
a second engine.

## Multi-tenancy

A tenant has one workspace with a Rust Runtime started on demand. The ingress forwards client
traffic to the [Go unified gateway](../platform/gateway/README.md), which owns user
accounts, sessions and Runtime routing. The private [Go control plane](../platform/control-plane/README.md)
reconciles one Pod and one persistent volume per tenant and meters platform model usage. The
Runtime retains chat, tasks, checkpoints, memory and outputs in its own `JEEVES_HOME`. A source
installation runs the same gateway and Runtime on loopback through `just local-up`.

The hosted request path and adjacent services are:

```mermaid
flowchart LR
    User["Browser or iOS PWA"] --> Ingress["HTTPS ingress"]
    Ingress --> Gateway["Go gateway"]
    Gateway -->|Authenticated workspace API and SSE| Runtime["Tenant Rust Runtime"]
    Gateway -->|Resolve or wake tenant| Control["Private Go control plane"]
    Control -.->|Provision or scale| Runtime
    Runtime -->|Metered hosted model requests| Control
    Channel["Channel adapter"] <-->|Private Runtime API| Runtime
    Mac["Paired Mac executor"] <-->|Device pairing and operation messages| Gateway
```

In a source installation, the Go gateway listens on loopback port 8743 by default.
The Runtime publishes its assigned loopback port in `<home>/runtime-endpoint.json`.
The gateway verifies the Runtime instance before forwarding requests with its service credential.
See [shared Mac and Web development](operations.md#mac-desktop-app).

Engine-side pieces a host relies on:

* `GET /healthz` answers 200 with `status`, `version` and `protocolVersion` (a bounded
  `session/capabilities` round trip), or 503.
* Capacity caps: `JEEVES_MAX_TURNS` refuses a new turn when that many are already running;
  `JEEVES_HOME_MAX_MB` refuses a new turn when the home directory is over the cap. Both are
  off at 0; reads and cleanup keep working.
* SIGTERM (what a container runtime sends) drains running turns for up to 25 seconds.

## Module responsibilities

Cargo, Go and npm use their workspace or module manifests at the repository root.

| Source | Responsibility |
| --- | --- |
| [platform/gateway/](../platform/gateway/README.md) | Public Go entry for sign-in, account sessions, workspace routing and device pairing. Serves the Web build. |
| [platform/control-plane/](../platform/control-plane/README.md) | Private Go service for tenant provisioning, resource limits and hosted model metering. |
| [platform/internal/cloudkit/](../platform/internal/cloudkit) | Shared Go code for HTTP, persistence and Runtime endpoints. |
| [core/](../core) · [execution/](../execution) · [profiles/](../profiles) · [capabilities/](../capabilities) · [products/](../products) | Rust execution engine, persistent state, capability packs, workbench host (`engine-host`), assistant product (`assistant`), JSON-RPC host (`app-server`), private HTTP API (`ops`), CLI and eval runner. |
| [protocol/](../protocol) | Rust wire types, checked-in JSON Schema and TypeScript bindings, plus shared TypeScript event transport helpers. |
| [products/web/](../products/web) · [products/desktop/](../products/desktop) | Browser and iOS PWA workbench, plus the Tauri Mac device app and source-development shell. |
| [products/client/src/](../products/client/src) | `jeeves-client`: the Rust Runtime RPC clients (HTTP/SSE to `jeeves-ops`, stdio to `jeeves app-server`) shared by the channels and the terminal REPL. |
| [products/channels/src/](../products/channels/src) | `jeeves-channels`: Feishu and Telegram adapters that drive a Runtime through `jeeves-client`. |
| [core/device-hosts/browser-worker/](../core/device-hosts/browser-worker) | Task browser worker launched and supervised by the Runtime. |

Inside `products/app-server`, the JSON-RPC host keeps `rpc/mod.rs` and thin per-domain route files under `rpc/`, with `stdio.rs` framing newline-delimited JSON and `lock.rs` re-exporting the advisory state lock from `jeeves_state::lock`. `Server` and the workbench host live in `jeeves-engine-host`, product features in `jeeves-assistant`, and the rest in the corresponding Core, execution, or adapter crates; routes parse protocol params, call those modules and wrap the response without holding business state. HTTP handlers live under `jeeves-ops/src/api/`, grouped by resource.

## Gaps against the target architecture

The [**Jeeves target architecture**](architecture-target.zh.md) is the design baseline. This page's implementation map and dependency graph describe what exists today rather than redefining that target. The target is one reusable execution foundation, multiple execution modes, composable capabilities, and independent product entry points. Each data scope has its own `JEEVES_HOME`, `state.db`, and executing Runtime. Sharing a Runtime means sharing its implementation, not sharing a process or database across products or tenants.

The following comparison uses the architecture separation branch as its baseline (remote commit `ef49b8a`). Directory layout and interface presence do not establish that the migration is complete.

| Target | Current implementation | Remaining work |
| --- | --- | --- |
| **Core and dependency direction** | The current check prohibits Core and protocol from depending on upper layers. Execution modes, packs, and the profile binding library use Core contracts. This is not the target order inside Core. | Edges such as `harness → runtime` and `tools → memory` point against the target order and require lower-level contracts or narrower ports first. Protocol remains at the repository root, model adapters live in `core/provider`, and security, context, and planning responsibilities span multiple crates. The runner in `evaluation/runner` depends on `app-server`; split the reusable evaluation framework from product integration cases. |
| **State and data isolation** | Hosted tenants already get separate Runtimes and persistent volumes. Hosts use `jeeves-state` for tasks, runs, approvals, operations, and settlement receipts, with an execution lock per database. | Inventory standalone document execution, capability data, receipts, and materialized files such as documents and memory. Make State Engine ownership and migration boundaries explicit. A separate tenant Runtime does not establish Profile-controlled personal versus tenant-wide memory. |
| **Security and verification** | Session policy, sandboxing, approvals, and audit are distributed across Runtime, tool code, and hosts. The standalone strategy entry checks the bound tool scope and calls `ToolDispatcher::authorize` before dispatch. General verification and research evidence checks exist. | Consolidate authorization and audit behind `Security::authorize`. Actual grants are the upper bound; a Profile may only constrain them. The standalone entry takes a single `VerifierContract` rather than resolving and composing general and specialist verifiers by Profile ID. |
| **Runtime, Harness, and Execution** | There are two paths. Personal chat and standalone general work share `Round::execute`. Reconciliation uses `RuntimeEngine::submit/drive`, which pins profile, strategy, packs, verifier, and tool scope, takes proposals from `ExecutionStrategy::plan_step`, and currently supports durable step or tool caps. | Shared task, run, and receipt stores do not imply unified execution semantics. The target Runtime drives `ExecutionMode::advance` and modes call the one-turn Harness through `RunContext`. Today's code-assembled sequence and bounded hybrid investigation lack a data-driven workflow graph, a common step state, and per-node goals, acceptance, and time/token budgets. Personal external actions have not all migrated to Hybrid. |
| **Capabilities and Profiles** | Research packs pin versions and digests and authorize evidence sources. The reconciliation pack has independent domain verification. `profiles/agent` is a Rust binding prototype. The product supplies already resolved modes, packs, grants, and a verifier. | Introduce the target `capability.toml`, `CapabilityRegistry`, and data-only `profiles/<id>.toml`. Move parsing, strict validation, and binding to Core Config. Add explicit-command precedence, dynamic discovery, and `user > pack > builtin` selection without overriding actual grants. Extract research, coding, computer use, and personal operations as packs. Other industry packs remain reserved. |
| **Products and independent acceptance** | The reconciliation Agent does not link the existing assistant, `engine-host`, `engine-local`, or `app-server`. The personal chain still contains edges such as `assistant → engine-host / engine-local`, `app-server → assistant / engine-host`, and `cli → app-server`. `AssistantExtension` is still a product extension seam. The Go gateway and control plane remain under `platform/`. | Extract reusable contracts, clients, and runtime ports from product hosts so personal and specialist products compose independently. Consolidate the Agent Server deployment entry against the target and update build, deployment, and checks together. Moving directories alone is not decoupling. |

### Migration order and acceptance

1. **Pin the execution contracts before moving dependencies.** Define `ExecutionMode`, `RunContext`, Security, Verifier, and state ownership. Preserve the personal main-chat entry and shared Mac Cowork and read-only iOS task views. Keep baseline checks and target constraints distinct; existing edges slated for migration are not target guarantees.
2. **Unify a real call path.** Connect a personal open-ended task and an independent specialist task to the same Runtime contract, then wire a workflow graph, capability manifest, data-only Profile, and separate verifiers. Exercise the approval, execution, readback, and uncertain-outcome reconciliation path with both a personal external operation and an independent task. Recovery must not replay an external write.
3. **Close gaps with build and behavior evidence.** The independent specialist Agent must keep existing product hosts out of its dependency graph, build on its own, and run across processes. Verify that Workflow makes no model call, Hybrid constrains its agent step's tools and budget, scopes do not share state, and checkpoint recovery does not replay confirmed operations. The existing reconciliation reference was built and exercised across processes, but it used a scripted model; this is not acceptance of the complete target, live-model quality, or all production paths.

## Crate dependency graph

The arrows show direct production dependencies within the workspace. Names omit the common `jeeves-` prefix. The architecture check reads locked Cargo metadata and checks renamed, optional, platform-specific, build and test edges.

<!-- crate-graph:start -->
```text
kernel               → ∅
protocol-noop-macros → ∅
settings             → ∅
workspace            → ∅
config               → settings
profiles             → kernel
protocol             → protocol-noop-macros, settings
reconciliation       → kernel
state                → kernel, workspace
strategies           → kernel
client               → protocol
provider             → config, kernel, protocol
channels             → client, config, protocol
loop                 → kernel, provider, workspace
memory               → config, protocol, provider, state
tool-api             → kernel, protocol, provider, state, workspace
connector            → config, protocol, state, tool-api
device-hosts         → config, protocol, provider, state, tool-api
hooks                → tool-api
tools                → kernel, memory, protocol, provider, state, tool-api, workspace
mcp                  → config, connector, protocol, state, tool-api, workspace
verification         → kernel, protocol, state, tools, workspace
ops                  → channels, client, config, connector, mcp, memory, protocol
packs                → verification
research-pack        → kernel, protocol, state, tool-api, verification, workspace
runtime              → config, kernel, loop, memory, protocol, provider, state, tools, verification, workspace
harness              → config, hooks, kernel, loop, memory, protocol, provider, runtime, state, tools, verification
reconciliation-agent → kernel, profiles, provider, reconciliation, runtime, strategies
autonomous           → config, harness, hooks, kernel, loop, memory, protocol, provider, runtime, state, tools, verification
engine-local         → config, harness (optional), hooks (optional), kernel, loop (optional), mcp (optional), provider (optional), research-pack (optional), runtime (optional), state (optional), tools (optional), verification (optional)
engine-host          → autonomous, config, connector, device-hosts, harness, hooks, kernel, loop, mcp, memory, protocol, provider, runtime, state, tools, verification, workspace
assistant            → autonomous, config, connector, engine-host, engine-local, kernel, loop, mcp, memory, packs, protocol, provider, research-pack, runtime, state, tools, verification, workspace
app-server           → assistant (optional), config, engine-host, mcp, memory, protocol, state
eval-runner          → app-server, config, protocol, provider, state, tools
cli                  → app-server, client, config, connector, engine-local, eval-runner, mcp, memory, ops, protocol, provider, state, tools, workspace
```
<!-- crate-graph:end -->

Capability cards and their probes live in `jeeves-mcp`; the workbench passes only a `CapabilityHost` slice, so probes never see the full server or its stores. Model-routing policy, profile administration and run-route fingerprints live in `jeeves-provider` behind `RoutingHost` and `ModelAdminHost`; the host supplies a narrow slice of settings, profiles, catalog, secrets and route cache. Workbench schedule, approval and usage views live in `jeeves-engine-host::admin`. The edge hosts the Runtime supervises (task browser, selected native window, approval push and their shared control leases) live in `jeeves-device-hosts`; `jeeves-engine-host::hosts` keeps only the device RPCs that need `Server` and hands push delivery a read-only `LiveApprovals` view of the pending questions. The background memory worker and memory-center views live in `jeeves-memory`; host ports supply only model metering, an opaque ownership guard and live state. Native connector settings, MCP tool switches and OAuth target resolution live in `jeeves-mcp` behind host slices that expose only configuration paths and live connection handles.

The workbench host — `Server`, task lifecycle, turn execution, adapters and assembly — lives in `jeeves-engine-host` (re-exported as `jeeves_engine_host::workbench`). Main-chat interaction, recurring work and the scheduler live in `jeeves-assistant`, which also re-exports the workbench surface. `jeeves-app-server` supplies stdio framing, the process-ownership lock facade and stable re-exports for existing clients.

The assistant product domain lives in `jeeves-assistant`: recurring work, the resident
scheduler with frozen schedule output, completion delivery, message routing and their
unit tests. `jeeves-app-server` mounts it through the `AssistantExtension` contract with
narrow `AssistantHost` and `EventOutlet` traits; `core/*` never learns about the
product. The `assistant` Cargo feature is on by default. Building with
`--no-default-features` leaves the headless Session/Turn/Task/Memory JSON-RPC host,
`jeeves-kernel`, and `jeeves-engine-local` compiling without the product crate; the
remaining assistant-gated main-chat, document and approval routes fall back to explicit
unavailable responses.

The workbench pins a task run to its executor at admission. Both workbench strategies commit the same task, run and start event with their own checkpoint. Startup selects work from one SQLite snapshot. Chat and RPC decisions resolve the executor from the run. The tool gateway for general ReAct work and the reviewed delivery driver both pass through Engine dispatch admission and observation confirmation. General work stores individual tool observations. Reviewed deliveries retain the approved bytes and receiver readback. Both commit task completion, the run event and the owner receipt together before waking dependants.

The standalone Engine and workbench call `jeeves-harness::Round::execute` for general ReAct tasks. Its lifecycle commands admit the task and original checkpoint atomically, check ownership on recovery, and bind human evidence to the stopped operation and checkpoint digest. Its settlement command records the terminal run, task and delivery receipt. The same runtime/harness split binds model metering, session policy and tool execution. [Lifecycle commands](../core/runtime/src/lifecycle.rs) · [Settlement](../core/runtime/src/settlement.rs) The standalone command supplies the local identity, configured MCP connections and approval input. The workbench supplies its session, approval cards, device integrations and task events. [Standalone general tool tasks](operations.md#standalone-general-tool-tasks)

Tests additionally allow `loop → state, tools` and `eval → memory`. `engine` owns live execution slots, per-session exclusion and the operation, review, reconciliation and settlement rules for standalone document runs. `engine-local` supplies the strategies, SQLite checkpoints and separate receiving inbox. It builds and runs independently. For a workbench single-upload Markdown assignment, app-server binds the conversation handoff and Engine checkpoint in one task transaction. The host supplies the workbench approval and result views. The Engine drives the run using the same receiver as its standalone command. Scheduled private and Feishu text reminders use the same Engine copy strategy and occurrence journal. Feishu research reports use single-attempt generation in the same Engine. The journal commits the verified excerpts and model reservation before the request, then commits the proposal and its report body together. Each receiver supplies its approval policy and evidence of delivery. The Feishu adapter persists the send attempt before POST and reads the remote message by ID. [Standalone document execution](operations.md#standalone-document-execution) [Dependency rules](../scripts/check_architecture.py)

The reasoning loop receives a turn-scoped operation gateway with tool schemas, read concurrency, progress and uncertainty signals. The host binds grants, resource leases and invocation identity to the concrete registry. Oversized results use shared workspace spill storage.

The document pack selects a single-file contract and verifies the proposed bytes before human review. The host independently reads and checks the received workspace file.

The public research pack owns question parsing, observed page bodies, citation validation and report rendering. The shared ReAct adapter opens its registered procedure for both hosts. Quick replies use an in-memory session. Durable reports keep evidence per Run, with an explicit parent link for a requested continuation of incomplete work. The loop exposes observation and output controls to its caller. [Registered procedure](../capabilities/research-pack/src/public_research.rs) · [Run evidence schema](../core/state/migrations/0001_init.sql)

For registered research procedures, the shared ReAct adapter resolves a versioned declaration, binds its digest at admission, and projects only its owner-authorized source calls. The shared task driver checks mapped evidence against Run operations before final delivery. Topic-specific rules and source mappings live in the installed declaration. [Pack registration](../capabilities/research-pack/src/capability_pack.rs) · [Evidence verification](../capabilities/research-pack/src/evidence_scope.rs)

Dependencies point one way and never cycle. `jeeves-eval-runner` drives the core through the same
public API (`Server`, `run_turn`, `install_provider`) as every client: whatever an eval can
drive black-box, any frontend can.

## Data flow of one turn

```
user message
  → [memory retrieval] facts + episodes (FTS5, top_k) → the prompt tail
  → [Skills] catalog every turn (name + one line); bodies only on a match
  → [prompt assembly] stable prefix (soul + model identity + conversation rules)
      + per-turn tail (clock · capability note · todo · project conventions ·
      memory hits · catalogs · summary)
      the prefix is byte-identical within a session: that is the cache boundary
  → [THE LOOP] observe → reason → act → repeat
        · every model call races the cancellation token (turn/interrupt)
        · every tool execution races it too; errors return as text
        · the last allowed step is a wrap-up: tools go away, the model summarizes
  → [ledger] every row appended (user / assistant / tool_use / tool_result);
      payloads over JEEVES_LEDGER_INLINE_MAX spool to <home>/ledger/
  → [persist] conversation + meta (tools/model/usage) into chat_log
  → [consolidation] every N turns, a small model distills facts + an episode
  → [bundle] the background worker writes those into <home>/memory/ and reindexes
  → [trace] traces/<date>.jsonl
  → [notifications] turnStarted → textDelta → toolStarted → toolCompleted →
      consolidationCompleted → turnCompleted
```

The full notification set is in [protocol.md](protocol.md#turnstart-notification-sequence).

Both hosts use the [shared round driver](../core/harness/src/driver.rs) to measure the result, decide on correction or self-check, and judge a human goal condition. A [single transaction](../core/harness/src/round_ledger.rs) binds the check evidence to the next round, its feedback, the self-check marker and consecutive stalls. A restart resumes from that boundary. The workbench supplies an authorized command runner when applicable.

Consecutive acceptance and goal rounds carry the original human assignment alongside the latest feedback. The checkpoint stores the assignment separately from the current model transcript so recovery can continue the correct round and preserve the user’s request in history.

## Key mechanisms

### State (jeeves-state)

One `state.db`: `facts` / `episodes` (each with an FTS5 trigram index and sync triggers),
`chat_log` for messages, `sessions` for session names and working directories,
the append-only `ledger`, task / run / checkpoint / operation tables, and
more. Migrations are embedded at compile time via `sqlx::migrate!`, so the binary carries
its own schema. Queries in spaceless scripts (Chinese, Japanese, Korean) are cut into
overlapping two-character terms and ranked by how many each row contains; other queries go
through FTS5 trigram with a LIKE fallback. The memory backend contract lives in `store.rs`:
the `SemanticStore` / `EpisodicStore` traits plus `conformance` verification; a second
backend means implementing the traits and running the same tests.

### Memory (jeeves-memory)

* **Retrieval** searches local facts and episodes on each fresh turn. When either index
  is unavailable, the other still supplies context. The turn can proceed without memory
  if both are unavailable.
* **Consolidation**: every N turns (`JEEVES_CONSOLIDATE_EVERY`), unconsolidated dialogue is
  distilled into facts (source-labelled) and one episode; failure never loses the raw log.
* **Compaction**: turns pushed out of the working-memory window are folded into a rolling
  per-session summary (stored in `context_rollups`, carried forward, never recomputed from
  scratch). A dead summarizer falls back to a deterministic excerpt, so eviction never means
  amnesia.
* **Skills (procedural memory)**: `SKILL.md` (Agent Skills format) with progressive
  disclosure: frontmatter is scanned every turn, the body enters the prompt only when the
  message matches.
* **The bundle (derived knowledge)**: the background worker distils facts into
  `<home>/memory/` pages (OKF shape, one concept per file) and keeps an FTS5 index over
  them. The prompt carries the catalog, not the pages; the model pulls one with `read_page`.
  A person may edit a page by hand; the next `jeeves memory rebuild` takes the file as truth.
* **Ledger first**: every turn is appended to the `ledger` table row by row (digest per row,
  oversized payloads spooled under `<home>/ledger/`), and the memory center reads turns back
  from it.

### Context budget (what actually reaches the model)

Everything the model sees each turn is assembled once, in `build_system`, and measured by
the memory center's meter:

| Section | Where it comes from | Knob |
|---|---|---|
| soul | `SOUL.md` (thin or full) | `JEEVES_SOUL_MODE` |
| memory | retrieval hits + the bundle catalog + the skill catalog | `JEEVES_RETRIEVAL_TOP_K` |
| skills | the bodies that matched this message | none |
| tools | JSON schemas of the registered tools | `JEEVES_TOOL_POLICY=deferred` shrinks it |
| history | the last N conversation turns from `chat_log` | `JEEVES_HISTORY_TURNS` |
| summary | the rolling compaction summary | `JEEVES_COMPACT_THRESHOLD` |

The conversation rules let Jeeves present a tool output, error or effect as current only when a call in this turn returned it; earlier results are attributed to their turn.

Four things in the tail are deliberately outside the six-section meter: the clock, the todo
board and the capability note (a few dozen constant tokens each), and **project conventions**
(`agents_md.rs`). From the turn's working directory up to the enclosing `.git`, one file per
directory is taken in order (`AGENTS.override.md`, `AGENTS.md`, `CLAUDE.md`) and concatenated
root-first. The total is capped at 32 KB and filled from the inside out: the file nearest the
workspace stays whole and the outer one is dropped (only when the innermost file alone is over
budget is it truncated, and the cut says so). It lives in the tail, never in the stable
prefix, because it changes with the directory. A subagent gets none of it. The band shows what
grows within a session, so in a repository with a fat `AGENTS.md` it understates the prompt by
that file (see [limitations](limitations.md#context)).

History is compacted before a turn. The active request can also compact earlier exchanges while retaining current instructions and recent tool results.
[Loop exits and active context](internals/03-model-and-loop.md#314-exits-and-wrap-up)

### Tools (jeeves-tool-api, jeeves-tools)

The tool contract and the built-in tools are separate crates. `jeeves-tool-api` owns the
shape every tool is written against (`Tool`, `ToolCtx`, `ToolRegistry`) and the seams a host
plugs into: approval, permissions, resources, jobs, browser, desktop, edit checks and lifecycle
hooks. `jeeves-tools` holds the built-ins (files, search, exec, web, memory, schedules,
subagents) and re-exports the contract at its old paths. MCP, connectors, device hosts, hooks
and the research pack depend on `jeeves-tool-api` as peers, never on the built-ins.

Built-in tools and MCP tools merge into one `ToolRegistry` (the exact inventory is in
[internals/04-tools.md](internals/04-tools.md) and is checked against the code). The contract:
`execute` never returns Err. Errors return to the model as `Error: …` text and the loop keeps
going; a tool failure is information the model can correct, not a crash.

### Lifecycle hooks (jeeves-hooks)

The owner's commands and HTTP endpoints from `<home>/hooks.json`, fired at seven points. All
hook logic lives in this crate: the config and runner, the tool events (`registry.rs`, which
implements the registry's `ToolHooks` seam) and the turn events (`turn.rs`: `UserPromptSubmit`,
`Stop`, the subagent events). The seam is in the contract crate
(`core/tool-api/src/hooks.rs`), so hooks depend on the contract and nothing in the
tool layer depends on hooks. The host builds one `Hooks` and passes the same `Arc` to the
registry (tool events, copied into every view and subagent table) and to the harness (turn
events, through `Round`, `TurnExecutionHost::hooks` and `Delegated`); the loop only sees a
`StopHook` callback. Hooks only tighten: they deny, block, rewrite or add context, never
approve. See [configuration](configuration.md#lifecycle-hooks-homehooksjson).

### Interruption (turn/interrupt)

Each turn registers a cancellation token; model calls and tool executions race it via
`tokio::select!`, and the losing future is dropped (the HTTP connection closes with it). A
partial reply is stored honestly with `meta.interrupted = true`.

### Mutation admission

Production tool registries share one host-injected mutation coordinator across sessions.
File mutations, commands, declarative commands and conservatively classified MCP calls hold a
single runtime permit; background commands keep it until process, output and ledger settle.
Reads and job inspection or cancellation stay available. Admission waits at most two seconds
and returns a visible tool error when busy.

This is single-writer coordination inside one runtime, not filesystem isolation or a
distributed lease: separate `JEEVES_HOME` runtimes, human editors and external processes can still
conflict.

### Main conversation and tasks

Web, the Mac development shell and connected chat channels use the persistent
`jeeves-main` session and `interaction/start`. The Runtime
routes a human message into ordinary discussion, clarification, or up to four independent
tasks, and owns admission, task directories, dispatch, retries and inherited permissions;
clients render the shared task controls. One worker by default (configurable up to eight) executes tasks while main-conversation
turns stay available. The main prompt carries bounded task progress, not worker transcripts.
Protocol details: [protocol.md](protocol.md#main-human-interaction).

### Evaluation (jeeves-eval-runner)

Deterministic evals drive the same `run_turn` in-process with a scripted model: offline, 0/1,
reproducible, scenarios in `evaluation/evals/deterministic/*.jsonl`. **Every applicable case outside a declared known gap must pass**
(the exit code of `jeeves eval`). A broken case setup fails the gate even when marked as a known gap. Report storage is best effort. The judge has a real model answer and a cheaper model grade
0-10 against a rubric; scores are reported and never block a release. Reports land in
`eval_report.json`, history appends to `eval_runs.jsonl`.

## Security boundaries

Model profiles select their credential source explicitly. See [credential handling](../SECURITY.md#credential-handling). Responses and logs carry only a pointer to where a key lives.
MCP OAuth tokens land in `mcp-auth/` (0600, temp file then atomic rename). `send_message`
only drafts; skill names are forced slugs against path traversal. The complete list is in
[SECURITY.md](../SECURITY.md).

## Design decisions

### Why Chinese search needed its own migration

FTS5's default `unicode61` tokenizer treats a run of Chinese as one token, so "早上" never
matches "Alex likes morning meetings". The `0002_cjk_trigram` migration switches to `trigram`
(sliding three-character slices), which makes Chinese work naturally; queries trigram cannot
slice (two-character Chinese words are common) fall back to a LIKE substring scan. A
personal memory store is a few thousand rows, so one full-table LIKE costs microseconds.

### Why generated artifacts are checked in

"Changed the Rust protocol, forgot to regenerate" never errors and only makes frontends read
stale types. Committing the artifacts puts that drift in the PR diff; CI gates it with
`--check`.

### Why generation code compiles only under test

`jeeves-protocol`'s runtime dependencies are `serde`, `serde_json` and
`jeeves-protocol-noop-macros`; `ts-rs` and `schemars` are dev-dependencies:

```rust
#[cfg(test)]      pub(crate) use ts_rs::TS;
#[cfg(not(test))] pub(crate) use jeeves_protocol_noop_macros::TS;   // empty macro
```

So `cargo build` never touches the generators and the binary carries none of them.

## Three layers of memory

* **The ledger is the fact.** The `ledger` table, append-only: each turn's user / assistant /
  tool_use / tool_result rows, every row with a `digest` over its canonical payload. Payloads
  over `JEEVES_LEDGER_INLINE_MAX` move to `<home>/ledger/…` and the row keeps a pointer, digest
  and byte count. Any turn can be rebuilt from it. Rows that came through
  `jeeves memory backfill` carry `fidelity: folded`, the honest label for "this tool output only
  exists as a summary".
* **The bundle is derived knowledge.** `<home>/memory/` in OKF shape: one Markdown page per
  concept, frontmatter carrying `title` / `kind` / `sources`, `index.md` as the catalog,
  `changelog.md` as the history. When a person edits a page, its digest no longer matches the
  index and the next `jeeves memory rebuild` takes the file as truth.
* **The index is a cache.** SQLite FTS5 for memory retrieval. Losing it costs a
  reindex, never a fact.

The prompt carries the catalog of the first two layers, not the encyclopedia: the model
sees a table of contents and pulls pages on demand (`read_page`), the same progressive
disclosure as the skill catalog and the deferred tool table.
