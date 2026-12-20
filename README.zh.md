![Jeeves](docs/assets/jeeves.svg)

[English](README.md) · **简体中文** · [项目文档](docs/README.zh.md) · [0.2.0 版本说明](CHANGELOG.zh.md) · [参与贡献](CONTRIBUTING.zh.md)

# Jeeves

**Jeeves 是一个基于 Rust 引擎的本地 Agent 工作台。** 你可以查看命令执行过程，对照对话审阅代码改动，再让 Jeeves 明天复查这份文件。切换到终端、浏览器或桌面端继续编程，都能沿用同一份本地会话。

[![构建与测试](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml) · [MIT 许可](LICENSE) · [安全说明](SECURITY.zh.md)

![Jeeves 工作台修复购物车计价问题、运行三项测试，在右侧展示一行代码的改动](docs/assets/general-zh.png)

*截图来自 Jeeves 工作台 0.2.0 的临时示例项目。演示模型按脚本给出命令，Jeeves 实际执行了修改和测试，并生成了差异视图。*

## 不用 API Key，先跑通内核

在 macOS 或 Linux 上准备好 Git 和 Rust 1.100 或更高版本。首次编译时 Cargo 会下载依赖。

```sh
git clone https://github.com/ChrisVip001/Jeeves.git
cd Jeeves
cargo run --locked -p jeeves-kernel --example minimal
```

预期输出 **`84 units`**。[示例](examples/minimal.rs)里的模型一次请求两个库存字段，环境故意按相反顺序返回。内核会先按调用 ID 将结果配对，再让模型继续。可以结合[本地演练](docs/rehearsal.zh.md)查看每一步。

## 用 Jeeves 完成一个编程任务

> [!WARNING]
> 默认的**原生 Shell** 使用你的账号权限，命令无需逐条审批。macOS 可在新建会话时选择隔离模式。宿主仍会将任务上下文和命令结果发给模型。请在虚拟机或容器里处理不可信项目。[了解执行边界](SECURITY.zh.md)

在仓库根目录构建 Jeeves，然后用临时项目打开浏览器工作台。

```sh
cargo build --locked --release -p jeeves-cli --bin jeeves
export PATH="$PWD/target/release:$PATH"
trial=$(mktemp -d)
(cd "$trial" && jeeves web)
```

1. 进入**设置 → 模型 → 添加连接**，选择服务商，确认新对话使用的默认连接。使用真实模型可能产生费用。
2. 核对工作目录，试着输入“写一个计算购物车总价的函数，给数量为零的情况加一条测试，然后运行测试。”
3. 展开执行详情和改动面板，查看差异和失败命令。可以手动输入你信任的检查命令，例如在对应项目中运行 `npm test`。检查结果关联本轮文件快照。
4. 在文件预览中选择**稍后检查**，核对版本并设置时间。之后在**跟进**里查看结果，回到原对话。本机服务运行时自动检查，重启后补查。按 Ctrl+C 停止前台服务。

| 接下来想做什么 | 在同一个终端的仓库根目录运行 |
|---|---|
| 在临时目录启动终端界面 | `jeeves --cwd "$trial"` |
| 继续这个目录里的上一次会话 | `(cd "$trial" && jeeves -c)` |
| 查看本地跟进和结果 | `jeeves follow` |
| 在脚本里执行一次任务 | `(cd "$trial" && jeeves -p "运行测试" --json)` |
| 从源码启动 Electron 桌面端 | `npm ci --prefix clients/desktop && npm --prefix clients/desktop run app` |

[本机运行指南](docs/local-execution.zh.md)介绍桌面构建环境、ChatGPT、Copilot、Vertex AI、API Key、模型选择、技能、MCP 和中断恢复。**0.2.0 以源码发布。** 构建桌面端还需准备 Node.js 22.12 或更高版本和 npm。

## 同一个内核，三种完成标准

[内核](engine/kernel/src/loop.rs)连接[模型](engine/kernel/src/model.rs)和[执行环境](engine/kernel/src/action.rs)。环境可以不提供动作，也可以只提供一个动作。模型能在一条回复里发起多次调用。宿主决定允许执行哪些操作、保留哪些证据。

| 能力 | 如何确认完成 | 从这里体验 |
|---|---|---|
| **工作台** · 编程工作台 | 模型只看到一个 `bash` 工具。你可以审阅差异、独立运行测试。 | [本机运行](docs/local-execution.zh.md) · [会话测试](jeeves/tests/workbench.rs) |
| **约定与记忆** · 持续跟进 | 调整提醒时间后，本地收件箱只收到一次新版提醒。 | [工作台指南](docs/products.zh.md) · [独立命令行](docs/rehearsal.zh.md#给提醒改期) |
| **交接核验** · 仿真 | 设备回执与原始交接任务匹配。真实硬件执行保持禁用。 | [回执测试](environments/physical/tests/handoff.rs) · [硬件锁定](environments/physical/tests/lockout.rs) |

[工作台指南](docs/products.zh.md)介绍如何安排每周复查，或在文件检查完成后发起模拟交接。也可以了解 [Jeeves 怎样持续跟进同一件事](docs/planning/unified-agent.zh.md)，或[沿源码跟踪一次模型决策](docs/architecture.zh.md)。要把内核嵌入自己的应用，可以从[最小示例](examples/minimal.rs)开始，先替换模型或执行环境中的一方。

## 一起改进 Jeeves

从一个可以复现的问题开始。命令中断后，会话能否安全继续？模型名称很长时，笔记本屏幕还能显示完整的设置项吗？其他人能否在没有你账号凭据的情况下复现结果？

- [运行本地检查](docs/rehearsal.zh.md)，或[查阅公开评测](docs/evaluation.zh.md)。报告标明所测版本，分别记录验收通过和实际交付。
- 查看 [Harness 升级计划](docs/planning/harness.zh.md)，了解 0.2.0 之后的八项改造与验收依据。
- [选择第一个贡献](CONTRIBUTING.zh.md)，或[提交 Issue](https://github.com/ChrisVip001/Jeeves/issues/new/choose)。欢迎使用中文或英文。
- 发现敏感问题，请走[私下报告流程](SECURITY.zh.md)。

Jeeves 采用 [MIT 许可](LICENSE)。[模型图标](clients/cli/assets/model-icons.LICENSE)和[文件图标](clients/web/file-icons.LICENSE)另有授权说明。
