# Operations

English | [简体中文](operations.zh.md)

Every way to run Jeeves day to day, the recommended environment, and
troubleshooting.

## Supported platforms

| Platform | Status | Why |
|---|---|---|
| macOS (Apple Silicon / Intel) | ✅ first-class | seatbelt sandbox, Keychain, `sh` hooks |
| Linux | ✅ first-class | bubblewrap sandbox, secret-service, `sh` hooks |
| Windows (native) | ❌ refuses to boot (exit 2) | no sandbox backend — per the "no sandbox, no execution" rule `run_command` could never run; hooks need `sh`; the credential store cannot read secrets back, so keys would sit in plaintext `secrets.json` |
| Windows + WSL2 | ✅ use the Linux build | everything above is a real Linux user space |

The refusal happens in the `jeeves` binary at startup (`cfg!(windows)`) with the
reasons printed — a half-working assistant that looks healthy is worse than a
clear no. CI keeps a Windows job for build + unit tests only (no sandbox, no
hooks tests); libraries compile everywhere, the binary simply will not boot.

## Standalone document execution

The local account can start a document run under `JEEVES_HOME`. This example copies a UTF-8 inventory into the local inbox under the destination label `stockroom`. Admission snapshots the source. The first drive prepares the exact document for review. Check the inbox, destination and body, then replace `REV` and `DIGEST` with the displayed `revision` and `approvalDigest`. The last command reads the received bytes.

```sh
jeeves engine start inventory-01 copy inventory.txt stockroom
jeeves engine drive inventory-01
jeeves engine approve inventory-01 REV DIGEST
jeeves engine drive inventory-01
jeeves engine read inventory-01
```

For a transformation, start with `jeeves engine start inventory-01 react inventory.txt stockroom PROFILE 'Summarize the stock level in one sentence'`. Supply a configured user-owned model profile ID. The model uses a tool to observe the source and proposes a result, with at most six reserved attempts on its pinned route. Copy runs require no model configuration. Both routes accept UTF-8 source and delivery documents up to 64 KiB. To run independently, build with `cargo build --locked -p jeeves-engine-local` and substitute `target/debug/jeeves-engine-local` for `jeeves engine`.

For a copy-only installation, build the same command with `cargo build --locked -p jeeves-engine-local --no-default-features`. Either build can resume a copy run in the same `JEEVES_HOME` with its existing approval and receiver receipt. The minimal build can inspect a model run and revoke an outstanding grant. Starting, approving or driving model work requires the default build.

`status ID` shows the revision, operation, human decisions and model attempts grouped by decision number. Use `deny ID REV DIGEST` to decline or revoke before dispatch. A single-use grant lasts for the configured approval timeout. After a receiving-side interruption, use `drive ID` to reconcile. A matching document settles the run, confirmed absence reopens review, and a conflicting document or a changed receiver identity blocks settlement. Interrupted model requests preserve unknown usage. The operator can authorize another attempt with `retry-model ID REV` and then drive the run.

`engine/runs.sqlite` holds the execution checkpoint. `engine/inbox.sqlite` holds the receiver identity, received bytes and receipts. The local OS account owns both stores. A destination is a label in that inbox. A receipt confirms placement of the approved document at that destination. Human readership and delivery through an external channel require separate evidence.

## Standalone general tool tasks

The local account can run an assignment with a user-owned model profile, a private per-task workspace, optional configured file writes and the tools in its `mcp.json`. Runs and operations live in `JEEVES_HOME/engine/general/state.db`. The workbench uses its own task store and approval cards. In the workbench, submit the assignment from the main chat, open Work, check the tool arguments and choose Allow once. After a crash, inspect the receiver before recording the result against the stopped operation. Confirmed absence permits a fresh approval. Confirmed receipt lets the same run report the delivery. Repeat the browser and restart checks with `just smoke-general-handoff`. For a real DeepSeek profile run `just smoke-general-handoff --live` with `DEEPSEEK_API_KEY` supplied to the test process. The test uses a disposable account and a controlled inbox.

For an evidence-only assignment, supply `evidenceReads` on workbench `task/create`, or add `--evidence-reads '{"register_approved":[{"page":"inventory"}]}'` to standalone `general start`. Each entry must match a configured read tool and its complete arguments. An empty object permits zero tool reads. Machine acceptance in this mode uses recorded tool outcomes or confirmed receipts. To revise a running assignment, send a follow-up to that task in the workbench or run `jeeves engine general revise TASK RUN MESSAGE_ID "Updated instruction"`. Read the Run ID from `general status TASK`. Reuse the message ID when retrying the same revision.

