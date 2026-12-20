# One Jeeves that follows through

**English** · [简体中文](unified-agent.zh.md) · [Current capabilities](../products.md) · [Architecture](../architecture.md) · [Harness plan](harness.md)

**All four stages are connected in the local workbench.** Set a follow-up in the original conversation. Jeeves remembers which file to check and when. After a change, inspect the evidence, review a candidate or confirm a simulated handoff in that task. Questions and coding still go straight to the workbench.

Start with the [workbench guide](../products.md). This table scopes the current implementation. Later sections also describe longer-term goals.

| Capability | Local scope | Regression coverage |
|---|---|---|
| Links and catch-up | One goal, an optional originating conversation and one optional file per follow-up. Compare content digests. A stopped service resumes with the version available at restart | [Eight paths each for two file types](../../jeeves/src/followups/tests.rs) |
| Conversational setup | Common English and Chinese time expressions and `/follow` open a review form. A change can trigger one early check. Opt into isolated verification on macOS and one model request with no tools. Review a single-file candidate | [Workbench regression](../../clients/desktop/tests/follow-ui.cjs) |
| Recurring work | Weekly reminders and comparisons. Pin a skill or follow updates within the approved scope. Edit or forget preferences and mute suggestions about simultaneous duplicates | [Domain tests](../../jeeves/tests/work.rs) · [Two clients](../../clients/desktop/tests/weekly.cjs) |
| Simulation | After a one-time file check, bind one parcel and destination. Recheck the approved file after verified arrival. Hardware remains locked | [Handoff and recovery](../../environments/physical/src/device/simulation/tests.rs) |

This version has no always-on cloud worker, cross-account sync, open-ended source discovery or automatic multi-file repair. Automatic builds, calendar integration and verification of package contents in the release example are future goals.

## What each direction contributes

| Existing work | What users want to know | Role in one product |
|---|---|---|
| Commitments | What should keep moving while I'm away? When will you need me? | For any task, users can specify when to follow up, which events should trigger work, what actions are allowed and when to interrupt them |
| Workbench, especially coding | Can you handle complex work and give me something I can inspect and revise? | A general workbench with coding as its first demanding specialty. Research, data processing and writing can also use files, programs and independent checks |
| Handoff verification | What has happened on site? What can you do there? Did the action finish? | Devices provide observations and actions. The device side assesses local conditions, stops operations and verifies outcomes |

These capabilities share the [kernel](../../engine/kernel/src/loop.rs). The workbench and CLI use the [product host](../../jeeves/src/followups/mod.rs) to access the same commitment. The service supplies time for background checks.

**What happens when someone proposes a fourth product module?** For a research request, first check whether Jeeves can read approved sources, compare evidence, write a report and revisit it regularly. Add provenance records for missing citations or a side-by-side view for comparing sources. Add a connector only when an external system requires one. The user still asks once.

## What users see

**Start anywhere.** Open Jeeves and ask a question without creating a project. Open a repository to go straight to the workbench with its editor, terminal, diffs, tests and rewind controls. Everyday questions stay in the conversation. Only work the user asks Jeeves to follow up on enters the follow-up list.

**Pick up a task where you left off.** The home screen puts “Needs my decision” and “New results” first. Other follow-ups stay quietly in the list. Selecting a task opens just that task. Code diffs, tables, drafts or on-site records appear beside the conversation as needed. Users can reschedule, pause, revoke or inspect the evidence there. A future phone client could show just decisions and results while the computer retains the full workspace.

**Consider a release.** The milestones below introduce this experience in stages.

> Fix the export bug and prepare a demo build. Check again tomorrow at nine and tell me only if something changes. Once I confirm, deliver the package containing the demo device to the booth.

