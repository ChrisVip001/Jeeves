# Run Jeeves locally

**English** · [简体中文](local-execution.zh.md) · [Docs](README.md) · [Security](../SECURITY.md)

Use the desktop app or a browser to review changes alongside the conversation. Choose the terminal UI for keyboard control, `-p` for a script, or `acp` for an editor. With the same `JEEVES_HOME`, these clients share Jeeves’s saved sessions and settings.

> [!WARNING]
> Native mode runs `/bin/bash -c` with your account's permissions. Commands can access the network and edit files outside the selected directory. The host can hold a group of commands for approval before any member runs. macOS can also restrict session commands. Run untrusted projects in a VM or container. The provider receives requests, relevant history, attachments and command output.

## First run

### Desktop

1. Open **Jeeves**. Under **Work in**, select a disposable working folder for your first task. If you are starting from a checkout, follow [Build the desktop app](#build-the-desktop-app).
2. Choose a service on the welcome screen or go to **Settings → Models → Add connection**. Complete [sign-in](#choose-a-connection) and check the connection shown under **New conversations use**.
3. Ask Jeeves to “Create a file named `hello.txt` containing `Hello, Jeeves`. Read it back and report the contents.” This uses the selected provider and may incur charges.
4. Expand the command details and inspect **Changes**. Open the file independently to confirm what was written. If you want to discard the edit, preview **Undo** and check the paths first.

On a Mac, use a ChatGPT login or Responses connection with GPT-6.1 Terra access, or a DeepSeek connection. On a Responses connection the bar uses Terra independently of your chat model; on a DeepSeek connection it uses the selected DeepSeek model. Your chat draft stays in place. Select [Work on my computer](desktop-control.md) at the bottom of the sidebar or press **⌘⇧Space**. Type or select the microphone in the top bar. Approve the first request for this session. You can ask where to make a change, then ask Jeeves to do it. To work in another app, choose **后台操作** and verify the target before approving, wait for the binding and use **−** to collapse the bar. Interact with the target or press Esc to take over.

### Build the CLI and open the browser

Use macOS or Linux with Rust 1.100 or newer, Cargo, Bash and Git. The first build may download dependencies. Run these commands at the repository root. The `PATH` change lasts for this shell.

```sh
cargo build --locked --release -p jeeves-cli --bin jeeves
export PATH="$PWD/target/release:$PATH"
jeeves --version
jeeves doctor
```

For a first trial, use a new folder and a separate data directory. The browser opens the local app. Check **Work in** before sending anything.

```sh
trial=$(mktemp -d)
mkdir "$trial/project"
cd "$trial/project"
JEEVES_HOME="$trial/data" jeeves web
```

Stop this foreground server with Ctrl+C. Keep the trial directory private if you signed in. To revisit that profile from this shell, use the same `JEEVES_HOME="$trial/data"` prefix. With no override, Jeeves uses `~/.jeeves`. Changing the data directory separates profiles but leaves the shell’s permissions unchanged.

### Build the desktop app

From the repository root, with Node.js 22 and npm in addition to the CLI prerequisites, run the following in a graphical session.

```sh
npm --prefix clients/desktop ci
npm --prefix clients/desktop run app
```

On macOS, `run app` and `run app:mac` update the same Dock app with one Apple Development certificate. The first build honors the path in `output/desktop-dev-app.path` and otherwise uses `output/desktop-dev/Jeeves.app`. The first successful install saves the path and public certificate fingerprint in `output/desktop-dev-app.json`. Keep that file and the bundle. Existing session and workspace settings stay in place.

If Keychain has multiple development identities, run `security find-identity -v -p codesigning`. For the first install, copy the 40-character fingerprint from one Apple Development line. Omit the variable if there is only one identity.

```sh
JEEVES_MAC_IDENTITY="<development certificate fingerprint>" npm --prefix clients/desktop run app:mac
```

For later updates, finish active work, close terminals and the desktop control panel, then run `npm --prefix clients/desktop run app:mac`. The script signs and verifies the app, bundled service and capture helper in a temporary directory. It checks that old and new identities match in both directions before swapping in the update. An unavailable identity, changed target or failed signature check leaves the installed app intact. When migrating from ad hoc signing, grant access again and [verify screen recording](desktop-control.md#build-and-verify).

On Linux, `run app` launches Electron from source. To test the source shell explicitly on a Mac, use `npm --prefix clients/desktop run app:source`. For a standalone packaging check, use `npm --prefix clients/desktop run check:mac`. [CI](../.github/workflows/ci.yml) also builds a temporary `Jeeves Validation.app` with the identifier `com.jeeves.validation` and removes it after checking. Development signing is local and includes no publishing or notarization.

After an upgrade the app reuses the Jeeves window and preference directory. If a previous local service is still running, let active tasks finish and select **File → Restart Local Service**. The default build includes [follow-ups](products.md).

## Choose a connection

### Browser and desktop

Keep the Jeeves window open during sign-in. Check the account, workspace and requested permissions on the provider’s page.

| Connection | What to do |
| --- | --- |
| ChatGPT | Select **Sign in with ChatGPT → Open sign-in page**. Complete the browser flow on the machine running Jeeves so the callback reaches the local service. |
| GitHub Copilot | Choose **Sign in with GitHub** and enter the displayed code on GitHub’s device page. A GitHub account also needs Copilot access. Cancel an expired flow before requesting a new code. |
| Vertex AI | Set up [Google Application Default Credentials](https://cloud.google.com/docs/authentication/set-up-adc-local-dev-environment) locally, enter the project ID if needed and choose **Verify Google credentials**. Jeeves reads the local ADC file. |
| API key | Choose the matching service and model. Verify the destination before saving the key, especially for a custom endpoint. |

Jeeves refreshes ChatGPT credentials when they approach expiry. If refresh fails, open **Settings → Models** and choose **Reauthorize ChatGPT** on the existing connection. Your conversations and drafts stay in place.

**Signed in** describes one connection. **Default** selects the connection for new conversations. When adding a connection, check **Use for new conversations**. For a saved connection, select **Make default** and start a new conversation. Existing sessions keep their own settings.

For example, if ChatGPT shows **Signed in** while OpenAI shows **Needs an API key**, you have two separate connections. Pick ChatGPT as the default to use that sign-in. For API connections the **Local model catalog** includes built-in and cached entries; DeepSeek connections also refresh from `GET https://api.deepseek.com/models` when checked or when the model picker opens.

Click the model name beside the message box. The picker stays open with the selected model focused. Adjust the reasoning effort below it or choose another model. Changes are saved immediately. Click outside the picker or press `Esc` to close it.

For an API connection, run `jeeves models --sync` to fetch its catalog. Each endpoint has a separate cache. The picker follows the service’s reasoning level order and wraps long labels. If the API omits the levels field, Jeeves uses the [bundled defaults](../jeeves/src/workbench/catalog.json). An explicit empty list leaves the choice to the service and omits the effort parameter.

### ChatGPT plan models

After sign-in, Jeeves requests the [model catalog for the selected ChatGPT account](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference). The picker shows every model marked for display. Select a model to see its reasoning levels. When switching, Jeeves keeps the current level if supported and otherwise uses the model's reported default or first available level. With no selectable levels it leaves reasoning to the model.

The picker checks for updates when opened with a cache older than 15 minutes. To refresh immediately, open **Settings → Models → ChatGPT → Refresh**, or run `jeeves models --sync` with ChatGPT active. A failed refresh keeps the last successful list for that account. Before the first successful sync, Jeeves uses the built-in list. If renewal fails, reauthorize the original connection. Synchronization sends no chat content and runs no inference. Usage and workspace limits still apply.

### Terminal

Choose one login command. Each successful CLI login sets the service for new sessions.

| Command | Purpose |
| --- | --- |
| `jeeves login chatgpt` | Browser sign-in. Add `--new-account` to keep the previous account in the account pool. |
| `jeeves login copilot` | GitHub device flow. |
| `jeeves login vertex --project PROJECT_ID` | Use the local ADC configuration with this project. |
| `jeeves login deepseek` | Save a key read from standard input. Other presets include `openai`, `anthropic` and `openrouter`. |

**The CLI key prompt echoes input.** Prefer the app’s key field or supply the appropriate environment variable through your secret manager. For API-key connections, a nonempty variable such as `OPENAI_API_KEY`, `DEEPSEEK_API_KEY` or `ANTHROPIC_API_KEY` takes precedence over a saved key of the same name. During login, `--key-env NAME` names the saved key. The value still comes from standard input. Avoid literal secrets in shell history. A connection with a custom `api_base` or a `gateway` never falls back to a provider’s official key variable: name its key variable with `api_key_env` (or `gateway.api_key_env`) before sending requests. Saving a key for such a connection stores it under a dedicated `JEEVES_ENDPOINT_…_API_KEY` variable instead of an official one, so an existing `OPENAI_API_KEY` or similar value is never sent to a third-party endpoint.

- `jeeves status` shows the current profile, model, account and key source. `doctor` checks the installation and Git. Its key check alone cannot establish account access.
- `jeeves models` lists models. `models --sync` asks the configured service for its list. **`jeeves check` sends a real model request** and can cost money.
- Use `--provider`, `--model`, `--api-base`, `--api-key-env` and `--effort low|medium|high` for a session. Overrides supplied on resume also update that session. See the [CLI presets](../clients/cli/src/main.rs) for region, resource, project and deployment options.
- `--unattended` makes a session refuse critical actions with an explicit receipt instead of waiting for a person. Once [Feishu is linked](#reach-you-on-feishu), it waits for your reply there instead. `--max-cost USD` sets a per-session cost limit checked before every transmitted model attempt. Manage persistent user allow rules with `jeeves allow [PREFIX | --remove PREFIX]` and global skill trust with `jeeves skills trust|untrust NAME`.
- The optional `gateway` in advanced settings routes Claude model names to Anthropic Messages, Gemini to Chat Completions and other models to Responses. Check `api_base`, any `anthropic_api_base` override and the key source before enabling it.

## Work on a task

### Browser and desktop

| When | What you can do |
| --- | --- |
| Before sending | Check the folder and model. If a service is missing, closing the chooser keeps your draft. Attach images by dropping them or pasting from the clipboard. |
| During execution | Enter adds guidance at the next model decision. **Next turn** or Cmd/Ctrl+Enter queues a separate request after successful completion. Withdraw pending items before the model reads them. |
| When interrupted | Use **Stop** and inspect the command log and workspace. Unread guidance and unstarted follow-ups return to the draft. **Edit and continue** rewinds the conversation after confirmation. **Resend original** can repeat commands. Both leave existing edits and external effects in place. Reattach any missing images. |
| During review | Open the change counts below the reply to inspect the diff. Exit code 0 only describes the command. Run the relevant tests and check the deliverable before accepting it. Feedback first goes into the draft. |

On a wide screen the sidebar can collapse during a task. Hover at the left edge or pin it. On a narrow screen use the top-left sessions control. Cmd/Ctrl+K searches across conversations. Use the search button in a conversation header to find text in that conversation, including older records. Start a new conversation with Cmd/Ctrl+N in the app or Cmd/Ctrl+Shift+O in the browser.

The workbench provides a terminal, a Git panel and folder-by-folder browsing. Preview Markdown, images, PDF, CSV/TSV and Office files. Office extraction depends on local ZIP tools. HTML previews use a separate loopback origin and a short-lived path grant. Opening an external application or saving a copy uses your account permissions.

### Terminal and scripts

With the CLI on `PATH`, run these commands from the intended project. Each row is independent.

| Command | Result |
| --- | --- |
| `jeeves --cwd .` | Start the full-screen terminal UI in this directory. Use `--help` to see all flags. |
| `jeeves -p "Explain how to run the tests"` | Run one task. The answer goes to stdout and command activity to stderr. |
| `jeeves -p - --json` | Read the task from stdin and emit one JSON event per line. |
| `jeeves -c` | Continue the most recent session in this folder. |
| `jeeves --resume ID --fork` | Copy the selected conversation. Use a unique ID prefix. The copy can still modify the same working files. |
| `jeeves acp` | Serve an editor over stdio using the [ACP adapter](../clients/cli/src/acp.rs). |

In the terminal UI, Enter sends, Alt+Enter inserts a line, Tab completes `@path`, Ctrl+O expands tools, Ctrl+C or Esc stops the turn, and Ctrl+D quits. Use `/help` for commands. Try `/model`, `/provider`, `/effort`, `/sessions`, `/diff [all|PATH]`, `/copy code` or `/export review.md`. The terminal accepts `/attach PATH` or Ctrl+V for clipboard images. Up to eight PNG, JPEG, GIF or WebP images of 20 MiB each can accompany one message.

In Jeeves’s composer or terminal UI, `!command` adds the command and its output to the next model input when the session has model history. `!!command` leaves them out of that input. **Both persist in the transcript and exports.** Type these shortcuts inside Jeeves, not at a system shell prompt.

For automation, check the exit status and the final `result` event. A turn can exit successfully with `completed` or `no_text`. Setup errors can exit before a result event is emitted. On `stream_reset`, discard the provisional output for that provider attempt. Plain text and ACP buffer replies until accepted.

A saved turn can still fail during inference. In that case the final JSON event includes `status: "error"`, the error, this turn’s `evidence` and recorded usage. Request counts include attempts. Only reported tokens contribute to totals. A successful command, a passed check and a delivered answer are separate observations. Use `jeeves evidence ID` to inspect the result without repeating the action.

### Waiting for a decision

**Needs your decision** in the sidebar collects pending sessions and follow-ups. Return to the original conversation to inspect the request, even after restarting the app. Waiting makes no model requests. Responding can resume inference and consume tokens.

- **Questions** accept a suggested option or a free-form answer.
- **Approval** appears only for a critical action: an external or irreversible change, an action outside the workspace, a possible secret upload, or a dynamic script the host cannot classify. It shows the reason, target, directory, shell, numbered commands and timeouts. **Allow once** runs this group. **Allow same category this session** remembers only that category and target for this session; it is kept in memory, cleared on restart or when the directory, shell, configuration or hooks change, and never copied to a fork. It is not offered for dynamic scripts or in every-group mode. **Request changes** skips the group and lets the model revise; the note is optional. **Decline and stop** works offline.
- **Review** accepts a proposal or requests changes. Accepting a proposal grants no permission for a later command group.

The default policy runs ordinary local work directly, including edits, builds, tests, dependency installs, local Git operations, loopback HTTP and GET downloads. The host pauses only for the four critical classes above; scripts can still conceal other effects. Under **Settings → General → Confirm every command group**, turn on confirmation for every group; the change applies to the current conversation and new conversations. Approval cannot expand the isolated shell’s permissions. See [Security](../SECURITY.md).

**Settings → General → Approval allow rules** and `jeeves allow [PREFIX | --remove PREFIX]` maintain the user-level `approval-rules.json` in Jeeves data. A rule stores plain command words only and matches a single simple command whose parsed words start with those words. Deny rules, the hardline floor, every-group mode and dynamic scripts always win over an allow rule. Rules are user configuration, not a sandbox: native commands run as your account and can edit local files. Unattended sessions (`--unattended` or session config `unattended`) refuse critical groups with a receipt instead of pausing. A session cost limit (`--max-cost USD` or session config `max_cost_usd`) is checked before every model attempt, including retries, compaction, suggestions and linked follow-ups; reaching the limit or having unknown/missing cost stops new requests without interrupting a command already running.

In the terminal interface use `/decision` and commands such as `/decide answer CSV`. A pending `jeeves -p ... --json` result includes `waiting_for_user` and a request, with exit code 2. List outstanding sessions with `jeeves decisions` (add `--json` for the structured list) and use `jeeves decide SESSION REQUEST ACTION [TEXT]`. Actions are `answer`, `approve`, `approve_session`, `accept`, `revise` and `decline`. ACP maps the same choices to its permission options and directs questions to the workbench or CLI.

The local owner can list pending requests with `GET /api/decisions`. Submit `{"id":"REQUEST","action":"answer","text":"CSV"}` to `POST /api/sessions/<id>/decision`. A response cannot replace the proposed commands. A `started` response acknowledges submission. Check session events and the final state for validation and execution results.

## Review changes and recover

Jeeves allows a single writer per session and canonical workspace during a turn. It uses private Git repositories under `$JEEVES_HOME/general/snapshots/` for checkpoints. A project can have checkpoints even if it has no `.git` directory. In Git projects snapshots can borrow objects read-only. Git operations that you or the agent explicitly run still affect the repository.

When checkpoints are available, the first model request can run while Jeeves captures the workspace. You may see text before capture finishes. Commands and pre-command hooks wait for success. A failed capture blocks execution. Without Git you can still chat and run commands, but file undo is unavailable.

| Goal | Choose |
| --- | --- |
| Try a different answer without moving files | Branch the conversation or rewind only the conversation. Use a separate worktree if both attempts need independent files. |
| Restore files | Inspect **Changes** and the undo or rewind preview. Web requests carry a plan ID. If files change, review a fresh preview. |
| Preserve your own edits | Non-overlapping edits can merge with `git merge-file`. Overlap or delete/modify conflicts block a normal restore. Inspect both versions before forcing an overwrite. `put-back` can restore the last overwritten snapshot. |
| Investigate an uncertain command | Inspect its transcript, logs and effects before resending, resetting context or opening another session. File rewind cannot reverse network calls or other external effects. |

Git is required for workspace diff and undo. Snapshots skip nested repositories, generated folders such as `node_modules` and `.venv`, some caches and files over 1 MiB. Keep independent backups. In the terminal, `/undo` restores files and `/rewind` rolls back the latest user turn including its workspace snapshot.

The app previews local files only inside the session workspace. Markdown links such as `guide.md#installation` open the file and scroll to the heading; if no heading matches, the preview opens at the top.

### Data and cleanup

The following paths are relative to `$JEEVES_HOME/general/`. Keep this directory private. Stop writers before backing up durable JSON files and keep their sibling `.lock` files together.

| Location | Contents |
| --- | --- |
| `auth.json` | Saved API keys and account credentials, mode `0600`. Keep them out of reports and repositories. |
| `config.json`, `hooks.json` | Defaults, project scripts and lifecycle hooks. |
| `sessions/<id>/` | Kernel state, display transcript, attachments, `outputs/` logs, queued messages, background `jobs/` and pre-compaction `archive/` files. The shell sees the log directory as `$JEEVES_OUTPUTS` and the job directory as `$JEEVES_JOBS`. Back up the entire session directory. |
| `terminals/<id>.log` | Terminal scrollback. The terminal keeps 2 MiB in memory and trims the log after 4 MiB. |
| `web-server.json` | Temporary process registration, including a private launch URL. Never share it or restore it as a running service. |
| `trash/`, `retired-workspaces/` | Recoverable deletions from the UI and retired private workspaces. Workspace cleanup checks registration, live references and Trash. |

List sessions with `jeeves sessions list --all --limit 20`. Export before cleanup with `jeeves sessions export ID -o review.md`, or add `--html` for HTML. Review exported content for secrets. **`jeeves sessions rm ID` permanently deletes the session and skips Trash.** Preview garbage collection with `jeeves gc --days 30 --dry-run`. Removing `--dry-run` can delete old sessions, orphan directories, old trash and stale snapshot repositories.

### Context and usage

Jeeves exposes one model tool, `bash`, for listing, searching, reading, editing and testing. A reply can request several commands. The prompt and tool description note that independent read-only calls can be batched in one reply, where each call runs in a fresh shell and calls run in order. The default timeout is 60 seconds. The [host](../jeeves/src/workbench/env.rs) accepts `timeout_s` from 1 to 86,400 so long tests or builds can request more time, logs output and returns a bounded preview. If the existing Git probe explicitly reports no repository, the tool description records that fact at the start of the turn. Other probe errors stay private. For commands that exit after at least one second, the model receipt includes elapsed time. Raw logs and hook output are unchanged.

The [request view](../engine/kernel/src/context.rs) keeps the entire history while there is room. Under pressure it shortens older successful receipts with available logs to the first and last 800 characters. It first leaves the six most recent tool groups intact. If space is still short, it works forward from the oldest remaining group. The latest group, errors, unbacked previews and call pairs always remain intact. DeepSeek tool requests retain native reasoning state.

Only `command`, `timeout_s`, `background` or a standalone `decision` request are accepted. The model does not request approval; the host decides when a critical action needs a human. An invalid argument in a well-formed group prevents all its commands from starting. Each ID receives a reason. The model can submit a new group. A nonzero exit from a command that did start does not cancel later commands in that group.

Native workbench Bash can run `"$JEEVES_EXECUTABLE" read-public URL` to read a public HTTP(S) page. It returns JSON with the effective URL, HTTP status if available, outcome, and a bounded body. Exit 0 means the command produced this receipt. `content` means the read returned a payload. `empty`, `access_restricted` and `transient_failure` distinguish an empty response, a site restriction and a temporary failure. An HTML shell may have embedded data in its body. The reader uses credential-free GET, follows public redirects and reports access restrictions as source gaps. It does not run page scripts. The terminal command is `jeeves read-public URL`.

When deciding what to do next, Bash can read `$JEEVES_TURN_STATUS` for the elapsed time, model requests, reported usage, commands started and failed, the last exit cause and code, heuristic setup hints and the percentage of the input window used. The remaining-input estimate uses the previous request. Unavailable metrics are `null`. These fields are facts, not completion claims. The workbench provides this snapshot separately from the conversation history.

For long-running work, `bash` accepts optional `background: true` in the native shell. The call returns immediately with a job id and log location; the command runs in its own process group under `sessions/<id>/jobs/`. Through the same `bash` tool, `"$JEEVES_EXECUTABLE" job list`, `job status ID`, `job logs ID [--tail BYTES]`, `job wait ID [--timeout_s N]` and `job kill ID` inspect status or stop it, using the `$JEEVES_JOBS` directory provided to commands. Liveness checks PID plus process start time, falling back to a job heartbeat where start times are unavailable; a mismatched or reused PID is reported as orphaned and is never signalled. Starting or finishing a background job never by itself verifies its side effects.

For outputs over 24,000 bytes, the [preview](../environments/digital/src/lib.rs) keeps the head and tail edges, aligns UTF-8 boundaries, and records the omitted byte gap alongside a `$JEEVES_OUTPUTS/cmd-….log` reference to the raw log. A sample of the last stderr block (up to 2,048 bytes) can appear in that gap when not already visible at either edge. Read the referenced log for exact output. Repeating the original command could repeat a write.

Inspect or edit the current context in the app or with `/context` and `$EDITOR`. The `/compact` command requests a structured summary with required headings and preserves recent groups of calls and receipts. Older exchanges enter the summary input from newest to oldest so overflow omits the oldest exchanges first, while the original user request stays verbatim. Before replacing context, Jeeves writes a private read-only archive under `sessions/<id>/archive/` and puts its path in the summary. A summary that lacks required headings or fails to shrink a substantive history is rejected and the existing context stays intact. Local-only `!!` commands and removed entries stay out of the summary and retained messages.

Jeeves manages the context window internally. Explicit summaries and recovery after a context rejection remain available.

**Settings → General → Progress updates** defaults to on. Changing it applies to the current conversation and new conversations and takes effect on the next turn. The model shares brief updates at key findings, changes of direction or blockers as part of its ordinary reply.

You can open a running conversation from the sidebar or another tab and follow or stop its current turn. If a model request fails after retries, the conversation shows the known cause, such as a timeout, DNS failure, refused connection or interrupted reply.

**Settings → General → Next question** defaults to off. A switch saved automatically by older builds cannot trigger a new request. Changing it applies to the current conversation and new conversations; after opt-in, starting with the next completed reply, an empty composer can request a suggestion in a separate model call. Reloads and restarts reuse the result for that turn. Tab or → fills the draft only. Dismissal hides the result and any usage already incurred remains in the session.

Use `jeeves usage` for Jeeves workbench usage. Conversation, compaction and suggestions are separate categories. Retries and requests without usage data are subsets. New forks and branches start fresh counters. Prices and context usage are estimates. Compare against the provider’s bill when cost matters.

### Choose where commands can run

Select the isolated shell when starting a new session in the workbench, or use the command below on macOS. Replace `DIR` with an existing, dedicated project directory. Native mode is the default. Resume and fork inherit the session mode. Specifying `--isolated` on resume rejects a native session.

```sh
jeeves --isolated --cwd DIR -p "List this project's test entry points" --json
```

Isolated commands use system tools and a temporary home. They cannot use the network or write the top-level `.git`. They can read this session's logs. Trusted instructions and skills inside the workspace remain available. Isolated sessions omit global skill and MCP listings, ancestor instructions, lifecycle hooks, interactive terminals and linked worktree creation. If isolation is unavailable, execution stops. Model connections and user-initiated host operations retain their usual permissions. See [security](../SECURITY.md).

Critical-action classification and approval are conveniences, not a sandbox. Add command prefixes to `deny_commands` in `config.json` to refuse them even when you would otherwise approve: matching commands return a refusal receipt and never start. A host safety floor always refuses commands that try to modify Jeeves account storage, overwrite the running executable, write raw block devices or destroy the filesystem.

A third, explicit container mode is available with `jeeves --container` or `"shell": "container"` when creating a session. It requires a local `docker` or `podman` executable and `JEEVES_CONTAINER_IMAGE` naming a bash-capable image; select a dedicated workspace outside your home and Jeeves data folders. Commands run with only that workspace mounted read-write, session logs mounted read-only, a private temporary home, no network, no added capabilities, a read-only root filesystem and your numeric uid/gid. If the runtime or image is unavailable, Jeeves refuses the session or execution and never falls back to Native. Hooks, global skills, MCP listings, interactive terminals, worktree creation and managed background jobs are disabled in container mode.

Stdio MCP servers stay alive in a per-user socket daemon (`/tmp/jeeves-mcp-<uid>`) and are reused across `jeeves mcp tools` and `jeeves mcp call` invocations for up to five idle minutes. A daemon transport failure returns an error and exits without replaying the request, so a side-effecting tool call is never silently repeated.

### Check a delivery

On normal completion `-p --json` includes `evidence`. If a model request fails after an edit, use the returned `sessionId` with `jeeves evidence ID` to review the latest recorded turn. `completed` means the model answered. `no_text` means execution ended without a text reply. Both retain their prior exit codes. Review failed commands, unconfirmed effects and file counts separately. `files_changed: null` means the file scope is unknown. A zero exit code applies only to that command.

```sh
jeeves sessions list --all
jeeves evidence ID
```

Replace `ID` with the session ID. `evidence` reports the recorded turn response, command counts, unconfirmed effects and changed files against the saved snapshot. The final answer, command receipts and workspace diff are separate facts.

Preview current files including images, Markdown, CSV and TSV. Tables require UTF-8 and are limited to 2 MB, 1,000 rows and 100 columns. A current preview may differ from a historical diff. Queued messages depend on the running service. Save them before restarting. After interruption, review recorded commands and workspace effects before resetting the context or starting a new session. Keep `progress.json` and `progress.jsonl` together.
## Manage the local service

`jeeves web` binds to `127.0.0.1` and prints a private URL containing a per-launch token. Use `--port N` to pick a port, `--no-open` to suppress the browser and `--json` for a machine-readable launch record. Protect the URL like a password. Never post it, expose the port through a tunnel or log the JSON to a shared CI console.

The desktop shell runs `jeevesd --background`, which reuses a responding service registered in the same profile or starts a new one. Closing the window can leave it running. With the window open, the shell checks `/api/ping` and attempts recovery after two missed checks.

- **To keep it running**, use `jeeves service install`. It starts the service at login and restarts it after a crash, using launchd on macOS and a systemd user unit on Linux. On a Linux machine nobody signs in to, also run `loginctl enable-linger`. The machine must stay awake. A service started this way does not see API keys exported in a shell profile, so save them with `jeeves login`. Run the command again if the executable moves. `jeeves service status` shows the state and `jeeves service uninstall` turns it off.
- **After rebuilding**, check **Settings → About → Local service**. Wait for idle, save terminal work, then choose **Restart service…**. A restart closes local terminals. Conversations and saved drafts remain. Verify the process ID changed.
- **If the wrong binary starts**, check `JEEVES_GENERAL_BIN` and `JEEVES_BIN`. The [desktop launcher](../clients/desktop/main.js) checks those before the bundled CLI, then the checkout’s debug and release binaries. A foreground web server must also be stopped and relaunched after rebuilding.
- **If configuration is invalid**, provider calls stop. **Back up and reset…** saves the invalid file before resetting it. Restore a missing previously initialized file from backup. Deleting its lock can hide data loss.
- **If a tool cannot be found**, check the environment of the service process. Commands inherit selected variables and a login `PATH` cached in memory. Relaunch the service after changing the environment. Running commands keep their original environment.

### Reach you on Feishu

Jeeves connects out to Feishu, so it needs internet access but no public address. Feishu offers this connection only to custom apps created inside an organization. A free personal organization is enough.

1. In the [Feishu Open Platform](https://open.feishu.cn/app), create a custom app and turn on its bot. Grant `im:message:send_as_bot` and `im:message.p2p_msg:readonly`.
2. Run `jeeves feishu bind` and enter the App ID and App Secret. It prints a code and stays connected.
3. While it waits, open **Events and callbacks** in the console and choose the long connection for both. Add the event `im.message.receive_v1` and the callback `card.action.trigger`, then publish a version of the app.
4. Send the code to the bot in a private chat. Only that account receives messages and can answer them.

The local service must be running. Reminders arrive as messages. Held approvals, questions and reviews arrive as cards, at once for `--unattended` sessions and after about a minute for others. Quiet hours and vacation delay all of them. A reply resumes the original session under the same checks as the web page, and the result comes back as a message. If the workspace changed since the request, the approval has no effect. A request too long to show in full cannot be approved on the phone, and session-wide approval is available only at the computer.

Message content, including commands and answers, passes through Feishu's servers. The App Secret is stored in `auth.json` with the other credentials. `jeeves feishu status` shows unsent messages and `jeeves feishu unbind` removes the credentials.

## Extend Jeeves

### Project context and automation

Project context is off until trusted. Use `jeeves trust DIR` to enable project instructions, skills and custom commands or `jeeves trust --deny DIR` to disable them. A trust decision records the content digest of every instruction file, project skill and custom command the folder holds at that moment. Only files whose bytes still match a recorded digest are loaded: once a file changes or appears, it stays out of the model context, and the folder shows as changed until you run `jeeves trust DIR` again or approve the current files in the web dialog. The closest explicit decision on the resolved path or its ancestors wins. Trust controls context loading only. For matching skill names prefer the trusted project's `.jeeves/skills`, then `.agents/skills`, then `$JEEVES_HOME/skills` in native mode. Global skills under `$JEEVES_HOME/skills` stay out of model instructions until you approve their current `SKILL.md` digest in **Settings → Skills** or with `jeeves skills trust NAME`; editing a trusted global skill or changing it outside Jeeves makes it untrusted again until re-approved (`jeeves skills untrust NAME` withdraws trust). Each entry uses at most 200 characters from a single-line `description` or heading in the first 8 KiB of `<name>/SKILL.md`. Read the full file on demand.

The following applies to native mode. Audit every command before enabling automation. The hooks `on_session_start`, `pre_bash`, `post_bash` and `post_turn` run locally. A failing `pre_bash` blocks the tool command. Under `project_scripts`, save up to 30 one-line commands per project. Linked worktrees share these scripts and run entries marked `setup` when created. Review configured MCP servers as executables with local authority. Use `jeeves mcp list`, `jeeves mcp tools NAME` and `jeeves mcp call NAME TOOL JSON` to inspect or invoke them through the CLI.

### Local API reference

The [local HTTP server](../jeeves/src/service/mod.rs) implements the following routes for the bundled clients. Use the launch token in the `Authorization: Bearer` header. The server checks `Host` and `Origin`. Read-only assets and events can use scoped short-lived tickets. The desktop app uses a context-isolated bridge.

| Area | Relevant routes and behavior |
| --- | --- |
| Session | `POST /api/sessions` accepts a project `cwd` or private `workspace: true`. Use `shell` set to `native` (default) or `isolated`. Native mode also accepts `worktree: {branch, base}` with a project `cwd` to create a linked tree under `$JEEVES_HOME/worktrees/`. |
| Send and stream | `POST /api/sessions/<id>/message` accepts `text`, optional `images` and `mode` (`steer` or `queue`). `started` means the service reserved the turn. `GET /api/sessions/<id>/events` delivers `hello`, live output and `turn_end`. Resume with `Last-Event-ID` or the snapshot's `event_after` as `?after=…`. Read `queue_changed.queued_messages` and send `text` and `mode` to `unqueue` to edit the queue. |
| Context and review | Under `/api/sessions/<id>/`, use `context` (`?raw=1` and `replace_state` for raw state), `changes`, `rewind-preview`, `rewind`, `undo`, `put-back`, `revert-files`, `branch` and `fork`. |
| Files and terminal | `GET /api/workbench/files?session=ID&path=DIR` lists up to 2,000 entries. Session routes include `csv`, `file-preview` and `terminal/history`. `/api/workbench/terminal` manages the interactive terminal. |
| Git | `/api/workbench/git`, `git-summary`, `git-diff` and `git-commit` cover status, history, changes, staging, commits, remotes, stashes and worktrees. The [Git handler](../jeeves/src/service/git.rs) checks branch names and expected push targets. |
| Extensions | `GET /api/mcp/<name>/tools` lists tools. `POST /api/mcp/<name>/call` accepts `tool` and `arguments`. |
| Settings | Under `/api/workbench/`, use `health`, `repair-config`, `state`, `connections`, `connection`, `accounts`, `account`, `endpoint-key`, `advanced`, `model-metadata`, `scripts`, `usage` and `workspaces`. `limits` can read plan data through the Codex CLI. `limits-install` requires explicit confirmation for global npm installation. |

## Verify locally

| From the repository root | What it checks |
| --- | --- |
| `just check` | Workspace tests, formatting, Clippy, architecture, links and static desktop checks. |
| `just smoke-native` | Native shell previews, timeouts, cancellation, credential filtering and log failures. |
| `just check-harness` | Test context, replay, five artifact types, skills, MCP and memory with local fixtures. |
| `just check-ui` | Browser and sign-in regressions with temporary profiles, local model and identity fixtures. Run `npm ci --prefix clients/web` and `npx --prefix clients/web playwright install chromium` once first. |

The browser suite checks English and Chinese layouts from 320 to 1440 pixels, long model IDs, math, the changes drawer and queued drafts. It also covers interrupted turns, undo and simulated ChatGPT, Copilot and Vertex flows. Real provider consent and billing require separate verification. See [local rehearsals](rehearsal.md) and the [six-task report](../evals/cross-agent/studies/reliability/README.md) for test scope.