For a local MCP evidence source, configure an absolute `command`, an explicit `env` object (use `{}` for an empty environment) and an absolute `evidence_entrypoint` in the server entry in `mcp.json`. The entrypoint must be the command itself or the script passed as its first argument. To allow a future release on this assignment, set `evidence_releases` before creating the task. Its keys are exact MCP server versions and its values are the lowercase SHA-256 digests of those entrypoint files. Retain the trusted version and digest in the current configuration during the upgrade. The configured route, launcher, read tool contract, resource and approved arguments must still match. The measurement covers the entrypoint and launcher. The operator is responsible for the connector's dependencies and the meaning of its declared resource.

A task in `needs_attention` shows the reason its evidence grant could not be verified. Restore the original trusted configuration and connector, check the source, then resume from the workbench or with `jeeves engine general resume TASK`. If the original proof is missing, create a new assignment with explicit grants. An old task is never authorized from the replacement connector alone.

To register a research procedure, install a JSON file at `$JEEVES_HOME/capability-packs/<id>.json`. Use letters, digits, underscores or hyphens for the ID. The file selects an `active` version from its `releases`. Each release supplies model-facing `rules` and a map of named `sources`, each with a configured read `tool` and exact `arguments`. The [textile exhibit example](../capability-packs/textile-light.json) maps the case logger and an accession card. Its lux thresholds are illustrative collection policy.

Select the pack with `capabilityPack` on workbench `task/create` or with `--capability-pack ID` on standalone `general start`. Grant each mapped call through `evidenceReads` or `--evidence-reads`. Extra grants stay outside the pack's tool view. To upgrade, install the new declaration and change `active`, retaining each release still approved for existing assignments. Removing a release withdraws it. Recovery checks the original release digest, rules, mappings and source bindings. Before delivery the Engine verifies that the original release remains registered and each mapped read has a successful result on this Run. A missing read or unverifiable original release leaves the task open for review.

