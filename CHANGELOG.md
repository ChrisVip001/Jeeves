# Jeeves changelog

**English** · [简体中文](CHANGELOG.zh.md) · [Get started](README.md)

## 0.2.0 · 2026-12-19

The first source release of this Jeeves workspace. The version covers the desktop app, the CLI package and the local Web service it starts. Internal Rust libraries keep their own versions.

### General

- Start a task in the terminal, review the patch in the browser or desktop app, and resume a saved session. Inspect command results, preview files, branch a conversation or review a rewind before applying it.
- Connect a model through account sign-in or an API key. Select the default for new conversations independently. The model list stays readable in a narrow window and at larger zoom levels.
- Use a single Bash action, including multiple calls in one model decision. Interrupted work with an uncertain outcome stays open for review.
- Repeated launches can rediscover the local service after a clean shutdown. An older process cannot clear a newer process’s registration.

### Engine and experiments

- Embed a model and an environment with the [Rust example](examples/minimal.rs). Run the shared loop without a provider account.
- Try a versioned local reminder in Personal. Inspect receipt matching and hardware lockout in the Robot-use simulator.
- Reproduce [offline checks](docs/rehearsal.md) and inspect [historical comparisons](docs/evaluation.md). Earlier model scores belong to the builds tested.

### Installation and limits

Build from [source](docs/local-execution.md). No installer is distributed with this revision. General executes commands as your local user. Use a separate environment for untrusted projects. Personal uses a local inbox and Robot-use cannot drive hardware. See [Security](SECURITY.md).
