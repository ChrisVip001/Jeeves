# Jeeves documentation

**English** · [简体中文](README.zh.md) · [Home](../README.md) · [0.2.0 notes](../CHANGELOG.md) · [Harness plan](planning/harness.md)

## Choose a starting point

| Your goal | First step | What you can check |
|---|---|---|
| Run without credentials | [Local walkthrough](rehearsal.md) | Interrupt a command, move a reminder, reject an invalid device receipt |
| Work on a repository | [Run Jeeves](local-execution.md) | Connect a provider, inspect a diff and resume a session |
| Get help with a Mac app | [Desktop control](desktop-control.md) | Authorize a session, review high-risk actions and take over by voice or keyboard |
| Schedule a follow-up | [Workbench guide](products.md) | Check a file again, review a candidate and manage weekly reminders |
| Track a task across runs | [One Jeeves](planning/unified-agent.md) | How a task connects a conversation, local checks and a simulated handoff |
| Benchmark five agents | [Five-project audit](planning/agent-comparison.md) | Verified gaps, implementation cards and staged acceptance gates |
| Embed the Rust engine | [Architecture](architecture.md) | Follow a request from model decision through dispatch to observation |
| Reproduce a result | [Evaluation](evaluation.md) | Run deterministic checks and audit the evidence behind a reported score |
| Fix a bug | [Contribution guide](../CONTRIBUTING.md) | Pick a small change, find a regression test and send a pull request |

## Before running a command

Jeeves runs commands with local account permissions by default. New macOS sessions can restrict the shell. Read [Security](../SECURITY.md) before opening an unfamiliar project. The [local guide](local-execution.md) covers execution scope, credentials, drafts, sessions and snapshots.

## For maintainers

[Workspace checks](../justfile) · [CI](../.github/workflows/ci.yml) · [Architecture rules](../scripts/layout.py) · [Evaluation archive](evaluation-history.md) · [Report a problem](https://github.com/ChrisVip001/Jeeves/issues/new/choose)
