# Security in Jeeves

**English** · [简体中文](SECURITY.zh.md) · [Local execution](docs/local-execution.md) · [Architecture](docs/architecture.md)

> [!WARNING]
> **General runs Bash on your machine without a sandbox or per-command approval.** A command can access the network and read or change anything your account can reach, including files outside the selected folder. For untrusted projects, run the entire agent in a disposable VM or container with only the required files and credentials.

## Report a vulnerability privately

Use **Report a vulnerability** on the [repository security page](https://github.com/ChrisVip001/Jeeves/security) if available. If private reporting is unavailable, ask a maintainer for a private contact without disclosing the vulnerability in public.

Include the version or commit, operating system, affected entry point, expected boundary, observed impact and a minimal reproduction using fictional data. Omit real keys, tokens, device codes, launch URLs, account details, private files and raw logs, even in a private report.

If a credential was exposed, revoke or rotate it at the provider. Check for copies in terminal history, session exports, evaluation output and shared artifacts. If a local Web launch URL leaked, stop or restart the affected service to invalidate that URL. Closing the desktop window can leave the service running.

## Understand what can run

| Surface | Scope and precautions |
| --- | --- |
| [Shell](hosts/local/src/general_shell.rs) | General exposes one `bash` action. Commands, hooks and terminals inherit selected environment variables. The list omits `SSH_AUTH_SOCK` but includes `HOME`. Files such as keys under `~/.ssh` remain accessible with your account permissions. Running processes retain their original environment. |
| [Project trust](hosts/local/src/general/instructions.rs) | The nearest explicit folder decision controls loading of project instructions, skills and custom commands. Denying trust leaves shell permissions unchanged. Global skills and configured MCP servers remain separate. |
| Automation | Review lifecycle hooks, shell commands, saved project scripts and MCP server executables. Worktree setup scripts can run automatically. MCP configuration can pass extra environment variables. |
| [Git and worktrees](clients/cli/src/general_web/git.rs) | Workbench Git operations invoke local Git directly and can use your Git configuration, credential helpers and SSH environment. Check the remote, account and branch before pushing. Keep personal keys and agent sockets out of untrusted environments. |
| Files and recovery | The file browser checks resolved paths, including symlink targets, against the workspace. Shell commands have broader access. Open, editor and save-as actions can launch local apps or write to chosen destinations. [Checkpoints](hosts/local/src/general_snapshot.rs) can borrow Git objects read-only and skip some generated directories, nested repositories and files over 1 MiB. Keep independent backups. Undo cannot reverse a network request. |

Personal stores local commitments and preferences. Protect its account file separately. Robot-use exercises simulated devices only. Historical reports about sandboxed execution or verified delivery describe earlier builds.

## Protect credentials and conversation data

**Check the destination before sending.** The selected model service or gateway can receive the task, conversation context, images, file contents and command output. Verify custom endpoints, account and model, including when resuming a session. A shorter on-screen preview can still have a full local log.

- **API keys.** A nonempty configured environment variable takes precedence over a saved key. Prefer a secret manager or the app’s key field. The interactive `agent-general login` key prompt echoes input. Keep secrets out of prompts, shell history and screen recordings.
- **[Account sign-in](hosts/local/src/general_auth.rs).** ChatGPT uses browser OAuth with PKCE. GitHub Copilot uses a device code. Only approve a flow you started and check the requested permissions. Vertex reads local Google Application Default Credentials. Protect the original ADC file too.
- **Storage.** Keep `$JEEVES_HOME` (default `~/.jeeves`) private and outside shared folders. General writes saved API keys and account credentials, including refreshed tokens, to `general/auth.json` with mode `0600`. Processes running as you can read it. A separate profile changes where data is stored, while commands retain your OS permissions.
- **History.** Sessions, `!` commands, attachments, terminal logs, snapshots, model connections, scripts and skills may contain sensitive data. Review exports before sharing. The host no longer reads or refreshes the legacy `general/shell-env.json` cache. Check any remaining copies for exposed credentials.

## Keep the local service private

[General Web](clients/cli/src/general_web.rs) binds to `127.0.0.1`. Its startup URL and `general/web-server.json` contain a bearer token for that service. Keep both out of shared logs. Never publish the port through a proxy or tunnel.

- Protected API requests accept the service token in a header. GET requests can also use a query token or a temporary ticket restricted to a path. Static assets and model-icon GETs are public on the local service. The server checks supplied `Host` headers and checks supplied `Origin` headers on state-changing methods.
- The [desktop shell](clients/desktop/main.js) loads this service with context isolation and Node.js integration disabled in the page. [HTML previews](clients/cli/src/general_web/files.rs) use a separate loopback server, a directory grant, host checks and a sandboxed content security policy. Scripts can run inside a preview. Keep preview links private. Office previews extract content locally.
- The limits panel can query the installed Codex CLI through `account/rateLimits/read`. The `limits-install` route requires explicit confirmation to run `npm install -g @openai/codex`.

## Share reproducible results safely

Use synthetic projects and disposable profiles. [Live capability tests](evals/capabilities/README.md) can copy `config.json` and `auth.json` into temporary homes. The `--keep` option retains them. Use a dedicated test profile and obtain approval before paid runs.

Review [benchmark](evals/cross-agent/README.md) reports before publication. Share sanitized metrics, versions and verification criteria. Keep raw `.runs/` directories, requests, reasoning traces, conversations, unpublished grading material and local account paths out of public issues, commits and CI artifacts.