The bundled `public-research` registration accepts public page grants from the owner. To customize it, copy the [shipped registration](../runtime/crates/jeeves-research-pack/public-research.json) to the pack directory. Keep `sources` empty. A release can set `maxQuoteChars` between 4 and 1000 (default 1000). The limit applies to new and restored citations. Durable tasks retain the original questions, grants, tool identities and release digest. Before delivery the adapter rebuilds the report from complete page receipts and checks the quotations against the saved bodies. An older research task without the original grant stays available for inspection and requires a fresh assignment. [Research commands](guide.md#13-public-research)

```sh
jeeves engine general start note-01 PROFILE 'Use the configured delivery tool to send one stock notice to the test inbox'
jeeves engine general drive note-01
jeeves engine general status note-01
```

When `drive` displays an approval, inspect the tool, destination and arguments. Enter one line containing `{"requestId":"DISPLAYED_ID","approved":true}`, or use `false` to decline. Starting the same assignment under the same ID returns the existing task. If the process exits during a call, run `drive` again. A task in `needs_attention` with an `intent` requires independent evidence from the receiver. For a confirmed delivery, submit the command below, then run `drive` to finish the report. Use `not_executed` only when the receiver establishes absence. A subsequent send requires fresh approval. Leave the task paused while the evidence is inconclusive.

```sh
jeeves engine general reconcile note-01 OPERATION CHECKPOINT_DIGEST reconciled_success 'Message ID and content found at the receiver'
```

At admission, use `--acceptance` for machine checks and `--goal-condition` for a human condition evaluated by the goal judge. This example requires the number 37 at `/count`. New tasks use the configured `goalMaxRounds` (default five). The standalone command can verify workspace files. Command-based checks require a host with an authorized command runner.

```sh
jeeves engine general start inventory-01 PROFILE 'Copy the count from inventory-source.json into inventory.json' --acceptance '[{"kind":"jsonEquals","path":"inventory.json","pointer":"/count","expectedJson":"37"}]'
```

Run `just smoke-general-rounds` to repeat correction and recovery on both hosts. Add `--live` with `DEEPSEEK_API_KEY` for a real model. Use `--output DIRECTORY` to retain the SQLite receipts and workspace artifacts.

These standalone commands declare an input, pause the task, record evidence and resume. Each command starts a fresh process. The workbench exposes the same controls through its task interface.

```sh
jeeves-engine-local general start inventory my-profile "Report the reviewed count" --wait-input '{"source":"reviewer","eventKey":"inventory","description":"Reviewed count"}'
jeeves-engine-local general drive inventory
jeeves-engine-local general pause inventory
jeeves-engine-local general signal inventory reviewer inventory count-001 '{"count":37}'
jeeves-engine-local general resume inventory
jeeves-engine-local general rerun inventory follow-up-1
jeeves-engine-local general drive inventory
jeeves-engine-local general status inventory
```

Replaying an event from the same source requires identical content. If the expected input is still missing when you resume, the original Run keeps waiting. The workbench checks again automatically. On the standalone host, call `drive` after the input arrives. A new request key reruns the original assignment on the completed task. `runReceipts` lists receipts by Run. Use `just smoke-general-waits --output DIRECTORY` to retain the databases from the restart and transaction fault tests.

## Workbench document delivery

Choose the automatic workspace in the main chat and attach one UTF-8 text file (`.txt` or `.md`, up to 64 KiB). Name one Markdown or JSON output and specify that the upload supplies the source. Both formats support existence and literal-text checks. JSON results must parse, and a JSON Pointer can require a typed value. Confirming a drafted completion condition changes the review request. Read that condition alongside the complete file before approving. This path uses a configured user-owned model profile and a session with file writes enabled. Open the task in **Work**, review the filename and complete body, then choose **Allow once** or **Deny**. After delivery, preview or download the file in that task. Tasks requiring additional sources, other actions or a selected project directory use their respective task routes.

The workbench commits the conversation handoff, execution identity and initial Engine checkpoint together in `state.db`. After the receiver commits the approved bytes, the workbench verifies the workspace file and records the task completion and main-chat receipt. After interruption, confirmed absence at the receiver reopens the same text for fresh review. An existing receipt restores the file and completion. An interrupted model request requires an explicit **Resume** before another attempt.

## Terminal conversation

```bash
cargo build
JEEVES_PROVIDER=deepseek DEEPSEEK_API_KEY=… ./target/debug/jeeves
```

The terminal opens the Runtime’s main conversation. `/memory [term]` queries memory, and `/quit` exits. `Ctrl-C` in the terminal
exits the process — the dashboard uses `turn/interrupt` to cancel a turn.

Explicit memory and session reads report storage errors. If one memory index is available, the terminal still prints its results.

## Web dashboard

Sign in or register at the deployment's HTTPS address. The home page takes an existing session straight to its workbench. Use the main chat, follow assignments in **Work** and review delivered files under the same account. You can draft a message while the workspace starts.

### Putting it on a server (self-hosting)

Follow the [cloud deployment guide](../control-plane/README.md) to install the Go gateway, Go control plane and Rust Runtime. Publish the gateway alone through HTTPS.

For a single computer, run `just local-up` from the checkout. It starts a loopback gateway with its own account database and Runtime directory and opens the owner setup page. Keep the same data directory when restarting and return to the address printed by the command. [Personal deployment settings](../gateway/README.md#personal-deployment)

## MCP servers

Write `<home>/mcp.json` (stdio or HTTP servers); their tools merge into the
tool registry. For `"oauth": true` remote servers run `jeeves mcp login <name>`
first; expired tokens auto-refresh, and without a refresh_token rerun login.

The dashboard's **Settings → MCP connectors** tab is the graphical door to the same file:
add / replace / delete a connector, with the transport and credential rules
enforced the same way (`url` **xor** `command`; `auth_env` is a variable
name, never a key). Changes take effect on the next start. Set
`JEEVES_MCP_CONFIG` for machine-wide servers — those rows show up greyed out
under a "Built in" tag and every dashboard write refuses them.

Known operational limits (no log rotation, and more) are listed in
[limitations.md](limitations.md).

### Serving Jeeves's memory to other agents

The reverse direction also exists: `jeeves mcp serve` makes Jeeves itself an MCP
server over stdio, exposing five memory tools (`memory_search`,
`memory_remember`, `memory_forget`, `memory_list`, `memory_episodes`) so
other agents on this machine read and write the same facts. Only memory is
exposed — nothing that makes Jeeves act on someone else's behalf.

```json
{"mcpServers": {"jeeves-memory": {
  "command": "jeeves",
  "args": ["mcp", "serve"],
  "env": {"JEEVES_HOME": "/Users/you/.jeeves"}
}}}
```

Point any MCP client (Claude Code, codex, …) at that stanza and it shares
Jeeves's long-term memory. The server opens the same `state.db` through the same
`open()` (WAL + busy_timeout, so multiple processes coexist); facts written
by other agents are labelled `source: mcp` so the origin stays visible.

## Recurring work upgrades

The shared clock records the original due minute for a purpose-only declaration. Its wake carries the reviewed purpose. Executing tools or delivering content requires an approved action. An older digest uses its reviewed sources, time zone and main-chat destination.

Fixed-text reminders support a specific time, a delay after activation, a fixed interval and cron. For main-chat or private draft delivery, the activated plan authorizes one Engine operation per due time. The occurrence report includes the receiver receipt. For main chat, the worker checks the stored message ID, session, source and exact text on recovery. A missing or edited message puts that occurrence into **review**. Repeated ticks for the same due time share that record. The next due time gets a new receipt. After a pause, revision or expiry, restart may settle an existing receipt only.

For actions that read sources or produce a draft, the worker saves the complete output and read count before delivery. After that commit, recovery delivers the saved bytes even if a source has changed. An interrupted action with no committed result stays in review.

For scheduled text reminders with live Feishu delivery, approve the account, recipient and exact text for each occurrence in Work. Approval of one occurrence never authorizes the next. Restart before the message POST has been reserved can ask for approval again. After reservation the worker may only read back a known message ID. A matching ID and text (and chat ID for a chat target) confirm delivery. If the response was lost or read-back fails, the report shows **review** and the original active plan revision is paused. Compare the report body and recipient with the Feishu conversation, using the message ID when available. Resume the duty for future occurrences after checking. The held occurrence remains in its history and will never send again.

For a scheduled Feishu research report the worker verifies each named URL, snapshot digest, quotation and collection date in the saved research workspace. The configured model receives those excerpts and the reporting goal. Its draft and the evidence appendix form the approval preview. A restart reopens that exact report even if the source files have changed. A model request without a saved draft pauses the duty for review. Check the occurrence and model usage before resuming future dates. Each occurrence uses at most one model request and caps output at 2,048 tokens. Existing contracts without a token limit use a 16,384-token allowance; smaller configured limits also constrain the input.

A saved briefing enabled through the prior launch environment appears in Work with its run history. Review the desired sources, time and destination in chat. [Recurring work](design/main-entry.md#6-recurring-work)

## Driving it from a script

There is no client library to install: `jeeves app-server` speaks JSON-RPC over
stdio, one JSON object per line, so any language can drive it in a few lines.

```python
import json, subprocess

proc = subprocess.Popen(["jeeves", "app-server"], stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE, text=True, bufsize=1)
proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "turn/start",
                             "params": {"message": "hi", "stream": True}}) + "\n")
proc.stdin.flush()
for line in proc.stdout:               # notifications and the response share the stream
    print(json.loads(line))
```

Environment variables are decided by the embedding process (the subprocess
inherits them); `JEEVES_BIN` can point at the binary.

## Packaging

Build the private Rust Runtime image from the checkout with `docker build -t jeeves .`. Mount tenant state at `/home/jeeves/.jeeves` and keep the health endpoint and authenticated API on the private network. The image includes `bubblewrap`, CA certificates and the optional Feishu channel adapter. Build the gateway and control plane images as described in the [deployment guide](../control-plane/README.md#build-and-install).

Ctrl-C and SIGTERM close SSE and let active turns drain for up to 25 seconds. Unfinished work remains recoverable. An engine subprocess crash stops the Runtime. `just smoke-lifecycle` exercises both signals, duplicate data directory rejection and engine crashes.

### CLI releases

Set the Rust workspace version in `Cargo.toml` and add `.github/release-notes/v<version>.md`. Run `just check` and `just release-package` on the release commit. The [release workflow](../.github/workflows/release.yml) can be dispatched on a branch to build and verify all four CLI archives. Push the matching `v<version>` tag to publish the macOS and Linux archives for arm64 and x86-64 with their `SHA256SUMS`. Follow the hosted deployment and Mac build instructions for those artifacts.

## Keeping it running

`jeeves service` writes a supervisor unit so the Runtime (`jeeves runtime`) survives closing every client and a reboot. The supervisor is the operating system's own; Jeeves adds none.

```bash
jeeves service print            # show the unit that would be written
jeeves service install          # write it; nothing is started
jeeves service install --start  # write it and load it (starts now and at every login)
jeeves service status           # unit installed? is the port answering?
jeeves service uninstall        # unload and remove the unit; state in JEEVES_HOME is untouched
```

* macOS: `~/Library/LaunchAgents/ai.jeeves.runtime.plist`, restarted after a failure with a 10 s back-off.
* Linux: `~/.config/systemd/user/jeeves.service` (`Restart=on-failure`, 5 s). To start at boot without a login, run `loginctl enable-linger $USER` once.
* Windows has no template (the Runtime does not boot there).


The unit pins `JEEVES_HOME` and `JEEVES_PORT` and logs to `<home>/jeeves.log`. Before starting it, create an owner-only `runtime-token` file in that directory using the same private credential as the Go gateway's `GW_RUNTIME_TOKEN`. Kubernetes supervises the hosted containers.

## Mac desktop app

The hosted Mac app connects a device to the cloud account. Build it with `just desktop-device-build https://jeeves.example.com` using the installation's public origin. Open the app, choose **Connect**, and approve the pairing in the browser. Jeeves requests window access on the Mac when a task needs it. Manage access in the account's device list. Open the workspace in a browser or the iOS PWA to talk to the assistant and follow the task.

The following commands apply to the source checkout's Runtime development app.

The Mac development app opens the Go gateway. The default for `just local-up` is `http://127.0.0.1:8743`. Developers can set `JEEVES_WEB_GATEWAY_URL`. `just desktop-build` bundles the Runtime and `just desktop-build-browser` adds the optional task browser.

For everyday use and joint testing, run `just desktop-open` or double-click the checkout’s `desktop/src-tauri/target/release/bundle/macos/Jeeves.app` in Finder. Both open the same application bundle. If it is already running, macOS brings its window forward with the current Runtime, login and conversation. The command builds the bundle if it is missing. Use `just desktop-build` when you need to rebuild it after a code change.

Closing the development app's window hides it. The Runtime keeps running scheduled work, and clicking the Dock icon brings the window back. Press ⌥Space in any app to bring Jeeves forward with the cursor in the message box; press it again to hide Jeeves and return to the previous app. If another app already owns ⌥Space, Jeeves starts without the shortcut. The Dock icon shows how many items wait for your decision, and the browser tab title does the same as `(N) Jeeves`. When that count rises while Jeeves is not the focused window, the app posts a Mac notification in the system language; macOS asks once whether to allow it. Inside the app, ⌘1 opens Chat, ⌘2 opens Work, ⌘L jumps to the message box and ⌘, opens Settings (browsers keep ⌘1, ⌘2 and ⌘L for their own tabs and address bar). Quit with ⌘Q. The app reopens at the last window size and position, saved in `window-frame` under the app's config directory. It is centered instead when that frame no longer fits on a connected display.

Before a joint test, run `just desktop-status` to record the existing app and Runtime PIDs, listener, and state and trace paths. The checkout revision describes the source tree. The running app may come from an earlier build. Use the same window and account, then leave the tested task or error open for handoff. For a reproduction, record the steps, local time and, when available, task ID or turn ID. Look up that turn under the reported trace directory. The app records Runtime diagnostics in `<home>/jeeves.log`. Automated smoke runs use fixtures and report their results separately.

For a shared Mac and Web development workspace, put the Go gateway's loopback origin on one line in `<home>/desktop-gateway`, for example `https://localhost:8743`. Start that gateway with `GW_RUNTIME_HOME` set to the same absolute `JEEVES_HOME`. Give the gateway and Runtime the same private credential using `GW_RUNTIME_TOKEN` and the owner-only `<home>/runtime-token` file. The App starts the Runtime on an OS-assigned port, and the gateway discovers it after every restart. The browser and App use the same origin. A Finder launch of the checkout bundle can reuse its `.jeeves` directory. Installed copies default to `~/.jeeves`.

If the app reports that it cannot connect to the local gateway, start the gateway configured for that account, then quit and reopen Jeeves. The private Runtime can be up while the gateway is down.

Run `just dashboard-build` and reload the gateway page to see frontend changes. Runtime changes take effect after replacing the binary and restarting it.

The app opens in Chat. Open a receipt or Work to read a delivery and request a revision. Open **Task browser** in the selected work item to start a browser and choose its permitted sites. [Chat, work and delivery](design/main-entry.md)

Mac window control uses Accessibility by default. **Capture selected window** opens the macOS Screen Recording permission request when permission is missing. For a dialog whose controls macOS Accessibility cannot read, install the signed [Cua Driver](https://cua.ai/docs/cua-driver) in `/Applications`, then choose **Choose a window by image** when authorizing the application and select the dialog by title. The driver uses Jeeves' Accessibility and Screen Recording grants. Image mode lets Jeeves click visible text in that exact window. When a window is on another desktop Space, Jeeves brings its app forward and recaptures the selected window. Floating dialogs use foreground clicks. If the image changes before a click, Jeeves asks for a fresh observation. If a click closes the dialog and the result is uncertain, verify the outcome in the application before trying again. To test the image mode against a disposable window, run `just smoke-mac-window --cua`.

To repeat the native acceptance on a Mac, run `just smoke-mac-cockpit` from the repository. It builds Jeeves.app, opens its own foreground window, and drives the chat and Cowork with an isolated Runtime and simulated model and publication service. It quits and reopens the app on the same temporary data to check task identity, conversation history and a single completion. Accessibility must already be enabled for the runner. When Screen Recording is already available, the test saves screenshots of the Jeeves window alongside its JSON report under `target/acceptance/mac-cockpit/<run>/`.

## Scheduled jobs

The resident Runtime (`jeeves app-server`, `jeeves runtime`) fires scheduled jobs on a five-field
cron (`*`, `*/step`, `a-b`, `a,b`); there is no separate scheduler process. Two ways to declare one:

* a skill whose frontmatter carries a schedule:

  ```markdown
  ---
  name: weekly-review
  description: summarize the week and draft the Monday brief
  schedule: 0 8 * * 1
  ---
  ```

* a stored job, made from **Work → Long-term** or by asking Jeeves (`schedule_job`). Jobs live in
  `state.db`. An old `<home>/schedules.json` is imported once at startup and renamed to
  `schedules.json.migrated`.

Each generic job runs a full turn in its own session (`schedule:<name>`), so jobs
carry their own history and rolling summary; the answer lands in
`<home>/outbox/schedule-<name>-<stamp>.md` rather than interrupting chat. One
firing per minute at most, jobs run one at a time, skill edits are picked up
without a restart. Keep the Runtime up with [`jeeves service`](#keeping-it-running); a job missed while it was down is
caught up once on the next start (only the latest missed minute, looking back at most seven days; `catch_up` off drops it).

For a scheduled file, the Runtime freezes the full text before dispatch. The Engine records delivery after reading back matching bytes. A restart can settle an existing file without rewriting it. If someone moves the file before its receipt is recorded, restore the original bytes at the recorded path to reconcile the delivery. The notification waits for that receipt.

Both sources show up in the dashboard under **Work → Long-term**, below the
standing responsibilities: one row per job with its cron, its prompt, the next fire, the
last fire, and where the result goes. Rows that come from a skill are greyed and read-only
— that job *is* the skill, so the way to remove it is to edit `SKILL.md` or delete the
skill. Adding or deleting a stored job changes exactly that row in `state.db` and nothing else:

```
name      morning-news        lowercase letters, digits and hyphens (the schedule key)
cron      0 8 * * 1-5         five fields: minute hour day month weekday
prompt    Give me today's tech news   one sentence — it becomes one turn
delivery  outbox | notify | quiet
catch_up  run once after a miss (default), or drop it
run_at    2026-11-25 15:00    instead of cron: run once at this local minute, then the job is removed
```

A `run_at` job is a reminder, not a pattern: it fires once and its row is deleted. If the
Runtime was down at that minute, it runs once late (with a note saying so) when `catch_up` is on
and the miss is under a week old; otherwise it is reported, written to `schedule-runs.jsonl` as
`missed`, and removed. A time in the past or more than a year away is refused when it is saved.

The panel is an editor for jobs, not a scheduler: the Runtime fires them, and the panel says so at
the bottom of the list — a form that silently needed a running process would be worse than no form.

The panel is not the only door: say it in chat — "every day at eight, give me a tech news brief" — and the model
calls `schedule_job`, which stores the same row through the same validation. It answers
with the next fire time and the reminder that the Runtime has to be up. "Remind me
at three tomorrow" becomes a `run_at` job the same way. Deleting
from chat is `cancel_schedule`; listing is `list_schedules`.

Why a tool and not "let it write a file": a job declaration is Jeeves's own state, not project content,
so it lives in `state.db`, written by the tool that owns it; nothing asks for a working directory.

## Data and backups

Only a few things under `<home>/` are worth backing up: `state.db` (memory
and conversation, the source of truth), `SOUL.md` (persona), `skills/`
(procedural memory), `mcp-auth/` (OAuth tokens, 0600). `traces/`
and `outbox/` are regenerable derivatives.

`jeeves home export <dir>` copies the source database at its current schema and includes regular files such as project lockfiles. The version 2 manifest records each included file’s SHA-256. Exports exclude Runtime locks, symlinks, `secrets.json`, `mcp-auth/` and `connector-auth/`. Keep credential backups separate. A live export gives a consistent SQLite snapshot. Stop writers for a cutover so workspace files and other stores correspond to the same point in time.

`jeeves home import <dir>` restores into an empty `JEEVES_HOME`. It checks the file inventory before migrating, checks SQLite integrity and foreign keys, seals the WAL, then publishes the staged directory. Older format 1 bundles retain schema verification. Sign in again after moving. Rehearse two offline imports, rejection of a damaged bundle and recovery of the pre-upgrade database with `python3 scripts/smoke-storage-cutover.py --home <source-home>`. External worktrees and device credentials need their own preservation procedure.

## Schema changes: expand, migrate, contract

Every change to `state.db` follows three steps, so a downgrade never breaks work in flight:

1. **Expand.** Add only nullable columns or new tables. Old and new binaries both run on the result. Never rename a column in place.
2. **Migrate.** Backfill in code, and make the backfill safe to run twice.
3. **Contract.** Drop the old structure at least one release after nothing reads it.

For the pre-release cutover the Runtime verifies the complete incremental v24 or v25 migration history, archives it and applies the current baseline and its successors. A matching version number with an unrecognized checksum is refused. Before upgrading an existing store, SQLite creates a consistent `state.db.pre-<target-version>` snapshot once. Adopting v24 also archives existing session origins.

From the checkout run `cargo build -p jeeves-cli` and `python3 scripts/smoke-storage-cutover.py <old-state.db> <gateway-accounts.sqlite>`. The rehearsal takes read-only snapshots, imports and re-exports a temporary Runtime, compares original columns across work, artifacts, receipts and usage, and checks the separate gateway account records. Rehearse on copies before upgrading a running installation.

## Troubleshooting

| Symptom | Action |
|---|---|
| `PROVIDER_ERROR (-32000)` missing key | add the key with `/model add` (or export the variable the profile names) and restart the process |
| 401 / 403 | key expired or region unreachable; replace it with `/model add <name> <provider> --key new` |
| MCP tools disappeared | read the stderr warning: unreachable / not signed in (`jeeves mcp login`) / broken mcp.json |
| `[tools used: …]` in a reply | expected folding marker; tool activity is in history |
| "why did it answer that" | open `traces/<date>.jsonl` at that turnId |
| Private Runtime port 7777 taken | A standalone Runtime tries the next port and logs its listener. The Mac development and personal launchers ask the OS for a free port. |

## Compacting and looking at memory

* `/compact [focus]` in the REPL — or **Compact now** in the dashboard's memory center — folds
  the older turns into the rolling summary **now**, keeping the newest two in the prompt. The
  focus is one extra sentence in the summarizer's material ("keep the migration plan in
  mind"), not a different prompt: summaries have to stay comparable turn to turn.
* The memory center has three read-only views. **Ledger**: one row per turn,
  open it for that turn's entry stream; `Folded` marks a backfilled turn whose tool output only
  exists as a summary. **Library**: catalog on top, one page below, and the `ledger:…` chips
  walk back to the rows the page was distilled from. **Context**: the six-section band
  (soul / memory / skills / tools / history / summary) with used, budget and a notice at
  `JEEVES_CONTEXT_WARN_RATIO`.
* The band measures what **grows with the session**. Four things ride in every prompt
  uncounted: the clock, the todo board, the capability note (the two or three lines that
  appear when `JEEVES_EXEC` / `JEEVES_WRITE` are off), and the project-conventions section read
  from `AGENTS.md` / `AGENTS.override.md` / `CLAUDE.md` between your working directory and
  the enclosing `.git`. The first three are a few dozen tokens; the conventions are capped
  at 32 KB — so in a repository with a fat `AGENTS.md` the band *understates* the prompt by
  that file. That is the trade: the band answers "what grows within a session", and a file
  that is constant per directory does not grow.
* The Runtime compacts active model requests against the context window. Configure a token budget to limit spend for one turn.
  [Runtime configuration](configuration.md#behavior-knobs)
* `jeeves memory rebuild` folds hand edits of the library pages under `<home>/memory` back into the
  facts and regenerates the library; `jeeves memory backfill` rebuilds ledger rows from old chat history.

## Crash recovery has an age limit

A task saves its selected model profile, endpoint fingerprint and eligible backup routes before planning. On restart it uses the original profile even if another is active. A changed or missing route puts the task in review. Restore that profile and then resume. A task imported with an unfinished model round and no route record asks for explicit continuation before using the current route.

A checkpoint left `open` means the last process died mid-turn. At startup Jeeves resumes it —
the human asked for that work, and continuing is not the model assigning itself anything.
`JEEVES_RESUME_MAX_AGE` (minutes, default `60`, at most `10080`) bounds how old the row may be;
`0` turns the limit off. Checkpoints of an open task with a budget that still has room are exempt and resume at any age. Turns the human interrupted and turns that failed inside their process
are marked `abandoned` and not resumed either.

Why an hour and not "forever": a checkpoint is crash recovery, so its real span is seconds
to minutes. Resuming a two-day-old turn is not the same turn continued — "give me today's
tech news", answered two days later, answers a question nobody is asking, and it spends a
real model call plus a real fetch to do it. The stale row is marked `abandoned` and the
startup log says so:

```
(jeeves) reconcile: turn t… stopped before 2 days (limit 1 hour), not resuming on its own — to carry on, say that sentence again
```

The ledger keeps the row either way: `abandoned` is a status, not a deletion.

## Task workers and leases

`JEEVES_TASK_WORKERS` (1–8, default 1) sets how many human-started tasks run at once; with 1 the behaviour is unchanged. Each running task holds a lease that its worker renews every 10 s and that lapses after 30 s. A lapsed lease is swept exactly once: the task resumes from its open checkpoint, or, with no checkpoint, goes to `needs_attention`. Either way there is a `lease_expired` task event and a stderr line. A restart clears all leases, and the existing startup recovery decides what resumes.

Recovery of a task after a restart still waits on worker slot 0, so with several workers it is serialised there.

## Schedule recovery and delivery

A generic cron job keeps its original scheduled minute across catch-up and restart. Admission commits its wake, Task, Run, checkpoint and any matching one-shot removal together. A signed event commits its cursor, identity and each authorized assignment together. Delivering the same signed event again returns a duplicate receipt. Reusing its identity with different content or a different cursor is rejected.

The Engine can replace an expired worker before execution starts. After dispatch it recovers a stored result. If the worker disappeared before recording the outcome, the occurrence goes to review and further execution stops. For cron, review the effects and stop the Runtime before using the acknowledgement command to release the held minute. Other jobs continue.

```sh
jeeves schedule history morning-news
jeeves schedule history expense-inbox
jeeves schedule history expense-alert
jeeves schedule acknowledge morning-news
```

The history command works while the Runtime is open. Use the cron name for per-minute outcomes, the signed source name for event IDs and duplicate counts, and the responsibility ID for each action's result or skip reason. The scheduler considers up to seven days of missed minutes and can catch up the latest eligible one. It records minutes skipped by catch-up policy or a preceding claim. Historical event receipts created before disposition tracking show their original identity with limited detail.

For file delivery the Engine verifies the existing file against stored content after restart. Conflicting file contents require review. With cron delivery set to `notify`, a produced report goes to the outbox first. The Runtime then reserves one request to the original configured webhook. A missing response or interrupted dispatch remains visible in history for receiver-side verification. Ordinary task notifications and previously queued webhook notices retain their existing retry policy.

## Browser hold across a restart

The task browser is a child process and ends with the Runtime. A human takeover that was open at that moment is kept as a hold (`browser_holds`): the browser session is marked `needsAttention` with a message naming the site (origin only, never the page URL), crash recovery refuses to resume the task behind your back, and a stderr line and a task notice say so. The hold survives further restarts. It ends only when you open a fresh browser for the task: Jeeves launches it, takes a new observation and then clears the hold; the old page state is never trusted. Only `human` control counts as a hold; an agent-controlled or policy-paused browser is simply ended as before.

## Waiting for task input

Before **Start task**, choose **Waiting for input** and describe the required data, optionally setting its latest arrival time. **Provide input** stores the data; receiving it does not itself satisfy acceptance. The task keeps its draft while waiting and resumes when the input arrives. You can keep chatting in the originating conversation. **Pause** stops automatic wake-up; data remains stored and **Resume** explicitly authorizes continuation. A resume request may wait up to ten seconds for the previous execution to stop; a refusal leaves the pause intact.

SDK hosts use the authenticated `task/wait` and `task/signal` methods described in the [protocol](protocol.md#durable-external-input). Keep the same event ID and data when retrying a signal. An input deadline applies to arrival; accepted input remains usable after it. Restart the runtime normally to recover a committed event and draft. Unknown tool effects still require reconciliation before resuming.

## Reviewing unknown operations

For a paused task or one needing attention, choose **Review operations**. Check the actual external service or file, select the observed outcome and record supporting evidence or an external receipt. A transport error alone does not prove that nothing happened. The form retains evidence when the server refuses a save. Recording the result keeps the task stopped; use **Resume** separately after every unresolved operation is settled.

SDK hosts can inspect and reconcile through the [operation protocol](protocol.md#operation-journal-and-human-reconciliation). Re-read the checkpoint digest after another operation is reconciled. Do not use reconciliation to manufacture a successful `toolsOk` measurement or provider idempotency guarantee.

## Running Jeeves for many users

Web and iOS PWA users sign in at the public HTTPS origin. The Mac device app pairs with the same account. Deploy the [Go unified gateway](../gateway/README.md), the private [Go control plane](../control-plane/README.md), and a Rust Runtime image for tenant Pods. Keep the control plane, PostgreSQL and Runtime endpoints private.

For a personal source installation, run `just local-up` and create the owner in the browser on that machine. It runs the gateway and one Runtime on loopback.