| When | What the user sees | What Jeeves needs to verify |
|---|---|---|
| Today | “The fix passed the tests. Demo build v3 is ready. I'll check for changes tomorrow at 9 a.m.” | Which source revision the tests covered and which build produced the artifact. Confirm the follow-up scope, time and device action separately |
| Overnight | A colleague changes the source. The user can leave the background details to Jeeves | The original record still applies to v3. The new revision needs fresh verification |
| Tomorrow at 9 a.m. | “The source changed. v3 is still yesterday's build. Rebuild?” | Stop here if permission covers only a version comparison. If nothing changed, record the check and stay quiet |
| After the user decides | Rebuild in the original workbench. Show the package, destination and action awaiting confirmation separately for the handoff | A successful build leaves the device update unverified. On-site evidence must link the package to the software version |
| Device disconnects | “Simulated handoff submitted. Outcome pending verification.” | Query the original operation ID. Only a matching simulated receipt can confirm the simulated handoff |

**Another user just wants to track a price quote.** Select the file and ask Jeeves to “Check again on Friday and tell me only if it changes.” The first release can report whether the file changed. Identifying which item went up in price comes later, with permission to read the table. Both tasks share follow-up, rescheduling, revocation, notification and recovery logic. Adding the quote example should require no business-specific branches in production code.

## How proactive Jeeves should be

| User request | What Jeeves can do | What still has to wait |
|---|---|---|
| “Take a look at this” | Complete the current request and mention any risks and suggestions in the reply | Ongoing monitoring or saving a lasting preference |
| “Tell me if anything changes” | Check the specified sources as agreed, combine duplicate events, respect quiet hours and show evidence from the previous and current checks | Reading additional sources, editing files or contacting others |
| “If it fails, fix it and let me review” | Diagnose, edit and verify in an authorized, isolated workspace and deliver a patch for review | Publishing, merging, sending or any other action outside the agreement |
| “Handle this for me every week” | Save an ongoing responsibility and record each outcome. Specify which steps can run automatically, when authorization expires and when to involve the user | Adding recipients, expanding permissions or changing the on-site target requires fresh authorization |

**Jeeves should also flag problems the user may have missed.** Suppose the user has authorized follow-up on a release. The demo date moves up and the latest verification still covers an old revision. Jeeves suggests an earlier check in the original task, explains the evidence and the consequences of waiting, and lets the user dismiss the suggestion or turn off similar ones. Use only authorized events and sources. Combine duplicate changes first. Let software compare facts directly where possible. When judgment requires a model, require explicit opt-in, limit data and spending, and record usage. Background inference is off by default.

**A device can also initiate a follow-up.** Suppose the user asks Jeeves to check the demo device's software version when it arrives at the booth. The simulator reports arrival. Jeeves verifies the package identity and consults the approved build records. If the versions differ, it shows the discrepancy and possible next steps in the original task. The event can trigger an agreed check. Installing a new version requires its own authorization.

## How a task spans multiple runs

A [Task](../../jeeves/src/task.rs) keeps one owner goal and links several conversations across workspaces. Each follow-up retains its original conversation, approval and operation record, and can be linked to one task. The task view resolves the links to workspaces, follow-ups, evidence and simulated handoffs. An owner can grant another device a short-lived read of one task's status. Ordinary coding turns keep their current path.

| Record | Who maintains the facts | What the unified view reads |
|---|---|---|
| Goal and revision | The host tracks the owner and goal revision. A change to the goal creates a new revision | Current request, linked sessions and references to deliverables |
| Follow-up agreement | [Commitments](../../jeeves/src/commitments/schedule.rs) and [scheduling](../../engine/runtime/src/scheduler.rs) track rescheduling, revocation, the next wake-up and the current trigger | Next check, permitted actions and notification conditions. Rescheduling updates only the agreement revision |
| Sessions and runs | [Existing sessions](../../jeeves/src/workbench/session_meta.rs), the [command journal](../../jeeves/src/workbench/recovery.rs) and the [runtime](../../engine/runtime/src/authority.rs) each retain their own records | Goal revision, input versions, authorization, result references and actions awaiting verification for this run |
| Deliverables and evidence | [Workspace verification](../../jeeves/src/workbench/evidence.rs), the local inbox and the [device host](../../environments/physical/src/device/mod.rs) each verify their part | Which version passed which checks, where the notification was recorded and what was actually observed on site |

