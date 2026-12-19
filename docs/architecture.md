# Architecture

**English** · [简体中文](architecture.zh.md) · [Docs](README.md) · [Agent guide](products.md) · [Local execution](local-execution.md)

The smallest Jeeves program needs a model, an environment and a prompt. The model decides what to do next. The environment controls what can run. The kernel pairs each call with an observation and knows when to wait. A host decides what to save, which permissions apply and how to recover.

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

[`Agent::run`](../kernel/src/loop.rs) steps while the agent is `Ready`. A host that needs to record intent before execution can split a step into `decide`, `pending_group` and `accept`.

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
2. [Instructions](../hosts/local/src/general/instructions.rs) combine product guidance with trusted project content. The nearest explicit directory decision controls project instructions, skills and custom commands. Global skills and configured MCP servers are separate. The model can reach MCP via the CLI through `bash`.
3. [`EventModel`](../hosts/local/src/general/turn.rs) attaches images and projects a request view. The six most recent groups of tool results stay intact. Older large observations may shrink to head and tail excerpts. Projection leaves the stored history intact. Compaction is a separate operation that summarizes an older prefix and preserves current calls, receipts and input on a context-limit retry.
4. [Model adapters](../adapters/models/src/) handle Chat Completions including DeepSeek, OpenAI Responses and Anthropic Messages. They preserve provider replay fields such as DeepSeek's `reasoning_content`. The host streams text and reasoning events, retracts provisional output on a stream reset and [accounts for](../hosts/local/src/general/usage.rs) retries, compaction, suggestions and missing usage.
5. [`GeneralEnv`](../hosts/local/src/general_env.rs) offers only `bash`. The host runs calls in order via [`/bin/bash -c`](../hosts/local/src/general_shell.rs), with selected environment variables and a cached login `PATH`. It streams output to the client and a per-command log. A bounded preview returns to the model.

**General runs with the local user's permissions.** Project trust controls instruction loading. Commands and hooks can access resources beyond the working folder without a sandbox or per-command approval. Use an isolated machine or VM for untrusted projects. See [security guidance](../SECURITY.md).

### State and recovery

| Record | What it answers |
|---|---|
| [Session and checkpoints](../hosts/local/src/general/session.rs) | Which conversation, configuration and history are saved? Checkpoints can reference immutable history prefixes until a context edit or compaction |
| [Command journal](../hosts/local/src/general/recovery.rs) | Did a command run? The host writes `unconfirmed` to `progress.json` before dispatch and records `observed` with the matching result. Interrupted work requires review before automatic continuation |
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
