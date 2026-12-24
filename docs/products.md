# What Jeeves can do today

**English** · [简体中文](products.zh.md) · [Docs](README.md) · [Architecture](architecture.md) · [Evaluation](evaluation.md)

Start in the [local workbench](local-execution.md). You can edit a file, schedule another check and return to the same conversation from the result. A completed file check can also lead to a simulated handoff. [One Jeeves](planning/unified-agent.md) explains what connects these steps.

| I want to… | Module | Available today | Check the result |
|---|---|---|---|
| Change a repository, inspect files or run tests | [Workbench](../jeeves/src/workbench) | Interactive terminal, headless CLI, ACP for editors, local Web UI and Electron desktop | Inspect the diff, command results and independent checks |
| Revisit a commitment | [Commitments and memory](../jeeves/src/commitments) | Web, desktop, `jeeves follow`, standalone CLI and Rust library | Check the revision, next wake and local inbox receipt |
| Study a handoff under changing conditions | [Handoff verification](../environments/physical/src/handoff.rs) | Workbench simulation and Rust library | Match the device report and receipt to the original operation |

The unified `jeeves` crate always includes follow-ups and simulated handoffs. [CLI](../clients/cli/Cargo.toml), [`jeevesd`](../jeeves/src/bin/jeevesd.rs), Web and desktop are thin channels over it. Hardware stays disabled.

Run the Cargo examples below from the repository root. They use local fixtures and need no provider credentials. The first build may download Rust dependencies.

## Workbench · Review work in a real workspace

Ask Jeeves to “Fix the export bug, run the failing test and show what changed.” A useful report should tell you which files changed, which checks ran against that revision and which checks were skipped. If a dependency is missing, review the patch separately and leave the test result open.

1. Start in a trusted working copy. Pick a connection and model. A session retains its own configuration when you change the default for new sessions.
2. Follow streamed replies and command output. The model sees one `bash` action and may request several commands at once. Jeeves runs them in order.
3. Review changes in the Web or desktop workbench, or use Git in the same folder. With Git snapshots available, you can rewind the conversation, files or both. Check for edits made after the turn before restoring.
4. Resume a saved session with the same local data directory. If Jeeves flags an interrupted command, inspect the recorded command and current files first. Repeating an edit can apply it twice.

**Native mode runs commands with your OS permissions. Ordinary workspace work runs directly; critical external or out-of-boundary actions pause for approval.** The working directory sets the starting location. macOS also supports a restricted shell for new sessions. For untrusted input, isolate the whole process. See [local execution](local-execution.md) for setup, trust, snapshots and verification.

Try the [CLI and Web integration test](../clients/cli/tests/workbench.rs). A local model fixture asks Jeeves to create `made.txt`. The test checks its contents, resumes a conversation, and exercises the authenticated Web API over loopback.

```sh
cargo test --locked -p jeeves-cli --test workbench general_headless_tools_sessions_and_web
```

## Follow up in the workbench

1. In Web or Electron, preview a file such as `report.md` and choose **Check later**. Or type “Check again tomorrow at 9 am on report.md and notify me if it changes” in that conversation. Use `/follow` to open the form explicitly.
2. Review the file, version and local time, then choose **Schedule**. Choose one regular file up to 16 MiB inside the project. Links are excluded. Leaving the file blank creates a reminder. For a one-time comparison you can also check on the first detected change.
3. Keep the local web service running. It catches up after restart. Unchanged files leave a check record quietly. Changes and read failures appear in the local inbox. In **Follow-ups**, open the item to reschedule, pause, cancel, compare versions or return to the conversation.

With the [binary on your path](../README.md), use the same local data directory to inspect these records from a terminal. `jeeves follow --json` reads one explicit request from standard input. Both commands below list the records.

```sh
jeeves follow
printf '%s\n' '{"action":"list"}' | jeeves follow --json
```

### Optional actions on a changed file

Ordinary comparisons and reminders run without a model. For a **one-time** file check, review any extra actions and their expiry before scheduling.

- **Run a check on an isolated copy** where supported. For example, `grep -q 'Ready' report.md` runs against a single-file copy with no network and a 20-second limit.
- **Prepare a candidate for my review** allows up to one potentially paid request to the displayed model destination. It sends the changed UTF-8 text (up to 64 KiB), instructions and any check exit code. With both options selected, a failing check triggers drafting and the same check runs on the candidate. Review the candidate separately. The original stays untouched. An uncertain outcome stops automatic retries.

### Weekly plans and preferences

