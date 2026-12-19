# Choosing a Jeeves agent

**English** · [简体中文](products.zh.md) · [Docs](README.md) · [Architecture](architecture.md) · [Evaluation](evaluation.md)

A coding session, a reminder and a device handoff each need a different definition of “done”. Start with the evidence you expect at the end.

| I want to… | Use | Available today | Check the result |
|---|---|---|---|
| Change a repository, inspect files or run tests | [General](../agents/general/) | Interactive terminal, headless CLI, ACP for editors, local Web UI and Electron desktop | Inspect the diff, command results and independent checks |
| Remember a commitment and revisit it later | [Personal](../agents/personal/) | Single-owner local CLI and Rust library | Check the commitment revision, next wake and local inbox receipt |
| Study a handoff under changing conditions | [Robot-use](../agents/robot/) | Rust library and device simulator only | Match the device report and receipt to the original operation |

Each uses the same [kernel](architecture.md) when it needs a model. Personal can process reminders without inference. General alone exposes the local workspace shell. Robot-use has no hardware entry point.

Run the examples below from the repository root. They use local fixtures and need no provider credentials. The first build may download Rust dependencies.

## General · Review work in a real workspace

Ask General to “Fix the export bug, run the failing test and show what changed.” A useful report should tell you which files changed, which checks ran against that revision and which checks were skipped. If a dependency is missing, review the patch separately and leave the test result open.

1. Start in a trusted working copy. Pick a connection and model. A session retains its own configuration when you change the default for new sessions.
2. Follow streamed replies and command output. The model sees one `bash` action and may request several commands at once. General runs them in order.
3. Review changes in the Web or desktop workbench, or use Git in the same folder. With Git snapshots available, you can rewind the conversation, files or both. Check for edits made after the turn before restoring.
4. Resume a saved session with the same local data directory. If General flags an interrupted command, inspect the recorded command and current files first. Repeating an edit can apply it twice.

**Native mode runs commands with your OS permissions, without approval prompts.** The working directory sets the starting location. macOS also supports a restricted shell for new sessions. For untrusted input, isolate the whole process. See [local execution](local-execution.md) for setup, trust, snapshots and verification.

Try the [CLI and Web integration test](../clients/cli/tests/general.rs). A local model fixture asks General to create `made.txt`. The test checks its contents, resumes a conversation, and exercises the authenticated Web API over loopback.

```sh
cargo test --locked -p agent-cli --test general general_headless_tools_sessions_and_web
```

## Personal · Keep a commitment over time

The [local CLI](../clients/cli/src/personal.rs) uses one fixed owner, `local-owner`. It stores the account in a file you choose. Use a private directory. The caller advances time in UTC minutes and invokes `tick` to process due items. A local inbox receipt confirms a write to that account. External push, automatic background wakeups and multi-user authentication require a separate host.

### Try a rescheduled reminder

Create a temporary account. Set a reminder for minute 6, then move it to minute 8 at minute 4. The example uses Cargo's default target path.

```sh
cargo build --locked -p agent-cli --bin agent-personal
account="$(mktemp -d)/account.json"
./target/debug/agent-personal init "$account"
./target/debug/agent-personal remind "$account" returns "Check the return" note 6 3
./target/debug/agent-personal reschedule "$account" returns 1 8 4
./target/debug/agent-personal next "$account"
./target/debug/agent-personal tick "$account" 8
```

`next` prints `8`. Run the last command twice and inspect `inbox`. You should see one receipt for revision 2. Use `query` to inspect the account and `revoke` to stop future work for a commitment. The [CLI tests](../clients/cli/tests/personal.rs) also cover preference revisions and forgetting.

### Separate preferences, duties and advice

- [Preferences](../agents/personal/src/memory.rs) record a value, source and revision. A shared read is limited to an authorized reader, revision and expiry. After correction or forgetting, the old share cannot retrieve the previous value. Forgetting a preference leaves separately confirmed commitments in place.
- [Weekly schedules](../agents/personal/src/schedule.rs) are available through the Rust library. `Pinned` keeps the approved skill version. `Live` follows updates within the approved permissions. A broader version puts the commitment into `NeedsApproval`.
- [Read-only advice](../agents/personal/src/conversation.rs) uses a model only when requested. `ask` includes the question by default. To attach a commitment or preference, specify its exact revision. The CLI asks you to review the proposed paid request. The model has no actions and cannot confirm an event, send a message or change the account.

## Robot-use · Verify a simulated handoff

The [device host](../hosts/device/src/lib.rs) returns the model execution and independently assessed progress. Its [simulator](../environments/physical/src/) exposes one `act` action for observation, submission, cancellation and result lookup. A final model answer can still leave the operation unresolved.

| Device observation | Decision |
|---|---|
| The scene expired, the parcel moved or recipient identity is uncertain | Observe again or ask for recipient verification before submission |
| Cancellation was acknowledged | Await evidence of a stop, including when it stopped and whether the parcel was staged |
| The connection dropped after submission | Keep the last observation time and query the original operation on reconnection |
| The device reports success | Require a timely receipt matching the source, device, requester, goal revision, operation, parcel and destination |

```sh
cargo test --locked -p agent-robot --test receipt
cargo test --locked -p agent-physical --test lockout
```

The [receipt tests](../agents/robot/tests/receipt.rs) reject mismatches and incomplete stop records. The [lockout test](../environments/physical/tests/lockout.rs) verifies that even a complete review record leaves hardware disabled.

## Design case · One return across three agents

> Track my return and tell me when the courier collects it.

This is a design exercise for contributors. The repository provides [versioned delegation](../protocol/src/delegation.rs) and [authorization checks](../runtime/src/delegation.rs). A live carrier integration, physical handoff and end-to-end notification are outside this example.

**Personal owns the promise.** It records the owner, the goal revision, the next check and any decision the owner still needs to make. A change of recipient requires a new authorization decision. A weekly review of all returns would be a separate duty.

**General prepares evidence.** Given access to specific revisions of the return instructions and two shipping labels, it should identify the correct order, cite the deadline and flag conflicting labels. A revised checklist needs a fresh check. The device only needs the parcel, authorized destination and handoff scope.

**Robot-use reports the operation.** Suppose the device accepts `R-17`. A restart should trigger a query for `R-17`. A second submission could hand over the parcel twice. If permission is withdrawn after acceptance, track the cancellation request and the observed outcome separately.

| What happened | What the owner should hear |
|---|---|
| The device report and carrier receipt agree | “The courier collected the parcel. The refund is still unconfirmed.” |
| The receipt refers to a different label | “The records disagree. Collection needs review.” |
| The handoff is verified but the notification result was lost | “Collection confirmed. Checking notification status.” Reconcile the original send before sending again |

A simulated receipt can only establish a simulated handoff. See [evaluation](evaluation.md) for the evidence behind current claims.
