# 跨模块集成与架构验收测试

> 英文对照：[testing.md](testing.md)

## Scope

跨模块端到端冒烟验证与架构 2.0 验收测试集合：

- **架构 2.0 六大验收场景**：[architecture_2_acceptance.rs](../applications/engine-local/tests/architecture_2_acceptance.rs) 验证独立引擎执行（`EngineSdk`）、`WorkflowHarness` 第二策略、`investment-research` 能力包、`HybridHarness` 混合策略、崩溃恢复与 `PrepareDrain` 以及企业级 `ApprovalGrant` / `Delivery` 隔离。
- **进程与运行时冒烟**：端到端运行时、网关、恢复、Web 与渠道冒烟脚本位于 [../scripts/](../scripts)。
- **确定性与回放评测**：发布门禁级脚本评测集位于 [../evaluation/evals/](../evaluation/evals)。
