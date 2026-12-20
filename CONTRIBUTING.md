# Contributing to Jeeves

**English** · [简体中文](CONTRIBUTING.zh.md) · [Architecture](docs/architecture.md) · [Security](SECURITY.md)

You can reproduce a bug, clarify a guide or add a regression test without a model account. Issues and pull requests are welcome in English or Chinese.

## Pick a first change

| What you want to improve | Where to start | A small, reviewable change |
| --- | --- | --- |
| Getting started | [Walkthrough](docs/rehearsal.md) | Try one command from a clean checkout and correct the first unclear step in both languages. |
| Workbench on the web or desktop | [Web client](clients/web/) and [browser tests](clients/desktop/tests/general-ui.cjs) | Reproduce a clipped setting with a long model name and test it in a narrow window. |
| Session recovery | [Local host tests](jeeves/tests/workbench.rs) | Check what happens to a user edit when a checkpoint is restored. |
| Commitments or Handoff | [Commitment tests](jeeves/tests/work.rs) and [simulated receipts](environments/physical/tests/handoff.rs) | Add a fictional reminder or a mismatched receipt and check the outcome. |

For a larger change, describe the task, the limitation today and a way to tell when the new behavior works in a [feature proposal](https://github.com/ChrisVip001/Jeeves/issues/new?template=feature_request.yml). A small fix can go straight to a pull request.

## Get a working checkout

Fork the repository on GitHub. On macOS or Linux, use Git, Bash, Rust 1.100+ with rustfmt and Clippy, Python 3.11+, Node.js with npm and [just](https://github.com/casey/just). CI uses Node.js 22. Replace `YOUR-GITHUB-NAME` below.

```sh
git clone https://github.com/YOUR-GITHUB-NAME/Jeeves.git
cd Jeeves
git switch -c fix/model-list-layout
just rehearse
```

The first build may download dependencies. The [minimal example](examples/minimal.rs) uses a scripted model to read two inventory fields. It should print `84 units`. If `python3` points to an older version, use `just python=python3.11 check` when running the checks below.

**Jeeves runs real commands with your account permissions.** Its working folder does not confine those commands. Review unfamiliar code before running it and use a disposable VM or container for untrusted projects. See [local execution](docs/local-execution.md).

## Keep the change focused

Follow the [dependency rules](scripts/layout.py). The kernel owns the loop. Domain modules decide product behavior, adapters translate provider messages, environments implement actions and the product crate connects the pieces. Keep Jeeves's model-facing interface to one `bash` action.

Put a regression test next to the affected module or in its crate's `tests/` directory. Keep the introductory example short. Use [evals/](evals/) for benchmark tasks, with synthetic inputs and a way to verify the outcome independently. Get authorization before any paid run. Most changes need no live calls.

## Check your work

Run commands from the repository root. Start with the row closest to your change.

| Change | Command | What it checks |
| --- | --- | --- |
| Documentation | `just check-docs` | Relative links and matching heading levels in paired English and Chinese guides |
| A Rust crate | `cargo test --locked -p jeeves-kernel` | Tests for that package. Substitute the package you changed. |
| Request history and delivery | `just check-harness` | Local fixture requests, receipt replay, independent file checks, skills, MCP and memory |
| Web and desktop | `just check-web` | JavaScript syntax, embedded assets, desktop shell and update logic |
| Browser behavior | `just check-ui` | Optional Chromium tests with local model and sign-in fixtures. Node must be able to load Playwright with its Chromium browser installed. |
| Local shell | `just smoke-native` | Output, timeouts, credentials and logging failures. Run after fetching Cargo dependencies. |
| Benchmark definitions | `python3 -B evals/cross-agent/bench.py validate` | Validation without a live benchmark run |

`just check` covers dependency direction, docs, web checks, Rust formatting, Clippy, workspace tests, the kernel build without default features and the CLI build. [CI](.github/workflows/ci.yml) also runs the example, shell checks, benchmark validation and the Jeeves release build on Linux and macOS. The macOS job builds the desktop directory bundle and launches an Electron smoke test. The browser suite runs separately.

## Send a patch or file a report

1. Describe one observable change. Include the smallest reproduction, what you expected and what happened. For layout changes, include the language, window size and zoom.
2. Add a regression case where appropriate and update affected English and Chinese guides together. List the checks you ran, their results and any gaps. Distinguish scripted tests, simulations and live providers.
3. Review `git diff --cached` and any screenshots for sensitive data, then open a pull request from your fork against `main`. For help without a patch, [open an issue](https://github.com/ChrisVip001/Jeeves/issues/new/choose).

**Keep private data out of Git and GitHub.** Replace real content with a small fictional example. Omit `$JEEVES_HOME`, `auth.json`, Web launch URLs containing tokens, conversation exports and raw terminal logs. Follow the [private reporting instructions](SECURITY.md) for vulnerabilities.
