# Cross-Module Integration & Architecture Acceptance Tests

> Chinese twin: [testing.zh.md](testing.zh.md)

## Scope

Cross-module end-to-end integration smokes and the Architecture 2.0 acceptance suite:

- **Independent Core acceptance**: `cargo test -p jeeves-reconciliation-agent` covers autonomous, deterministic and hybrid execution, live policy checks, approval fencing, restart, receiver reconciliation and mandatory verification.
- **Process and runtime smokes**: Live runtime, gateway, recovery, web, and channel smoke drivers live in [../scripts/](../scripts).
- **Deterministic & replay evals**: Release-gate scripted suites live under [../evaluation/evals/](../evaluation/evals).
