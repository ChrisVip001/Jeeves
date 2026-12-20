# Local walkthrough

**English** · [简体中文](rehearsal.zh.md) · [Docs](README.md) · [Evaluation](evaluation.md)

These exercises use a scripted model, a local account and simulated device evidence. No provider credentials are required. Use a checkout on macOS or Linux with Rust 1.100+, Git and Bash. The first build downloads dependencies. Start each section at the repository root.

## Match calls to results

```sh
cargo run --locked -p jeeves-kernel --example minimal
```

The [inventory example](../examples/minimal.rs) prints `84 units`. Look at `Snapshot::dispatch`. It returns two observations in reverse order. The model receives them matched to the original calls. Try returning the same ID twice in a scratch copy and inspect how the [kernel](../engine/kernel/src/loop.rs) handles incomplete evidence.

## Inspect history and delivery

```sh
just check-harness
cargo test --locked -p jeeves --test workbench an_answer_is_not_a_check
cargo test --locked -p jeeves --test workbench no_text_and_lost_snapshots
```

Inspect `evals/capabilities/.runs/latest/summary.json` for early receipts in request nine and duplicate effects after overflow. Five delivery cases cover expected contents, extra files and stale checks. The other two tests cover failed commands, blank replies and missing snapshots. No provider credentials are required.

## Interrupt a command

```sh
cargo test --locked -p jeeves --test workbench uncertain_interrupt_requires_review_across_restart
cargo test --locked -p jeeves --test workbench one_bash_schema_accepts_multiple_calls_in_one_decision
cargo test --locked -p jeeves-cli --test workbench
```

Check that each filter selects a test. The [host tests](../jeeves/tests/workbench.rs) exercise a restart with an unresolved command and several calls in one reply. The [CLI test](../clients/cli/tests/workbench.rs) starts local servers in a temporary workspace. Allow loopback networking. A command might have changed files before it was interrupted. Inspect them before resuming or retrying.


## Reschedule a reminder

Create a one-time reminder in **Follow-ups** and move it to a different time. Run `jeeves follow` to verify that `revision` and `due_at` updated for the same ID. Keep the local service running until the reminder is due. It should produce one check record. Refreshing the page or restarting the service should not post it again.

Run `cargo test --locked -p jeeves --lib pause_and_acknowledge_do_not_lose_or_repost_notices` to verify pausing, rescheduling and receipts.

## Challenge a device receipt

```sh
cargo test --locked -p jeeves-physical --test handoff
cargo test --locked -p jeeves-physical --test lockout
```

[Receipt tests](../environments/physical/tests/handoff.rs) exercise conflicting evidence and mismatched scope. [Lockout](../environments/physical/tests/lockout.rs) checks that a complete review still cannot enable hardware. There is no physical driver to configure.

## Check the workspace

Install the developer prerequisites in [Contributing](../CONTRIBUTING.md). With dependencies cached, run the following locally.

```sh
just check
just smoke-native
just rehearse
python3 -B evals/cross-agent/bench.py validate
```

`smoke-native` tests bounded previews, command cancellation, credential handling and log failures in local Bash. It uses Cargo offline. For UI coverage, see [browser checks](evaluation.md#exercise-the-interface). To try a provider, use the [local guide](local-execution.md).
