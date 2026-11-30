# Cross-Module Integration & Architecture Acceptance Tests

> Chinese twin: [testing.zh.md](testing.zh.md)

## Scope

Cross-module end-to-end integration smokes and the Architecture 2.0 acceptance suite:

- **Architecture 2.0 acceptance scenarios**: [architecture_2_acceptance.rs](../applications/engine-local/tests/architecture_2_acceptance.rs) exercises standalone Engine execution (`EngineSdk`), `WorkflowHarness`, the `investment-research` capability pack, mixed `HybridHarness` execution, crash recovery + `PrepareDrain`, and enterprise `ApprovalGrant` / `Delivery` isolation.
- **Process and runtime smokes**: Live runtime, gateway, recovery, web, and channel smoke drivers live in [../scripts/](../scripts).
- **Deterministic & replay evals**: Release-gate scripted suites live under [../evaluation/evals/](../evaluation/evals).