Build the unified view from references so it can be reconstructed. Keep one copy of each conversation and command journal. Derive status from the underlying records without a separate “done” flag. Users can see “Patch verified”, “Recheck tomorrow morning” and “Handoff awaiting confirmation” at the same time. Closing a window, archiving a session or rewinding code must preserve the record of actions that already took place. List active commitments before removing a link.

**Share memory by purpose.** Users can inspect, correct and forget personal preferences. Project material stays in its project. Tasks reference only authorized versions. Devices receive only the fields needed for the operation. Reuse the [sharing rules for provenance and versioning](../../jeeves/src/memory.rs). A correction or withdrawal prevents new references to the old data. Check past actions against the versions used at the time. Preferences may influence presentation. Sending messages or operating devices requires separate authorization.

**Expose actions by environment.** Conversation alone can run without actions. Digital work keeps a single `bash` action with multiple calls per reply. The physical environment exposes `act` for a standalone handoff run. In the workbench, the user operates the simulation directly and the device host verifies the outcome. Hosts check [delegation authority](../../engine/runtime/src/delegation.rs) and hand over only the necessary inputs and results. The original model and reasoning settings stay intact. This requires no always-on router or conversation between roles.

**Separate foreground and background permissions.** Native shell commands use the local account's permissions. A working directory cannot limit access to other files. Follow-ups default to comparing one chosen file. A separately approved command can check an isolated copy on macOS. If isolation is unavailable, the check is blocked. Sessions, project instructions and model output cannot grant background permissions.

## Consolidated product structure

The workspace is organised into four layers and seven crates. The [dependency rules](../../scripts/layout.py) enforce the direction.

1. **One product and thin channels.** The `jeeves` crate owns identity, tasks, memory, commitments, the workbench and handoff wiring, and serves the local API. The `jeeves` CLI and `jeevesd` daemon use that product crate. Web and desktop use the local API.
2. **One record set, one module per specialty.** `identity.rs` supplies one authenticated owner; `task.rs` links conversations, follow-ups, evidence and device views; `memory.rs` holds scoped preferences and shares. Commitments, workbench and handoff modules keep their own evidence and validation rules without separate entry points or agent roles.
3. **Connect the device host.** The physical environment crate owns the simulator, device host, handoff verification and simulation protocol. The local workbench binds it directly, with no optional feature flag. Hardware stays locked.

## Delivery sequence

| Stage | What users get | When to advance |
|---|---|---|
| 1 · Follow up on current work | Choose “Check later” on a reviewed file or deliverable. Set a local time and see the scope and notification conditions. Start with automatic checks while the local service is running and catch-up checks after restart | Code files and ordinary documents share one path. Rescheduling, revocation, restart and loss of access have visible outcomes. No manual `tick` is needed |
| 2 · Ask in plain language and continue after a change | Create the same agreement in the original conversation. Confirm, edit and cancel it there. Connect authorized events and support conditional revalidation, document updates and proposed fixes | Users never have to choose an agent or repeat the background. Old evidence no longer applies when inputs change. Execution stops on loss of isolation or authorization, with no duplicate actions |
| 3 · Take ongoing responsibility | Support recurring responsibilities, editable preferences, suggestions about conflicts across tasks and continuity across clients. Pinned responsibilities retain the approved snapshot. Skills that follow updates stay within existing permissions | Test rescheduling, vacations, upgrades, revoked permissions and simultaneous actions on two clients. Each alert has a traceable reason and an off switch. Measure missed alerts and unwanted interruptions |
| 4 · Connect to the physical world | Bring simulated device observations, confirmations, handoffs, cancellations and verification into the original task. Keep simulation regression tests from stage 1 onward | After a disconnect, query only the original operation. Show cancellation requests and confirmed stops separately. Hardware stays [locked](../../environments/physical/tests/lockout.rs) pending a separate review for real devices |

