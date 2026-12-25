# Jeeves changelog

**English** · [简体中文](CHANGELOG.zh.md) · [Get started](README.md)

## Unreleased

- Follow-ups, timers, pending events and notices now share one SQLite database, handled by a single event worker. The first start imports `account.json` and keeps it as `account.json.migrated`. Earlier versions cannot read the new database.
- `jeeves service install` starts the local service at login through launchd or systemd and restarts it after a crash. See [local execution](docs/local-execution.md).
- `jeeves feishu bind` links a Feishu account. Reminders, results and held approvals reach your phone, and a reply resumes the original session. Unattended sessions then wait for that reply. Without a link they still refuse critical actions, and a question no longer leaves them waiting. See [local execution](docs/local-execution.md#reach-you-on-feishu).
- DeepSeek model catalogs refresh automatically from `GET /models`, including each model's supported reasoning levels and default level.
- DeepSeek connections use the current `deepseek-flash` and `deepseek-v4-pro` model IDs; retired model IDs are no longer offered. Saved settings and sessions that still name a retired model resolve to the provider's current ID from the discovered catalog (matching the display name, then the provider default) before a request is sent.
- Model settings no longer cap reply length: the output token limit field is gone, ordinary turns leave output length to the provider's model default, and Anthropic Messages uses each model's maximum because its API requires `max_tokens`.
- Jeeves keeps complete command receipts while the window allows. Earlier successful output can be shortened under pressure without changing the saved transcript.
- Check the latest result in **Changes** or run `jeeves evidence ID` and `jeeves verify ID 'COMMAND'`. A check is tied to a snapshot. The command runs only on request.
- macOS users can select `--isolated` for a new session. [Review the command boundary](SECURITY.md). Native mode remains the default.
- Progress writes now append command records. Skill listings use short metadata. The workbench previews CSV, TSV and images. Run `just check-harness` for the deterministic suite.
- The private digital crate retains process primitives. The unused alternate environment and its command record are removed. See the [plan](docs/planning/harness.md).
- Consolidate the workspace into four layers and seven crates: thin clients, one `jeeves` product crate (identity, tasks, memory, commitments, workbench, handoff wiring, host and service, plus `jeevesd`), a shared `engine/` and `environments/`. Use `jeeves follow` for commitments and preferences.

## 0.2.0 · 2026-12-19

The first source release of this Jeeves workspace. The version covers the desktop app, the CLI package and the local Web service it starts. Internal Rust libraries keep their own versions.

### Workbench

- Start a task in the terminal, review the patch in the browser or desktop app, and resume a saved session. Inspect command results, preview files, branch a conversation or review a rewind before applying it.
- Connect a model through account sign-in or an API key. Select the default for new conversations independently. The model list stays readable in a narrow window and at larger zoom levels.
- Use a single Bash action, including multiple calls in one model decision. Interrupted work with an uncertain outcome stays open for review.
- Repeated launches can rediscover the local service after a clean shutdown. An older process cannot clear a newer process’s registration.

### Engine and experiments

- Try a versioned local reminder in Follow-ups. Inspect receipt matching and hardware lockout in the handoff simulator.
- Reproduce [offline checks](docs/rehearsal.md) and inspect [historical comparisons](docs/evaluation.md). Earlier model scores belong to the builds tested.

### Installation and limits

Build from [source](docs/local-execution.md). No installer is distributed with this revision. Jeeves executes commands as your local user. Use a separate environment for untrusted projects. Commitments use a local inbox and handoff verification cannot drive hardware. See [Security](SECURITY.md).
