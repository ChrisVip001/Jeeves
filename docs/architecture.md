# Architecture

**English** · [简体中文](architecture.zh.md) · [Docs](README.md) · [Agent guide](products.md) · [Local execution](local-execution.md)

The smallest Jeeves program needs a model, an environment and a prompt. The model decides what to do next. The environment controls what can run. The kernel pairs each call with an observation and knows when to wait. A host decides what to save, which permissions apply and how to recover.

## What makes a harness thin

Jeeves aims for a **thin harness**. Trace the path from user input to the next observation the model receives. Review everything that changes what the model sees, which actions it can take or when it can act. Moving code leaves that behavior unchanged. The kernel can grow to remove duplicated orchestration and keep callers consistent.

- **The model chooses the next step.** General offers one `bash` action with multiple calls per reply. The model decides what to read, when to edit, how to verify and when to answer.
- **The engine preserves facts.** The kernel owns state transitions, call pairing and pending effects. Context projects a request. Adapters preserve native provider state. Hosts and environments enforce authority and record intent and receipts. Never replay a write with an uncertain outcome.
- **Products interpret outcomes.** General reports answers, changes and checks separately. Personal checks authorization and commitment revisions. Robot-use requires independent observations and confirmed stops. Model text cannot replace that evidence.

With fixed inputs, compare actual requests, automatic model calls, repeated actions, lost receipts and cost per completed delivery. Identify which decision point disappeared or which fact now has a single owner. See the [review and implementation checks](planning/harness.md#thin-harness-review).

## Follow one decision

Run the [inventory example](../examples/minimal.rs) from the repository root. It uses a scripted model and an in-memory map. No account or network service is involved.

```sh
cargo run --locked -p agent-kernel --example minimal
```

1. The environment declares one action, `lookup`. The model requests `boxes` and `units` in a single reply.
2. The kernel validates the entire group. The environment deliberately returns the two observations in reverse order.
3. The kernel matches IDs and restores call order. The model multiplies 7 by 12 on its next decision. The example asserts and prints `84 units`.

**One action can serve many calls per decision.** An environment can also declare no action, as Personal does for advice. The [kernel manifest](../kernel/Cargo.toml) lists `serde_json` and optional `serde` as its only production dependencies.

## Find the right layer

| To change… | Start here | Responsibility |
|---|---|---|
| How decisions advance | [Kernel](../kernel/src/loop.rs) · [State](../kernel/src/state.rs) | In-memory history, pending calls, observations, usage and completion |
| What a model receives | [Context](../context/src/lib.rs) · [Model adapters](../adapters/models/src/) | History projection, streaming, wire formats and provider-specific replay |
| How work survives interruption | [Protocol](../protocol/src/) · [Runtime](../runtime/src/) | Versioned goals and delegation, local storage, leases, receipts, scheduling and recovery |
| What counts as progress | [General](../agents/general/src/) · [Personal](../agents/personal/src/) · [Robot](../agents/robot/src/) | Product instructions, session metadata, commitments, preferences and handoff criteria |
| What runs and where | [Local host](../hosts/local/src/) · [Device host](../hosts/device/src/lib.rs) | Assemble products, providers and environments. Local commands use [digital execution](../environments/digital/src/). Device work uses [simulation](../environments/physical/src/) |
| How people interact | [CLI and server](../clients/cli/src/) · [Web](../clients/web/) · [Desktop](../clients/desktop/) | Terminal and headless sessions, local HTTP and events, browser UI and native integration |

The [dependency rules](../scripts/layout.py) and [architecture check](../scripts/check_architecture.py) keep concrete provider and environment bindings outside the product crates. The General binary can build without Personal.

## Where execution can stop

[`Agent::run`](../kernel/src/loop.rs) steps while the agent is `Ready`. General uses `run_until` to stop between decisions. The environment checks cancellation between calls in the same group. Hosts that persist a decision and authorize individual actions can use `decide`, `pending_group` and `accept`. Recovery validates the completed prefix before dispatching the next action.

| Condition | What the kernel does |
|---|---|
| The model answers without calls | Records `Answered`. An empty first response is an error. A later response without text or calls yields `NoText` |
| A group has an invalid call | Prevents dispatch of the entire group. For one rejected argument set, the environment can supply feedback for the next decision |
| The environment returns `Complete` | Matches all observations by ID. Missing, duplicate or foreign IDs leave the group waiting |
| An effect is uncertain | `Pending` keeps the agent in `Waiting`. The host must resolve the original calls before continuing |
| Cancellation is confirmed | `Cancelled` ends the run. A request to cancel outstanding work alone cannot settle its effects |

A command that exits with a test failure can still return a complete observation. The model can read the failure and try a fix. A lost command result calls for a different response because the edit may already exist.

## Trace a General turn

### Request and execution

1. [`GeneralHost`](../hosts/local/src/general/turn.rs) claims the session, checks for interrupted work, resolves the connection and locks the canonical workspace. It can restore a saved `AgentState` or begin a new conversation.
2. [Instructions](../hosts/local/src/general/instructions.rs) combine product guidance with trusted project content. Skills appear by name with a short description and path. The model can read the full file on demand. Native sessions can also list global skills and MCP servers and invoke the CLI through `bash`.
3. [`EventModel`](../hosts/local/src/general/turn.rs) attaches images and builds a [request view](../context/src/lib.rs). Keep receipts intact while there is room. Under pressure shorten only earlier successful output with a log reference. Keep the latest group, errors, call pairs and native state. On a context rejection retry once if a smaller view exists. Existing model compaction can then summarize older history while retaining this turn's calls, receipts and new input.
4. [Model adapters](../adapters/models/src/) handle Chat Completions including DeepSeek, OpenAI Responses and Anthropic Messages. They preserve provider replay fields such as DeepSeek's `reasoning_content`. The host streams text and reasoning events, retracts provisional output on a stream reset and [accounts for](../hosts/local/src/general/usage.rs) retries, compaction, suggestions and missing usage.
5. [`GeneralEnv`](../hosts/local/src/general_env.rs) exposes only `bash`. The [host](../hosts/local/src/general_shell.rs) executes calls in order, streams results and writes per-command logs. The model receives a bounded preview. The [recovery journal](../hosts/local/src/general/recovery.rs) records intent before execution and appends the outcome. Uncertain effects block further execution.
6. [General](../agents/general/src/delivery.rs) derives success, failure and unresolved counts from typed receipts. `completed` means the model answered. The [host](../hosts/local/src/general/evidence.rs) compares the workspace with its snapshot before and after the user's check.

[Configuration](../hosts/local/src/general/config.rs) resolves a single set of window limits for the routed model. [Context edits](../hosts/local/src/general/context.rs) use kernel operations on whole exchanges. [Adapters](../adapters/models/src/history.rs) synchronize native replay fields. Summaries use only the current model context. [Follow-up suggestions](../hosts/local/src/general/suggestions.rs) require opt-in, deduplicate by turn and record usage separately.

Native mode uses local account permissions and the login path. New sessions on macOS can explicitly restrict the shell. The host still handles model connections and user-initiated operations. See [security](../SECURITY.md) and the [Harness plan](planning/harness.md).

### State and recovery

| Record | What it answers |
|---|---|
| [Session and checkpoints](../hosts/local/src/general/session.rs) | Which conversation, configuration and history are saved? Checkpoints can reference immutable history prefixes until a context edit or compaction |
| [Command journal](../hosts/local/src/general/recovery.rs) | `progress.json` holds the first intent. `progress.jsonl` appends receipts and subsequent intents. Back up both together. Legacy single-file records remain readable. Stop for review on missing or corrupt records or uncertain effects. Never replay commands automatically |
| [Git snapshots](../hosts/local/src/general_snapshot.rs) · [Rewind](../hosts/local/src/general/rewind.rs) | Which changes can be inspected or restored? Private snapshots support diffs, selective restore and three-way merges. Git must be available. Snapshot exclusions include generated directories, nested repositories and files over 1 MiB |
| [Web service registration](../clients/cli/src/general_web.rs) | Which local service can the desktop reuse? `web-server.json` holds a private launch URL and process ID for the running service. Its lifetime is independent of the conversation |

The [Web server](../clients/cli/src/general_web.rs) serves the shared UI on loopback. It checks API credentials and request origin, issues scoped read tickets and replays numbered session events on reconnect. The [desktop shell](../clients/desktop/main.js) starts or reuses the service with `web --background` and monitors `/api/ping`. An isolated [preload](../clients/desktop/preload.js) bridges native operations such as folder selection and clipboard images.

## Extend the engine

- **Replace the model.** Implement [`Model`](../kernel/src/model.rs). Keep provider-specific replay data in its associated state. Return text, calls and reported usage in `Reply`.
- **Replace the environment.** Implement [`Environment`](../kernel/src/action.rs). Validate arguments without side effects, enforce authority at dispatch and report uncertain outcomes as `Pending`. The empty environment `()` permits only conversation.
- **Add durable execution when needed.** [`Store`](../runtime/src/storage.rs) expects a private local directory and cooperating processes. Keep each durable document and its sibling lock together. [Journal recovery](../runtime/src/recovery.rs) supports hosts that bind a goal, route and environment version. [Delegation](../runtime/src/delegation.rs) checks an approved message, recipient, action, input, expiry and withdrawal. General uses its own command journal for local shell work.

### Check your changes

```sh
just check-architecture
cargo test --locked -p agent-kernel --lib
cargo test --locked -p agent-local --lib lost_journal_or_unconfirmed_command_cannot_be_treated_as_idle
cargo check --locked -p agent-cli --no-default-features --bin agent-general
```

See [the local walkthrough](rehearsal.md) for more tests and [contributing](../CONTRIBUTING.md) for the full check suite.
