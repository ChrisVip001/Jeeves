# 如何评测 Jeeves

[English](evaluation.md) · **简体中文** · [文档](README.zh.md) · [历史实验](evaluation-history.zh.md)

先明确要回答的问题。命令能否可靠执行、模型会不会选对命令、最终补丁是否正确，需要分别验证。

## 最新的 General 回归

[候选版与历史组合版的六题对照](../evals/cross-agent/studies/harness-v1/README.zh.md)中，独立通过从 4 题升至 5 题，正常交付从 4 题降至 3 题。重读减少，单次交付开销增加。[升级计划](planning/harness.zh.md)列出每项改造的验收依据和未解决问题。

## 复现本地检查

[本地演练](rehearsal.zh.md)覆盖共享循环、命令中断、提醒和模拟设备回执。运行[能力评测](../evals/capabilities/README.zh.md)前请构建两个命令行程序，确保 Personal 用例也会执行。默认套件使用本机模拟模型，无需厂商密钥。

```sh
just check-harness
python3 -B evals/capabilities/run.py --suite harness --out "$(mktemp -d)"
```

先看报告中的**适用用例数**。完整套件共 21 项。Harness 子集的 14 项覆盖三种请求历史、窗口配置、摘要请求、中断回执、建议去重、上下文编辑、五类交付和修改后回复丢失。其余用例覆盖技能、MCP、记忆、会话隔离和偏好遗忘。模拟回复用于检查请求和执行路径，真实模型的决策能力需另行测量。

## 检查交互界面

在仓库根目录运行，使用 Node.js 22.12 及以上版本和 npm。可选的浏览器工具安装在仓库之外。`mktemp` 之后的两条命令会下载依赖。

```sh
tools=$(mktemp -d)
npm install --prefix "$tools" playwright
"$tools/node_modules/.bin/playwright" install chromium
JEEVES_TEST_PLAYWRIGHT="$tools/node_modules/playwright" just check-ui
```

若已有配套的 Playwright 和 Chromium，可跳过下载。只需将 `JEEVES_TEST_PLAYWRIGHT` 指向该包的绝对路径。未指定时沿用 Node 默认查找方式，仓库中的旧包可能优先于外部工具。

[工作台测试](../clients/desktop/tests/general-ui.cjs)从提交请求走到文件实际变更、查看差异和验证恢复，同时检查窄屏布局、命令中断和消息排队。[登录测试](../clients/desktop/tests/general-auth.cjs)使用本机模拟认证服务。真实厂商连接、账号权限和操作系统打包需要分别验证。

## 阅读历史证据

| 想回答的问题 | 去哪里找 | 如何解读 |
|---|---|---|
| 公开报告与冻结输入是否一致 | [跨 Agent 标准](../evals/cross-agent/README.zh.md) · [真实入口](../evals/cross-agent/studies/entry-v1/README.zh.md) · [复杂任务](../evals/cross-agent/studies/complex-v1/README.zh.md) | 校验清单、题集锁和汇总数字。 |
| 补丁是否正确，任务是否交付 | [六道仓库题回归](../evals/cross-agent/studies/reliability/README.zh.md) · [分步进展](../evals/studies/repository-progress/README.zh.md) | 补丁可能通过验收，但会话在交付前结束。 |
| 时间和 token 花在了哪里 | [决策轨迹](../evals/studies/decision-traces/README.zh.md) · [执行效率](../evals/studies/execution-efficiency/README.zh.md) · [五款 Agent 对比](../evals/studies/five-agents/README.zh.md) | 先对齐模型、任务、工具链、环境和计量规则。 |
| 设计为什么发生变化 | [早期实验与拟议门槛](evaluation-history.zh.md) | 旧名称和执行路径对应当时测的构建。 |

```sh
python3 -B evals/cross-agent/bench.py validate
python3 -B evals/cross-agent/bench.py stats
```

这两条命令只复核现有数据，不启动 Agent。历史上的一次[复杂任务对照](../evals/cross-agent/studies/complex-v1/README.zh.md)中，General 通过了全部六道夹具题。在[真实仓库回归](../evals/cross-agent/studies/reliability/README.zh.md)中，它交付了六道中的两道。题目和评分口径不同，不能用一个数字代替另一个。两组数据都不能代表 0.2.0 的新一轮模型成绩。

## 报告新实验

记录提交、可执行文件摘要、厂商与模型、题目版本、环境、启用的能力和评分规则。分别报告已尝试、受阻、独立验收通过和交付的任务数。计算每次成功交付的请求、时间和 token 时计入失败成本。缓存输入已包含在总输入中。凡是用于调优的题都归入回归集。

真实模型可能产生费用，Agent 也会执行命令。请使用一次性环境、明确费用上限，只提供目标厂商需要的凭据。妥善保管原始对话和登录材料，只共享脱敏后可复核的观察。详见[安全说明](../SECURITY.zh.md)。
