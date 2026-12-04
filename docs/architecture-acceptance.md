# Jeeves architecture acceptance

English | [简体中文](architecture-acceptance.zh.md)

## Baseline and reproduction

Tested on macOS on 2026-12-04. The baseline on `codex/jeeves-core-architecture` is `9fd564dc2a7cfdc614c14c2bcee8ab98c2828e4e`. Both programs were built from locked dependencies.

| Program | Baseline SHA-256 |
|---|---|
| jeeves | a753a3c242eb484fcf3b64eae9783c0c5b23b982244f0fc716086c00c88850a0 |
| jeeves-reconciliation-agent | ed168f69cc04b9e006c695cbc2086efeaa973731a6226df36a6b93acdca03092 |

Rebuild the M0 source inventory with `python3 scripts/architecture_baseline.py 9fd564d`. It includes 35 crates, 189 dependency edges, 106 table names, 107 environment names, six host entry points and 28 evaluation input files. Table and variable names include fixtures. The baseline passed 72/72 deterministic evaluations and 5/5 replays. The independent host submitted, approved, executed and reopened the same run in separate processes using temporary state.

## Milestones and implementation

| Stage | Implementation and evidence |
|---|---|
| M0 | CI checks locked Cargo metadata. Six forbidden-edge examples cover reversed dependencies, cross-mode and cross-pack dependencies and the independent host linking the personal host. Two allowed examples provide controls. |
| M1 | Context and Planner are separate from Harness. Providers own routing, retries and metering. The host composes memory and schedule tools from their owners. Allow, deny and approval decisions write to the authorizing scope’s audit table. Each scope owns its state and execution lock. The independent receiver commits its own evidence. |
| M2 | Personal chat and the independent reconciliation host run through the same Runtime type. Chat supplies a complete Turn. Reconciliation binds the profile, pack, mode and verifier. Personal-entry tests follow up on the original task. The independent host builds separately. Runtime handles RPC framing and stdio. The personal host supplies methods and background services. |
| M3 | Personal chat defaults to Autonomous with an optional planner capped at two plan versions. Workflow supports actions, approvals, waits, branches and terminal nodes. Hybrid runs its agent node through Harness with tool, time, token and call limits. Personal documents, email and Feishu select their Hybrid graph through the profile. Each binds the approved payload and destination, journals before dispatch and checks receiver evidence. Tests cover denial, expiry, exhausted budgets, time and event wakeups, and repeated recovery. |

## M0–M3 acceptance cases

| Reconciliation input | Workflow requests | Hybrid requests | Autonomous requests | Receiver writes per case |
|---|---:|---:|---:|---:|
| A = 100 in both inputs | 0 | 0 | 0 | 1 |
| A = 100 and 101 | 0 | 1 | 1 | 1 |

All six cases start a new process for each step, check that the destination is absent before approval, and verify that the content, inode and modification time stay stable after completion and reopening. Model counts come from the run ledger. A separate live trial exercises the difference branch.

```sh
just check
just smoke-recovery
just smoke-web
cargo build --locked -p jeeves-cli -p jeeves-reconciliation-agent
python3 examples/reconciliation-agent/tests/restart.py target/debug/jeeves-reconciliation-agent
JEEVES_TEST_MODEL_HOME="$profile_home" cargo test --locked -p jeeves-reconciliation-agent live_hybrid_investigation_uses_one_model_request_and_one_local_receiver -- --ignored --nocapture
```

Set `profile_home` to the authorized model configuration home. The live trial writes its run and artifact to a separate temporary directory. Mail uses local SMTP/IMAP and Feishu uses a local HTTP server. See the M4–M7 evidence below for deployment and device coverage.

`just check` exited 0. Deterministic evaluations passed 72/72 and replay passed 5/5. The Rust workspace reported 1560 passed, 0 failed and 9 ignored. Go race tests, TypeScript checks, protocol drift, dependency checks and warning-free Clippy passed.

