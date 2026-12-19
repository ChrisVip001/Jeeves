![Jeeves](docs/assets/jeeves.svg)

**English** · [简体中文](README.zh.md) · [Documentation](docs/README.md) · [What's new in 0.2.0](CHANGELOG.md) · [Contribute](CONTRIBUTING.md)

# Jeeves

**A Rust agent engine with a coding workspace you can run locally.** Give General a task, watch the commands run, and review the patch alongside the conversation. Continue in the terminal, browser or desktop app with the same local history.

[![Build and test](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml) · [MIT license](LICENSE) · [Security](SECURITY.md)

![General changes the cart calculation, runs three tests and shows the one-line diff](docs/assets/general-en.png)

*General 0.2.0 in a disposable project. A scripted model chose the command. General ran it, executed the tests and captured the diff.*

## Try the engine without an API key

Use macOS or Linux with Git and Rust 1.100 or later. Cargo downloads dependencies on the first build.

```sh
git clone https://github.com/ChrisVip001/Jeeves.git
cd Jeeves
cargo run --locked -p agent-kernel --example minimal
```

Expect **`84 units`**. The [example](examples/minimal.rs) asks for two fields in one decision. The environment replies in reverse order. The kernel matches each result to the right call before the next decision. Follow the [walkthrough](docs/rehearsal.md) to see what the loop guarantees.

## Work on a project with General

> [!WARNING]
> General runs Bash with **your account's permissions**, without a sandbox or per-command approval. A working directory does not restrict filesystem access. Use a VM or container for untrusted code. Your model provider receives task context and command output. [Read the security guide](SECURITY.md).

From the checkout, build General and open a fresh workspace in your browser.

```sh
cargo build --locked --release -p agent-cli --bin agent-general
export PATH="$PWD/target/release:$PATH"
trial=$(mktemp -d)
(cd "$trial" && agent-general web)
```

1. Open **Settings → Models → Add connection**. Choose a provider and confirm which connection new conversations use. Provider charges may apply.
2. Check **Work in**, then try *“Write a function that totals a cart, add a test for zero items, and run it.”*
3. Open **Execution details** and **Changes**. Check the exit status and diff. Review the paths before undoing a change. Stop the foreground server with Ctrl+C.

| To continue | Run from the checkout in the same shell |
|---|---|
| Start the terminal UI in the trial folder | `agent-general --cwd "$trial"` |
| Continue the last session there | `(cd "$trial" && agent-general -c)` |
| Use a script | `(cd "$trial" && agent-general -p "Run the tests" --json)` |
| Launch the Electron app from source | `npm ci --prefix clients/desktop && npm --prefix clients/desktop run app` |

See the [local guide](docs/local-execution.md) for desktop prerequisites, ChatGPT, Copilot, Vertex AI, API keys, model selection, skills, MCP and recovery. **0.2.0 is a source release.** Build the desktop app locally with Node.js 22.12 or later and npm.

## One kernel, three ways to check the outcome

The [kernel](kernel/src/loop.rs) accepts a [model](kernel/src/model.rs) and an [environment](kernel/src/action.rs). An environment offers zero or one action. A model can request several calls in one reply. The host decides what can run and what evidence to retain.

| Agent | What counts as done | Try it |
|---|---|---|
| **General** · coding workspace | A change you can inspect and test. The model sees one `bash` action. | [Local app](docs/local-execution.md) · [Session tests](hosts/local/tests/general.rs) |
| **Personal** · single-owner CLI | A rescheduled reminder reaches the local inbox once, at the new revision. | [Reminder walkthrough](docs/rehearsal.md#reschedule-a-reminder) |
| **Robot-use** · simulator | A matching receipt confirms the requested handoff. Physical operation stays disabled. | [Receipt tests](agents/robot/tests/receipt.rs) · [Hardware lockout](environments/physical/tests/lockout.rs) |

Read the [agent guide](docs/products.md) or [follow a decision through the source](docs/architecture.md). To embed the loop, replace one side of the [minimal example](examples/minimal.rs) at a time.

## Help improve Jeeves

A useful contribution can start with a single failing case. Can a session recover after an interrupted command? Does a long model name still fit at laptop width? Can another person reproduce the result without your credentials?

- [Run the local checks](docs/rehearsal.md) or [inspect published evaluations](docs/evaluation.md). The reports identify the builds tested and separate passing tests from successful delivery.
- [Choose a first change](CONTRIBUTING.md) or [open an issue](https://github.com/ChrisVip001/Jeeves/issues/new/choose). English and Chinese are both welcome.
- Report sensitive findings through the [private reporting process](SECURITY.md).

Jeeves is distributed under the [MIT license](LICENSE). [Model icons](clients/cli/assets/model-icons.LICENSE) and [file icons](clients/web/file-icons.LICENSE) carry their own notices.
