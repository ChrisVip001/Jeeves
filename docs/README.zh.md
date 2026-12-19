# Jeeves 文档

[English](README.md) · **简体中文** · [项目首页](../README.zh.md) · [0.2.0 版本说明](../CHANGELOG.zh.md) · [执行改造计划](planning/harness.zh.md)

## 按目标选入口

| 我想做什么 | 从这里开始 | 可以验证什么 |
|---|---|---|
| 不用账号先试试 | [本地演练](rehearsal.zh.md) | 两次调用如何配对、提醒怎样改期、错误设备回执如何被拒绝 |
| 在自己的项目里工作 | [运行 General](local-execution.zh.md) | 连接模型、审阅差异、恢复会话 |
| 选择合适的 Agent | [产品指南](products.zh.md) | 各 Agent 现在能做什么，哪些能力还需要其他宿主 |
| 嵌入 Rust 引擎 | [技术架构](architecture.zh.md) | 从模型决策到执行再到结果返回，跟踪一次请求 |
| 复核评测结论 | [评测指南](evaluation.zh.md) | 重跑确定性检查，核对成绩背后的证据 |
| 参与开发 | [贡献指南](../CONTRIBUTING.zh.md) | 选择小改动、找到回归测试、提交拉取请求 |

## 执行第一条命令前

General 默认用本机账号权限执行命令。macOS 可在新会话中选择隔离 Shell。打开陌生项目前，请先阅读[安全说明](../SECURITY.zh.md)。[本地运行](local-execution.zh.md)列出权限范围、凭据、草稿、会话和快照的位置。

## 维护者入口

[工作区检查](../justfile) · [持续集成](../.github/workflows/ci.yml) · [依赖边界](../scripts/layout.py) · [历史实验](evaluation-history.zh.md) · [反馈问题](https://github.com/ChrisVip001/Jeeves/issues/new/choose)