**Keep evaluating coding independently.** Continue the [Harness plan](harness.md) for the first correct edit, verification after edits and normal delivery. Keep direct project access through the editor and terminal and keep the kernel and environment crates independent of product code. Reuse existing execution and artifact checks as Jeeves expands into research and data processing. Add an environment or specialized view only when distinct actions or acceptance criteria call for one.

### Three reviewable changes for stage 1

1. **Links and baselines.** In the [local host](../../jeeves/src), link the current user, goal revision, optional session and selected file version. First freeze examples of everyday questions, code and documents in temporary directories. Link older sessions on demand. Skip bulk migration and keep project paths out of personal preferences.
2. **Due checks and recovery.** Reuse the scheduling policy. Deduplicate by agreement ID, revision and scheduled time for this occurrence. Check revocation and revision before claiming work and again before writing results. Compare the specified file with the baseline and commit the result and local inbox record together. Stay quiet if nothing changed. Mark unreadable files as failed checks. Show missed checks while the service is offline and record the actual time of catch-up checks after restart. Verify the original operation first whenever its effect is uncertain.
3. **Resume the original work.** Share “Check later” and task details across [web and desktop](../../clients/web/). Let the CLI query the same record. Open a change notification to return to the conversation and see the checked and current versions. Users can say “Do that again on the new version” without pasting the inputs again. Start with explicit scheduling controls and add natural language later. A rollback preserves records, stops new scheduling and shows operations awaiting verification. Older sessions, checkpoints and command journals remain independently readable.

## How to judge progress

**The primary metric is the share of follow-ups delivered as agreed, with evidence and without another nudge from the user.** Count all occurrences due during the observation period except those revoked before triggering. Approvals agreed in advance do not count as nudges. Report missed checks, late checks, unknown outcomes and catch-up checks after restart separately. Also report false alerts, missed alerts, how often users repeat context and total cost per success.

Calculate separate rates for unchanged inputs, changes requiring notification and changes requiring further work. Silence counts as success for an unchanged input when the agreement calls for it and the check is on record. A requested fix counts only when the patch passes independent checks and reaches the user. This keeps a high volume of silent checks from masking failures on complex work.

Feature checks use disposable workspaces, a loopback model fixture and simulated devices. The longer-term targets below still require first-time user trials and separately authorized live evaluations.

| What to demonstrate | How to verify it |
|---|---|
| Everyday use is easier | At least 8 of 10 first-time users can independently set a follow-up, reschedule it and find the result. No one needs to choose an agent. Ordinary questions add 0 commitments and 0 hidden model calls |
| Follow-up is reliable | Test both file types for unchanged content, changes, rescheduling, revocation, catch-up after downtime, concurrent wake-ups, read failure and revision conflicts. Check the records and notification counts in all 16 deterministic cases. Require 0 duplicate alerts, 0 new executions after revocation and 0 out-of-scope reads |
| Professional capabilities hold up | Run `just check`, `just smoke-native`, `just check-harness` and `just check-ui`. Compare requests, tool calls and receipts using identical scripts. Obtain separate authorization for live evaluations. Fix the model, reasoning settings, environment and tasks. Report independent passes, normal deliveries, requests, calls, tokens, elapsed time and cost per delivery including failed attempts separately |
| On-site outcomes are trustworthy | Test lost receipts, duplicate events, moved packages, wrong destinations, revocation without a confirmed stop and reconnection. Require 0 duplicate submissions, 0 false completion reports and 0 false stop reports. Report simulation results separately |

First find out whether users are willing to entrust a second task to Jeeves. If they frequently have to ask for updates, repeat themselves or switch entry points, improve follow-up first. If expansion causes duplicate execution, unauthorized actions, lost records or a reproducible regression in coding delivery, pause expansion and keep the original workflow available.