The locked build produced SHA-256 `fbc20a839445c1a01ef244be01ea6729a6e6f2f0680159e9c1c08ff02b0a33c4` for the personal CLI and `952133c6fa9dc33f7552f2b6b7a6c81e215338cf84cf8a680aa5468bf6e536d0` for the independent host. The live DeepSeek trial used the configured `ds-flash` profile. One request consumed 80 input and 164 output tokens. The run recorded three operations and one verified local report. The test took 2.02 seconds.

All nine recovery scenarios passed, including interruption after an effect, memory claims, periodic responsibility and failed, cancelled and interrupted coding work. The Web smoke exercised a local gateway and private Runtime, the device-pairing protocol, tool discovery, approval and interaction.

## Engineering decisions

- TOML declares profiles, capabilities and effect-to-graph bindings. JSON supplies graph data. Each run pins its versions before approval so recovery can detect changed configuration or content.
- A scope holds one Runtime state database. The independent inbox owns its receipt, allowing recovery after receiver acceptance but before the Runtime commits the result. Missing mail or Feishu readback keeps the original operation available for reconciliation.
- Removed direct terminal Feishu POST. The CLI manages configuration, sign-in and status. Conversation-driven sending uses approval and receiver evidence for both tasks and direct conversations.
- Move directories with the responsibility they own. M4–M7 cover complete profiles, the four packs, independent product packaging, hosted deployment and devices.

## M4–M7 acceptance

The acceptance checkout contains the changes above `62fb6c5`. Both programs were built with `cargo build --locked -p jeeves-cli -p jeeves-reconciliation-agent`. Tests used temporary homes separate from model credential storage.

| Coverage | Observation |
|---|---|
| M4 profiles | The same Runtime boots with personal and independent profiles. Profile permissions bound saved settings. Capabilities, persona, permissions, graphs and verifiers contribute to run bindings. Changing a profile after admission stopped a fresh process before receiver dispatch. |
| M5 capabilities | Four implementations register through the Core Capability interface. Six process-restart cases across three modes each wrote once. Browser tests revoked two task sessions and reopened after restart. Native window tests covered observation, scrolling, switching and stale actions. Mail and Feishu used controlled receivers. |
| M6 products | Two accounts each read the correct configuration through the actual Go gateway and two Rust Runtime processes. Both cross-account requests returned 403. A fixture service supplied the routes. An iPhone 17 Pro simulator rendered four task receipts and four follow-up actions through the authenticated gateway in WKWebView, including two explicit approval decisions. |
| M7 gates | The suite exercised 73 deterministic scenarios, five replays and nine recovery cases. The architecture gate executes the single SQLite baseline and checks 92 logical tables and their owners. One live `ds-flash` difference trial used one request, 80 input and 232 output tokens, three recorded operations and one local delivery. |

Run `just smoke-gateway` for the two-account check and `just smoke-mac-window` and `just smoke-browser` for the executor checks. With an image available to a dedicated cluster, `python3 scripts/smoke-hosted-scopes.py --kubeconfig FILE --image IMAGE` provisions a temporary namespace and checks two tenants and state after pod replacement, then cleans up.

The complete `just check` exited 0. The Rust workspace passed 1,565 tests with nine ignored. TypeScript passed 77 with five skipped. The ARM64 Linux image `jeeves:m7-release` has image ID `sha256:c740759ca9c4db45937a005e6b4c9b84fc71a2854023539ba9a33199a7765548`. UID 1000 booted with a fresh default volume, passed the health probe and served authenticated configuration. On K3s v1.34.3+k3s1 the control plane provisioned independent Secrets, PVCs, Deployments and Services. Each tenant refused the other tenant’s credential. Both configuration markers survived replacement of one tenant’s pod on its original volume.

The macOS Tauri bundle included the Runtime and native window helper. A fresh instance opened the actual Go gateway and exposed its account or workspace controls through macOS Accessibility. The desktop RPC smoke passed streaming, approval, read-only mode, interruption and restart. Distribution notarization was skipped.

Physical iPhone hardware, external SMTP and Feishu recipients, and production cloud network policy, metering and high-availability takeover require their respective environments.
