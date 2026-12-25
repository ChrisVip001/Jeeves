![Jeeves](docs/assets/jeeves.svg)

**English** · [简体中文](README.zh.md) · [Documentation](docs/README.md) · [What's new in 0.2.0](CHANGELOG.md) · [Contribute](CONTRIBUTING.md)

# Jeeves

**Jeeves is a local agent workbench built on a Rust engine.** Watch commands run, review the patch beside the conversation and ask Jeeves to check the file again tomorrow. Continue coding in the terminal, browser or desktop app with the same local history.

[![Build and test](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml) · [MIT license](LICENSE) · [Security](SECURITY.md)

![Jeeves workbench changes the cart calculation, runs three tests and shows the one-line diff](docs/assets/general-en.png)

*The Jeeves workbench 0.2.0 in a disposable project. A scripted model chose the command. Jeeves ran it, executed the tests and captured the diff.*

## Work on a project with Jeeves

> [!WARNING]
> The default **native shell** runs with your account's permissions. Jeeves prompts for recognized risks. You can require confirmation for every model command group. For a restricted shell on macOS, choose **Isolated** when starting a session. The host still sends context and command results to your model. Use a VM or container for untrusted projects. [Execution boundaries](SECURITY.md)

From the checkout, build Jeeves and open a fresh workspace in your browser.

```sh
cargo build --locked --release -p jeeves-cli --bin jeeves
export PATH="$PWD/target/release:$PATH"
trial=$(mktemp -d)
(cd "$trial" && jeeves web)
```

1. Open **Settings → Models → Add connection**. Choose a provider and confirm which connection new conversations use. Provider charges may apply.
2. Check **Work in**, then try *“Write a function that totals a cart, add a test for zero items, and run it.”*
3. Open **Execution details** and **Changes**. Review the diff and any command failures. Enter a check you trust, such as `npm test` for a matching project. Its result applies to the captured files.
4. In a file preview, choose **Check later**, review the version and set a time. Find the result in **Follow-ups** and return to the conversation. The local service checks while running and catches up on restart. Ctrl+C stops the foreground server. Run `jeeves service install` to start it at login and restart it after a crash.

| To continue | Run from the checkout in the same shell |
|---|---|
| Start the terminal UI in the trial folder | `jeeves --cwd "$trial"` |
| Continue the last session there | `(cd "$trial" && jeeves -c)` |
| List local follow-ups and results | `jeeves follow` |
| Use a script | `(cd "$trial" && jeeves -p "Run the tests" --json)` |
| Update the signed macOS Dock app with an Apple Development certificate | `npm ci --prefix clients/desktop && npm --prefix clients/desktop run app:mac` |
| Launch the Electron app from source | `npm ci --prefix clients/desktop && npm --prefix clients/desktop run app:source` |

See the [local guide](docs/local-execution.md) for desktop prerequisites, ChatGPT, Copilot, Vertex AI, API keys, model selection, skills, MCP and recovery. **0.2.0 is a source release.** Build the desktop app locally with Node.js 22.12 or later and npm.

Try [desktop control on Mac](docs/desktop-control.md) with a Responses connection that supports GPT-6.1 Terra or a DeepSeek connection. Press **⌘⇧Space** and ask “Where is the date field? Point it out.” After granting access, try “Change it to Friday. Leave it unsaved.” To keep working in another app, select **后台操作** and check the target before granting access and use **−** to collapse the bar. Press Esc to take over.

## One kernel, three ways to check the outcome

The [kernel](engine/kernel/src/loop.rs) accepts a [model](engine/kernel/src/model.rs) and an [environment](engine/kernel/src/action.rs). An environment offers zero or one action. A model can request several calls in one reply. The host decides what can run and what evidence to retain.

| Capability | What counts as done | Try it |
|---|---|---|
| **Workbench** · coding workspace | A change you can inspect and test. The model sees one `bash` action. | [Local app](docs/local-execution.md) · [Session tests](jeeves/tests/workbench.rs) |
| **Commitments** · follow-ups | A rescheduled reminder reaches the local inbox once, at the new revision. | [Workbench guide](docs/products.md) · [Standalone CLI](docs/rehearsal.md#reschedule-a-reminder) |
| **Handoff** · simulator | A matching receipt confirms the requested handoff. Physical operation stays disabled. | [Receipt tests](environments/physical/tests/handoff.rs) · [Hardware lockout](environments/physical/tests/lockout.rs) |

The [workbench guide](docs/products.md) shows how to schedule a weekly check or attach a simulated handoff to a completed file check. See [how Jeeves tracks one goal](docs/planning/unified-agent.md) or [follow a decision through the source](docs/architecture.md).

## Help improve Jeeves

A useful contribution can start with a single failing case. Can a session recover after an interrupted command? Does a long model name still fit at laptop width? Can another person reproduce the result without your credentials?

- [Run the local checks](docs/rehearsal.md) or [inspect published evaluations](docs/evaluation.md). The reports identify the builds tested and separate passing tests from successful delivery.
- Follow the [Harness plan](docs/planning/harness.md) for the eight changes after 0.2.0 and the checks behind them.
- [Choose a first change](CONTRIBUTING.md) or [open an issue](https://github.com/ChrisVip001/Jeeves/issues/new/choose). English and Chinese are both welcome.
- Report sensitive findings through the [private reporting process](SECURITY.md).

Jeeves is distributed under the [MIT license](LICENSE). [Model icons](clients/cli/assets/model-icons.LICENSE) and [file icons](clients/web/file-icons.LICENSE) carry their own notices.
