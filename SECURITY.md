# Security in Jeeves

**English** · [简体中文](SECURITY.zh.md) · [Local execution](docs/local-execution.md) · [Architecture](docs/architecture.md)

> [!WARNING]
> **Native Bash runs as your account by default.** Commands can use the network and read or modify files outside the selected directory. The default approval policy recognizes some risky commands. Enable **Confirm every command group** to hold every group proposed by the model. Run the entire agent in a disposable container or VM for untrusted projects, with only the required files and credentials.

## Report a vulnerability privately

Use **Report a vulnerability** on the [repository security page](https://github.com/ChrisVip001/Jeeves/security) if available. If private reporting is unavailable, ask a maintainer for a private contact without disclosing the vulnerability in public.

Include the version or commit, operating system, affected entry point, expected boundary, observed impact and a minimal reproduction using fictional data. Omit real keys, tokens, device codes, launch URLs, account details, private files and raw logs, even in a private report.

If a credential was exposed, revoke or rotate it at the provider. Check for copies in terminal history, session exports, evaluation output and shared artifacts. If a local Web launch URL leaked, stop or restart the affected service to invalidate that URL. Closing the desktop window can leave the service running.

## Understand what can run

The table describes the default native mode. Trust governs automatic loading of instructions. Select a command boundary separately.

| Surface | Scope and precautions |
| --- | --- |
| [Shell](jeeves/src/workbench/shell.rs) | Jeeves exposes one `bash` action. Commands, hooks and terminals inherit selected environment variables. The list omits `SSH_AUTH_SOCK` but includes `HOME`. Files such as keys under `~/.ssh` remain accessible with your account permissions. Running processes retain their original environment. |
| [Project trust](jeeves/src/workbench/instructions.rs) | The nearest explicit folder decision controls loading of project instructions, skills and custom commands, bound to their content digests. Global skills load only while their `SKILL.md` matches a digest the user approved; changed files stop loading until reviewed again. Denying trust leaves shell permissions unchanged. Configured MCP servers remain separate. |
| Automation | Review lifecycle hooks, shell commands, saved project scripts and MCP server executables. Worktree setup scripts can run automatically. MCP configuration can pass extra environment variables. |
| [Git and worktrees](jeeves/src/service/git.rs) | Workbench Git operations invoke local Git directly and can use your Git configuration, credential helpers and SSH environment. Check the remote, account and branch before pushing. Keep personal keys and agent sockets out of untrusted environments. |
| Files and recovery | The file browser checks resolved paths, including symlink targets, against the workspace. Shell commands have broader access. Open, editor and save-as actions can launch local apps or write to chosen destinations. [Checkpoints](jeeves/src/workbench/snapshot.rs) can borrow Git objects read-only and skip some generated directories, nested repositories and files over 1 MiB. Keep independent backups. Undo cannot reverse a network request. |

Commitments and preferences live in the local account file; protect it separately. Handoff verification exercises simulated devices only.

The [critical-action policy](jeeves/src/workbench/decision.rs) examines model command text. Ordinary data can match a rule. Scripts, aliases and interpreters can hide effects. Approval provides no isolation. One approval covers all commands shown together and their child processes. A same-category session approval is held in host memory, binds to the category and target, and is forgotten on restart, fork or workspace, shell, configuration or hook changes; it is never offered for dynamic scripts or every-group mode. Persistent allow rules in `approval-rules.json` are user configuration, match only single simple command prefixes, and never override deny rules, the hardline floor, every-group mode or dynamic scripts. Unattended sessions refuse critical groups with a receipt, or wait for a reply once Feishu is linked. Anyone who controls the linked Feishu account can approve the held commands it shows, and message content passes through Feishu's servers; a session cost limit stops new model requests when reached or when cost is unknown. The snapshot only covers tracked local content. External services, Git refs and excluded files can change independently. Manual terminals, hooks and background follow-ups have separate authority. Native processes run as your user. Keep service tokens and session files away from untrusted processes.

## Isolated shell on macOS

Select `--isolated` for a **new** Jeeves session. The [launcher](jeeves/src/workbench/shell.rs) applies a [local profile](jeeves/src/workbench/shell.sb) to model commands, manual session commands and their children. Each command gets an empty temporary home, a fixed system path and no network access. Commands can read system tools, the workspace and this session's logs. Writes are restricted to the workspace and temporary directory, with the top-level `.git` protected. Keep secrets out of the workspace and logs. Dependencies installed only under your usual home or Homebrew may be unavailable.

The mode persists across resume and fork. A missing launcher or rejected profile stops execution. Isolated sessions omit lifecycle hooks, parent instructions, global skill and MCP listings, linked worktree creation and interactive terminals. The host still handles provider connections, snapshots and user-initiated actions such as Git operations, previews and exports with normal account permissions. Review those actions separately. Historical benchmark isolation uses a different outer test harness.

## Protect credentials and conversation data

**Check the destination before sending.** The selected model service or gateway can receive the task, conversation context, images, file contents and command output. Verify custom endpoints, account and model, including when resuming a session. A shorter on-screen preview can still have a full local log.

- **API keys.** A nonempty configured environment variable takes precedence over a saved key. Prefer a secret manager or the app’s key field. The interactive `jeeves login` key prompt echoes input. Keep secrets out of prompts, shell history and screen recordings.
- **[Account sign-in](jeeves/src/host/auth.rs).** ChatGPT uses browser OAuth with PKCE. GitHub Copilot uses a device code. Only approve a flow you started and check the requested permissions. Vertex reads local Google Application Default Credentials. Protect the original ADC file too.
- **Storage.** Keep `$JEEVES_HOME` (default `~/.jeeves`) private and outside shared folders. Jeeves writes saved API keys and account credentials, including refreshed tokens, to `general/auth.json` with mode `0600`. Processes running as you can read it. A separate profile changes where data is stored, while commands retain your OS permissions.
- **History.** Sessions, `!` commands, attachments, terminal logs, snapshots, model connections, scripts and skills may contain sensitive data. Review exports before sharing. The host no longer reads or refreshes the legacy `general/shell-env.json` cache. Check any remaining copies for exposed credentials.

## Keep the local service private

[Jeeves Web](jeeves/src/service/mod.rs) binds to `127.0.0.1`. Its startup URL and `general/web-server.json` contain a bearer token for that service. Keep both out of shared logs. Never publish the port through a proxy or tunnel.

- Protected API requests accept the service token in a header. GET requests can also use a query token or a temporary ticket restricted to a path. Static assets and model-icon GETs are public on the local service. The server checks supplied `Host` headers and checks supplied `Origin` headers on state-changing methods.
- The [desktop shell](clients/desktop/main.js) loads this service with context isolation and Node.js integration disabled in the page. [HTML previews](jeeves/src/service/files.rs) use a separate loopback server, a directory grant, host checks and a sandboxed content security policy. Scripts can run inside a preview. Keep preview links private. Office previews extract content locally.
- The limits panel can query the installed Codex CLI through `account/rateLimits/read`. The `limits-install` route requires explicit confirmation to run `npm install -g @openai/codex`.

## Share reproducible results safely

Use synthetic projects and disposable profiles. [Live capability tests](evals/capabilities/README.md) can copy `config.json` and `auth.json` into temporary homes. The `--keep` option retains them. Use a dedicated test profile and obtain approval before paid runs.

Review [benchmark](evals/cross-agent/README.md) reports before publication. Share sanitized metrics, versions and verification criteria. Keep raw `.runs/` directories, requests, reasoning traces, conversations, unpublished grading material and local account paths out of public issues, commits and CI artifacts.
