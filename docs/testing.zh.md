# 跨模块集成与架构验收测试

> 英文对照：[testing.md](testing.md)

## Scope

跨模块端到端冒烟验证与架构 2.0 验收测试集合：

- **独立 Core 验收**运行 `cargo test -p jeeves-reconciliation-agent`，覆盖自主、确定性与混合执行，实时权限、审批绑定、重启、接收方对账与强制验证。
- **进程与运行时冒烟**：端到端运行时、网关、恢复、Web 与渠道冒烟脚本位于 [../scripts/](../scripts)。
- **确定性与回放评测**：发布门禁级脚本评测集位于 [../evaluation/evals/](../evaluation/evals)。
