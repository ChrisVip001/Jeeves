# Architecture

**English** · [简体中文](architecture.zh.md) · [Docs](README.md) · [Agent guide](products.md) · [Local execution](local-execution.md)

The smallest Jeeves program needs a model, an environment and a prompt. The model decides what to do next. The environment controls what can run. The kernel pairs each call with an observation and knows when to wait. A host decides what to save, which permissions apply and how to recover.

## What makes a harness thin

Jeeves aims for a **thin harness**. Trace the path from user input to the next observation the model receives. Review everything that changes what the model sees, which actions it can take or when it can act. Moving code leaves that behavior unchanged. The kernel can grow to remove duplicated orchestration and keep callers consistent.

- **The model chooses the next step.** The Jeeves workbench offers one `bash` action with multiple calls per reply. The model decides what to read, when to edit, how to verify and when to answer.
- **The engine preserves facts.** The kernel owns state transitions, call pairing and pending effects. Context projects a request. Adapters preserve native provider state. Hosts and environments enforce authority and record intent and receipts. Never replay a write with an uncertain outcome.
- **Jeeves modules interpret outcomes.** The workbench reports answers, changes and checks separately. Commitments check authorization and revision records. Handoff verification requires independent observations and confirmed stops. Model text cannot replace that evidence.

With fixed inputs, compare actual requests, automatic model calls, repeated actions, lost receipts and cost per completed delivery. Identify which decision point disappeared or which fact now has a single owner. See the [review and implementation checks](planning/harness.md#thin-harness-review).

## Find the right layer

| To change… | Start here | Responsibility |
|---|---|---|
| How decisions advance | [Kernel](../engine/kernel/src/loop.rs) · [State](../engine/kernel/src/state.rs) | In-memory history, pending calls, observations, usage and completion |
| What a model receives | [Context](../engine/kernel/src/context.rs) · [Model adapters](../engine/models/src) | History projection, streaming, wire formats and provider-specific replay |
| How work survives interruption | [Runtime](../engine/runtime/src) | Versioned goals and delegation, local storage, leases, receipts and scheduling |
| What counts as progress | [Workbench](../jeeves/src/workbench) · [Commitments](../jeeves/src/commitments) · [Handoff](../environments/physical/src/handoff.rs) | Product instructions, session metadata, commitments, preferences and handoff criteria |
| What runs and where | [Jeeves host and service](../jeeves/src) · [Device host](../environments/physical/src/device/mod.rs) | One product crate assembles identity, tasks, memory and providers. Local commands use [digital execution](../environments/digital/src/). Device work uses [simulation](../environments/physical/src/) |
| How people interact | [CLI](../clients/cli/src/) · [Web](../clients/web/) · [Desktop](../clients/desktop/) | Thin channels over the product: terminal and headless sessions, browser UI and native integration |

The repository has seven crates in four layers: `clients/` holds thin channels, `jeeves/` is the one product (identity, tasks, memory, commitments, workbench, handoff wiring, host and service, plus the `jeevesd` daemon), `engine/` holds the kernel with context projection, model adapters and runtime, and `environments/` holds the digital shell and physical simulation. The [dependency rules](../scripts/layout.py) and [architecture check](../scripts/check_architecture.py) keep product code out of the engine and provider or environment bindings out of clients.

## One task across environments

[Follow-ups](../clients/web/follow.js) and `jeeves follow` use the same [local host](../jeeves/src/followups/mod.rs). [Linked work](../jeeves/src/commitments/work.rs) holds a goal revision, an originating session reference, an optional file baseline, a commitment and check records. A completed one-time file check can link to one simulated handoff. Ordinary turns retain the original execution path.

The product keeps task views in [`task.rs`](../jeeves/src/task.rs), follow-up requests and background execution in [`followups/`](../jeeves/src/followups), and device authorization and reconciliation in [`handoff.rs`](../jeeves/src/handoff.rs). [`commitments/`](../jeeves/src/commitments) owns the persisted account and revisioned scheduling rules. [`memory.rs`](../jeeves/src/memory.rs) owns preference edits and sharing. The CLI and loopback API use one follow-up entry point.

1. **Observe and notify.** On startup and approximately every five seconds, one [event worker](../jeeves/src/followups/mod.rs) turns due timers and changed files into durable events, then handles them. A file lock keeps a second service idle. Workspace identity, file path and the approved version bound the read. Open each path component separately and reject links. In one transaction, check the revision, read the single file, consume the occurrence and post to the local outbox. An event interrupted by a crash runs again and rechecks the revision, so it cannot post twice. A failing check backs off for up to five minutes without holding up the others. The [scheduler](../engine/runtime/src/scheduler.rs) combines missed weeks. A change reverted while the service is down can go unnoticed.
2. **Perform approved work.** The [background worker](../jeeves/src/followups/response.rs) handles one approved change per event, after pending checks. A command runs on a private copy and verifies the candidate on a fresh copy. A model request uses the approved provider, endpoint, model and reasoning setting with a separate context and an 8,192-token output ceiling. Reserve the one permitted request durably before transmission. If interrupted, retain the reservation even when actual billing is unknown. The event may run again, but the action is only marked unknown, never retried. Load proposed text separately and check its digest.
3. **Verify device receipts.** The product binds the [device host](../environments/physical/src/device/simulation.rs) via a [simulation protocol](../environments/physical/src/protocol.rs). Record the operation ID, parcel, destination, expiry, goal and file versions before observation. Recheck the observation at submission. Query only the original operation. Delivery and a confirmed stop require their own evidence. An authorized file comparison after arrival says nothing about package contents.

The [ledger](../jeeves/src/commitments/ledger.rs) keeps the account, timers, events and outbox in one SQLite database, `JEEVES_HOME/personal/account.db`. The first start imports an older `account.json` and renames it `account.json.migrated`. If the database goes missing later, Jeeves reports it instead of starting empty. The [task record](../jeeves/src/task.rs) lives with the account and joins existing session and follow-up references. Candidate text and simulated operation receipts live in the same private directory. The owner API resolves workspace links. A device credential scopes access to a single read-only task summary, with its expiry and revocation checked in an account transaction. Remote clients reach the loopback API through a separately configured encrypted tunnel. The workbench retains workspace and session ownership. Native shell commands have local account permissions, so isolate untrusted projects separately. Ordinary questions do not read personal preferences. See [the unified workbench](planning/unified-agent.md) for scope.

The [Feishu channel](../jeeves/src/service/feishu.rs) sends from a deliveries table written in the same transaction as each receipt. Every message has a stable key, so a retry within an hour is not shown twice. A card reply is stored as an event before it is acknowledged. One reply gets one attempt, and the session consumes the decision before running anything, so a crash cannot repeat an approved command.

## Where execution can stop

[`Agent::run`](../engine/kernel/src/loop.rs) steps while the agent is `Ready`. The workbench uses `run_until` to stop between decisions. The environment checks cancellation between calls in the same group. Hosts that persist a decision and authorize individual actions can use `decide`, `pending_group` and `accept`. Recovery validates the completed prefix before dispatching the next action.

| Condition | What the kernel does |
|---|---|
| The model answers without calls | Records `Answered`. An empty first response is an error. A later response without text or calls yields `NoText` |
| A group has an invalid call | Prevents dispatch of the entire group. For one rejected argument set, the environment can supply feedback for the next decision |
| The environment returns `Complete` | Matches all observations by ID. Missing, duplicate or foreign IDs leave the group waiting |
| An effect is uncertain | `Pending` keeps the agent in `Waiting`. The host must resolve the original calls before continuing |
| Cancellation is confirmed | `Cancelled` ends the run. A request to cancel outstanding work alone cannot settle its effects |

A command that exits with a test failure can still return a complete observation. The model can read the failure and try a fix. A lost command result calls for a different response because the edit may already exist.

### Human decisions before execution

The workbench still declares one `bash` action. Ordinary calls supply `command` and optional `timeout_s` and `background`. A standalone `{"decision":{"kind":"clarify","prompt":"Choose a format","options":["CSV","JSON"]}}` or `review` request starts no process. A mixed group returns a rejection for each call ID. The host's thin policy runs ordinary workspace work directly and pauses only for critical actions: external or irreversible changes, actions outside the workspace, possible secret uploads, and dynamic scripts it cannot classify. The model cannot request or grant approval.

The [host](../jeeves/src/workbench/decision.rs) holds the entire group before the first command. The kernel stays in `Waiting`. The session stores the request and original calls together. Only the request ID enters the index. On release the host reacquires the session writer and workspace lease, checks the original calls, directory identity, configuration and hooks, and requires a matching snapshot for approval or acceptance. It durably consumes approval before recording intents and executing in order. An explicit session choice may remember one critical category and target in host memory for that session; cwd, shell, configuration or hooks changes, forks and restarts forget it. Users may store plain command-prefix allow rules in `approval-rules.json`; only single simple commands match, while deny rules, the hardline floor, every-group mode and dynamic scripts still win. Unattended sessions refuse critical groups with a receipt instead of waiting. A per-session `max_cost_usd` limit is checked before every transmitted model attempt and unknown or missing cost fails closed. A lost receipt leaves no approvable request and cannot trigger replay. Decline pairs receipts offline. Rewinding and branching never copy consumed authorization.

## Trace a workbench turn

### Request and execution

1. [`GeneralHost`](../jeeves/src/workbench/turn.rs) claims the session, checks for interrupted work, resolves the connection and locks the canonical workspace. It can restore a saved `AgentState` or begin a new conversation. The [local service](../jeeves/src/service/turns.rs) reserves the session before confirming submission and streams events independently of the submitting connection. The web and desktop clients share this path.
2. [Instructions](../jeeves/src/workbench/instructions.rs) combine the product contract and trusted project content in named, ordered sections. An extension can append a new section or replace one by name in place. The authority section describes the shell boundary. Skills appear by name with a short description and path so the model can read the full file on demand. The catalog keeps every name and path within a fixed character budget and shortens descriptions evenly when full descriptions would exceed it. Native sessions can also list global skills and MCP servers and invoke the CLI through `bash`.
3. [`EventModel`](../jeeves/src/workbench/turn.rs) attaches images and builds a [request view](../engine/kernel/src/context.rs). Keep receipts intact while there is room. Under pressure shorten only earlier successful output with a log reference. Keep the latest group, errors, call pairs and native state. On a context rejection retry once if a smaller view exists. Existing model compaction can then summarize older history while retaining this turn's calls, receipts and new input.
4. [Model adapters](../engine/models/src) handle Chat Completions including DeepSeek, OpenAI Responses and Anthropic Messages. They preserve provider replay fields such as DeepSeek's `reasoning_content`. The host streams text and reasoning events, retracts provisional output on a stream reset and [accounts for](../jeeves/src/workbench/usage.rs) retries, compaction, suggestions and missing usage.
5. [`GeneralEnv`](../jeeves/src/workbench/env.rs) exposes only `bash`. The [host](../jeeves/src/workbench/shell.rs) executes calls in order, streams results and writes per-command logs. The model receives a bounded preview. The [recovery journal](../jeeves/src/workbench/recovery.rs) records intent before execution and appends the outcome. Uncertain effects block further execution.
6. [Workbench delivery](../jeeves/src/workbench/delivery.rs) derives success, failure and unresolved counts from typed receipts. `completed` means the model answered. The [host](../jeeves/src/workbench/evidence.rs) compares the workspace with its snapshot before and after the user's check.

[Configuration](../jeeves/src/workbench/config.rs) resolves a single set of window limits for the routed model. [Context edits](../jeeves/src/workbench/context.rs) use kernel operations on whole exchanges. [Adapters](../engine/models/src/history.rs) synchronize native replay fields. Summaries use only the current model context. [Follow-up suggestions](../jeeves/src/workbench/suggestions.rs) require opt-in, deduplicate by turn and record usage separately.

Switching progress updates changes only the communication section for the next turn. On GPT-6.2 and later Responses models, the contract and workspace sections go in the first developer message and communication goes in the request's `instructions` field, after the replayable history in the rendered context. Turns in the same session using the same model share a cache key. [OpenAI prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching)

The official DeepSeek Flash Chat Completions route keeps the contract, including the shell authority, in the first system message. It sends current trusted project guidance, available skills, MCP servers and communication in a system message after the latest user input and before that input's assistant responses and tool receipts. Jeeves rebuilds that message per turn from the current authorization and excludes it from saved history. Earlier history can then remain a matching prefix when settings change. Other DeepSeek routes keep the sections together in the first system message. Actual cache hits depend on the provider's stored prefixes. [DeepSeek tool calls](https://api-docs.deepseek.com/guides/tool_calls/) · [DeepSeek context caching](https://api-docs.deepseek.com/guides/kv_cache/)

Native mode uses local account permissions and the login path. New sessions on macOS can explicitly restrict the shell. The host still handles model connections and user-initiated operations. See [security](../SECURITY.md) and the [Harness plan](planning/harness.md).

### State and recovery

| Record | What it answers |
|---|---|
| [Session and checkpoints](../jeeves/src/workbench/session.rs) | Which conversation, configuration and history are saved? Checkpoints can reference immutable history prefixes until a context edit or compaction |
| [Command journal](../jeeves/src/workbench/recovery.rs) | `progress.json` holds the first intent. `progress.jsonl` appends receipts and subsequent intents. Back up both together. Legacy single-file records remain readable. Stop for review on missing or corrupt records or uncertain effects. Never replay commands automatically |
| [Git snapshots](../jeeves/src/workbench/snapshot.rs) · [Rewind](../jeeves/src/workbench/rewind.rs) | Which changes can be inspected or restored? Private snapshots support diffs, selective restore and three-way merges. Git must be available. Snapshot exclusions include generated directories, nested repositories and files over 1 MiB |
| [Web service registration](../jeeves/src/service/mod.rs) | Which local service can the desktop reuse? `web-server.json` holds a private launch URL and process ID for the running service. Its lifetime is independent of the conversation |

The [Web server](../jeeves/src/service/mod.rs) serves the shared UI on loopback. It checks API credentials and request origin, issues scoped read tickets and replays numbered session events on reconnect. The [desktop shell](../clients/desktop/main.js) starts or reuses the service with `jeevesd --background` and monitors `/api/ping`. An isolated [preload](../clients/desktop/preload.js) bridges native operations such as folder selection and clipboard images.

[Desktop control](desktop-control.md) reuses the selected Responses connection (pinned to `gpt-6.1-terra`) or DeepSeek connection and the kernel in a temporary conversation. The [workbench](../jeeves/src/workbench/desktop/) exposes one `bash` action restricted to `desktop` arguments. With a verified, live single window, fast decisions use `none` and reviews use `low`. Other scopes use `low` and `medium`, with `none` available for the first complete voice instruction when no review is due. Review takes place at the next decision. The [model adapter](../engine/models/src/responses.rs) owns preconnection after consent, WebSocket transport, steering and HTTP fallback. Every action requires a current view. A [window sampler](../clients/desktop/native/WindowMotion.swift) records short-lived changes under the same grant. The [model context](../jeeves/src/workbench/desktop/motion.rs) can reuse recent evidence within one instruction. Pixels stay out of the resumable kernel conversation and old view IDs cannot authorize inputs. A mid-generation correction can continue the previous response. Only a verified successor can produce actions.

A [local pipe](../environments/digital/src/desktop.rs) connects the [Mac panel](../clients/desktop/native/) to the service. The service can open or reveal the bar. Session, model and scope stay bound to the local grant. [Dictation](../clients/desktop/native/Speech.swift) revokes old input at the audio callback. The user can send stable clauses, wait for a complete utterance or proofread locally. Each partial revision allows one decision. [Local samples](../clients/desktop/native/SpeechTimeline.swift) align pointer and speech timing. Raw audio stays on the Mac.

[Background control](../clients/desktop/native/WindowControl.swift) checks the selected system window and accessibility identities. It uses window-local control actions with no global input. Foreground operation rechecks focus and pixels in the grant. [Local checks](../clients/desktop/native/Review.swift) require one-time approval for high-risk or ambiguous actions. The model can request additional review. [Sequences](../clients/desktop/native/Sequence.swift) bind every target to one observation and check takeover and post-input target frames at each step. [Gestures](../clients/desktop/native/Gesture.swift) use monotonic timing. Receipts preserve confirmed steps. A missing receipt stops execution and requires manual review on reopening.

## Extend the engine

- **Replace the model.** Implement [`Model`](../engine/kernel/src/model.rs). Keep provider-specific replay data in its associated state. Return text, calls and reported usage in `Reply`.
- **Replace the environment.** Implement [`Environment`](../engine/kernel/src/action.rs). Validate arguments without side effects, enforce authority at dispatch and report uncertain outcomes as `Pending`. The empty environment `()` permits only conversation.
- **Add durable execution when needed.** [`Store`](../engine/runtime/src/storage.rs) expects a private local directory and cooperating processes. Keep each durable document and its sibling lock together. [Delegation](../engine/runtime/src/delegation.rs) checks an approved message, recipient, action, input, expiry and withdrawal. The workbench uses its own command journal for local shell work.

### Check your changes

```sh
just check-architecture
cargo test --locked -p jeeves-kernel --lib
cargo test --locked -p jeeves --lib lost_journal_or_unconfirmed_command_cannot_be_treated_as_idle
cargo check --locked -p jeeves-cli --bin jeeves
```

See [the local walkthrough](rehearsal.md) for more tests and [contributing](../CONTRIBUTING.md) for the full check suite.