Try “Remind me every Wednesday at 9 am to prepare the weekly report.” Review **Repeat weekly** before scheduling. Weekly plans support reminders and comparisons only. In **Follow-up settings**, set quiet hours or a vacation, correct or forget preferences, and publish a local reminder template under **Weekly skills**. Pin the approved version or follow updates within its scope. Broader requirements pause the plan for approval.

You can dismiss a conflict for one occurrence or turn off conflict suggestions. Mark missed or unnecessary alerts in the check history and review the counts in **Statistics**.

### Keep related work in one task

Open **Follow-ups → New task** in Web or Electron. If a conversation is open, Jeeves links it when you create the task. From another workspace, open the same task and choose **Link current conversation**. Choose an existing follow-up to see its checks, candidate and simulated handoff from the task. Open each linked conversation to review its workbench evidence. Use `jeeves task` to list IDs and `jeeves task TASK_ID` to view the same links.

For a second device, run `jeeves task issue-device TASK_ID phone` on the host. It returns a credential once, with a 24-hour expiry. Over an authenticated encrypted tunnel to the host's loopback service, read `GET /api/tasks/TASK_ID` with the credential in the `Authorization: Bearer` header. The response contains the task title, follow-up states and simulated operation status. Run `jeeves task revoke-device phone` to withdraw access early. Reissuing for the same label replaces the previous credential.


## Commitments and preferences

Create reminders or edit schedules in the workbench. Use `jeeves follow` to see the same account's follow-ups. The former file-based `personal` command is retired. Its files remain where they were saved and can be read as JSON. Review any reminders you still need and schedule them in the workbench.

[Preferences](../jeeves/src/memory.rs) record a value, source and revision. Correcting or forgetting a preference invalidates previous sharing grants. Confirmed commitments remain in effect.

## Handoff · Verify a simulated handoff

In **Follow-ups**, open a completed one-time file check and choose **Simulate a handoff**. Enter parcel `kit-2`, destination `booth-b` and an expiry within 24 hours. Choose **Observe**, review the scene and **Confirm handoff**. In **Simulate events**, choose **Arrive**. When arrival is verified and authorization is still valid, Jeeves checks the file once more. A matching file version leaves the parcel contents unverified.

The [device host](../environments/physical/src/device/mod.rs) returns the model execution and independently assessed progress. Its [simulator](../environments/physical/src/) exposes one `act` action for observation, submission, cancellation and result lookup. A final model answer can still leave the operation unresolved.

| Device observation | Decision |
|---|---|
| The scene expired, the parcel moved or recipient identity is uncertain | Observe again or ask for recipient verification before submission |
| Cancellation was acknowledged | Await evidence of a stop, including when it stopped and whether the parcel was staged |
| The connection dropped after submission | Keep the last observation time and query the original operation on reconnection |
| The device reports success | Require a timely receipt matching the source, device, requester, goal revision, operation, parcel and destination |

```sh
cargo test --locked -p jeeves-physical --test handoff
cargo test --locked -p jeeves-physical --test lockout
```

The [receipt tests](../environments/physical/tests/handoff.rs) reject mismatches and incomplete stop records. The [lockout test](../environments/physical/tests/lockout.rs) verifies that even a complete review record leaves hardware disabled.

## Design case · Ask Jeeves to track a return

> Track my return and tell me when the courier collects it.

This is a design exercise for contributors. The repository provides [versioned delegation](../engine/runtime/src/delegation.rs) and [authorization checks](../engine/runtime/src/delegation.rs). A live carrier integration, physical handoff and end-to-end notification are outside this example.

**Agree on the follow-up.** Jeeves uses the commitment rules to record the owner, goal revision, next check and any outstanding decision. A change of recipient requires a new authorization decision. A weekly review of all returns would be a separate duty.

**Check the paperwork.** Given access to specific revisions of the return instructions and two shipping labels, Jeeves should use the workbench to identify the correct order, cite the deadline and flag conflicting labels. A revised checklist needs a fresh check. The device only needs the parcel, authorized destination and handoff scope.

**Verify the handoff.** Suppose the handoff simulator accepts `R-17`. A restart should trigger a query for `R-17`. A second submission could hand over the parcel twice. If permission is withdrawn after acceptance, track the cancellation request and the observed outcome separately.

| What happened | What the owner should hear |
|---|---|
| The device report and carrier receipt agree | “The courier collected the parcel. The refund is still unconfirmed.” |
| The receipt refers to a different label | “The records disagree. Collection needs review.” |
| The handoff is verified but the notification result was lost | “Collection confirmed. Checking notification status.” Reconcile the original send before sending again |

A simulated receipt can only establish a simulated handoff. See [evaluation](evaluation.md) for the evidence behind current claims.
