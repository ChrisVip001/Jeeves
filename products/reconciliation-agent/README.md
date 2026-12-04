# Independent reconciliation Agent

This reference CLI links Core, strategy, profile and capability crates. It does not link any other Jeeves product or consume personal assistant state. It writes a local review report only, never updates a ledger or executes a financial transaction.

Supply two files mapping reference IDs to integer cents, for example `{"demo-A":100}` and `{"demo-A":104}`. Use a fresh state directory for each example.

```sh
cargo run -p jeeves-reconciliation-agent -- /tmp/review-demo submit run-1 hybrid expected.json observed.json
cargo run -p jeeves-reconciliation-agent -- /tmp/review-demo approve run-1 REVISION FINGERPRINT
cargo run -p jeeves-reconciliation-agent -- /tmp/review-demo drive run-1 hybrid expected.json observed.json
```

Use `cancel RUN` to close an open run. If a receiver outcome is unknown, reconcile it before closing.

Read the approval revision and fingerprint from the first response. It displays the exact report bytes and destination. Inspect `review.json` and run `events run-1` to see its audit record. `workflow` runs a deterministic comparison, `autonomous` decides the next operation from the observations, and `hybrid` takes the model branch only on differences. Without a model profile the investigation uses an explicitly scripted fixture. To exercise a configured user-owned provider, pass the model profile as the last argument to both `submit` and `drive`.

The reference CLI is intentionally single-owner and local. Other hosts authenticate principals themselves before they pass an owner ID to the Runtime. A reported unknown write does not mean failure. Read the receiver and use `reconcile RUN MODE EXPECTED OBSERVED FINGERPRINT [MODEL_PROFILE]` on the same state directory; the CLI verifies that the receiver contains the exact admitted bytes before recording evidence.
