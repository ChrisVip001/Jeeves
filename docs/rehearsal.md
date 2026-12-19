# Local walkthrough

**English** · [简体中文](rehearsal.zh.md) · [Docs](README.md) · [Evaluation](evaluation.md)

These exercises use a scripted model, a local account and simulated device evidence. No provider credentials are required. Use a checkout on macOS or Linux with Rust 1.100+, Git and Bash. The first build downloads dependencies. Start each section at the repository root.

## Match calls to results

```sh
cargo run --locked -p agent-kernel --example minimal
```

The [inventory example](../examples/minimal.rs) prints `84 units`. Look at `Snapshot::dispatch`. It returns two observations in reverse order. The model receives them matched to the original calls. Try returning the same ID twice in a scratch copy and inspect how the [kernel](../kernel/src/loop.rs) handles incomplete evidence.

## Inspect history and delivery

```sh
just check-harness
cargo test --locked -p agent-local --test general an_answer_is_not_a_check
cargo test --locked -p agent-local --test general no_text_and_lost_snapshots
```

Inspect `evals/capabilities/.runs/latest/summary.json` for early receipts in request nine and duplicate effects after overflow. Five delivery cases cover expected contents, extra files and stale checks. The other two tests cover failed commands, blank replies and missing snapshots. No provider credentials are required.

## Interrupt a command

```sh
cargo test --locked -p agent-local --test general uncertain_interrupt_requires_review_across_restart
cargo test --locked -p agent-local --test general one_bash_schema_accepts_multiple_calls_in_one_decision
cargo test --locked -p agent-cli --test general
```

Check that each filter selects a test. The [host tests](../hosts/local/tests/general.rs) exercise a restart with an unresolved command and several calls in one reply. The [CLI test](../clients/cli/tests/general.rs) starts local servers in a temporary workspace. Allow loopback networking. A command might have changed files before it was interrupted. Inspect them before resuming or retrying.

## Reschedule a reminder

```sh
cargo build --locked -p agent-cli --bin agent-personal
p=target/debug/agent-personal
account="$(mktemp -d)/account.json"
"$p" init "$account"
"$p" remind "$account" note "Review the patch" request 6 3
"$p" reschedule "$account" note 1 8 4
"$p" next "$account"
"$p" tick "$account" 8
"$p" tick "$account" 8
```

Time advances in UTC minutes. The first reminder is due at minute 6. At minute 4, revision 1 moves to minute 8. `next` prints `8`. Both final snapshots contain **one** inbox entry, for revision **2**. A local receipt confirms a write to this file. No external message is sent. Keep the account file and its lock together.

## Challenge a device receipt

```sh
cargo test --locked -p agent-robot --test receipt
cargo test --locked -p agent-physical --test lockout
```

[Receipt tests](../agents/robot/tests/receipt.rs) exercise conflicting evidence and mismatched scope. [Lockout](../environments/physical/tests/lockout.rs) checks that a complete review still cannot enable hardware. There is no physical driver to configure.

## Check the workspace

Install the developer prerequisites in [Contributing](../CONTRIBUTING.md). With dependencies cached, run the following locally.

```sh
just check
just smoke-native
just rehearse
python3 -B evals/cross-agent/bench.py validate
```

`smoke-native` tests bounded previews, command cancellation, credential handling and log failures in local Bash. It uses Cargo offline. For UI coverage, see [browser checks](evaluation.md#exercise-the-interface). To try a provider, use the [local guide](local-execution.md).
