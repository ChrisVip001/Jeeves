# 如何评测 Jeeves

[English](evaluation.md) · **简体中文** · [文档](README.zh.md) · [历史实验](evaluation-history.zh.md)

先明确要回答的问题。命令能否可靠执行、模型会不会选对命令、最终补丁是否正确，需要分别验证。

## 最新的 Jeeves 工作台回归

后续 DeepSeek Flash 六道公开仓库题统一对照 [2026-12-21 四组 CLI 基线](../evals/cross-agent/studies/flash-paired-20261221/README.zh.md) 中的 `jeeves-after`（`66c8eb21`）。六题交付五题，55 次请求，50 次工具启动，403,876 Token，178.211 秒。保留六题全集和逐题结果，四组共同交付的四题仅用于诊断耗时。

[P0 到 P3 候选实测](../evals/cross-agent/studies/flash-p0-p3-20261221/README.zh.md)分别报告六题、固定四题、中间修改的独立验收与离线启动开销。继续以上述基线为准。

### 取舍后的离线复测

当前工作台恢复了基线的指令和 Bash 描述。[32 次离线测试](../evals/cross-agent/studies/flash-selection-20261221/local.csv)沿用[原来的八条固定命令](../evals/cross-agent/studies/flash-selection-20261221/protocol.json)，由本地模拟服务逐次返回回复。两版 CLI 交替先后，每题每版四个独立工作区，表中为秒数中位数。替换临时目录后，同题首请求逐字节一致。[校验脚本](../evals/cross-agent/studies/flash-selection-20261221/verify.py)检查配对、首请求指纹和计时。此处仅衡量本地执行，上一轮真实模型成绩属于取舍前的候选版。

| 工作区 | 基线首请求 | 当前首请求 | 基线总耗时 | 当前总耗时 |
|---|---:|---:|---:|---:|
| pytest 10081 | 0.454 | 0.047 | 0.623 | 0.402 |
| Django 11133 | 5.075 | 0.052 | 5.665 | 2.286 |
| Django 11119 | 4.981 | 0.070 | 5.521 | 2.209 |
| SymPy 13647 | 1.234 | 0.058 | 1.473 | 0.956 |

[工作台回归档案](evaluation-history.zh.md#最新的-jeeves-工作台回归)集中记录 12 月 20 日的运行、配对比较和研究原文。实际交付、独立验收和离线回放分别统计。

### 精确替换和搜索预览的离线对照

基线为 `738a2f00`。使用同一批公开仓库、发布构建和固定回复，核对实际发给模型的回执。六份搜索结果都保留了全部 1,598 个位置。完整匹配行从 534 增至 611，回执总量从 52,042 增至 54,444 字节。新增正文集中在两个长列表中。按文件和行号核对，落在参考补丁原文范围内的匹配行共四行，两版都已显示。另将六份已知参考补丁转成九组原文与替换文本，每份文件执行一次 [`replace`](../jeeves/src/workbench/replace.rs)。逐字一致，六个目标检查和 257 项回归通过。这里提供了正确改法，无法据此推算模型的交付率或节省的请求数。

每个规模交替运行七对冷启动，从启动 CLI 计时到本地服务收到首个请求，取中位数。8 个 4 KiB 文件时从 102.59 降至 67.31 毫秒，9,000 个文件时从 5.20 变为 5.16 秒。这组数据测于首请求与快照并行、首次 Git 对象预打包之前。

## 复现本地检查

[本地演练](rehearsal.zh.md)覆盖命令中断、提醒和模拟设备回执。运行[能力评测](../evals/capabilities/README.zh.md)前请构建 `jeeves`（`cargo build -p jeeves-cli --bin jeeves`），偏好用例通过 `jeeves follow` 运行。默认套件使用本机模拟模型，无需厂商密钥。

```sh
just check-harness
python3 -B evals/capabilities/run.py --suite harness --out "$(mktemp -d)"
```

先看报告中的**适用用例数**。完整套件共 25 项。Harness 子集的 18 项覆盖三种请求历史、窗口配置、摘要请求、中断回执、建议去重、上下文编辑、搜索预览、精确替换、命令环境与耗时、成组调用、五类交付和修改后回复丢失。其余用例覆盖技能、MCP、记忆、会话隔离和偏好遗忘。模拟回复用于检查请求和执行路径，真实模型的决策能力需另行测量。

## 检查交互界面

在仓库根目录运行，使用 Node.js 22.12 及以上版本和 npm。可选的浏览器工具安装在仓库之外。`mktemp` 之后的两条命令会下载依赖。

```sh
tools=$(mktemp -d)
npm install --prefix "$tools" playwright
"$tools/node_modules/.bin/playwright" install chromium
JEEVES_TEST_PLAYWRIGHT="$tools/node_modules/playwright" just check-ui
```

若已有配套的 Playwright 和 Chromium，可跳过下载。只需将 `JEEVES_TEST_PLAYWRIGHT` 指向该包的绝对路径。未指定时沿用 Node 默认查找方式，仓库中的旧包可能优先于外部工具。

[工作台测试](../clients/web/tests/general-ui.cjs)从提交请求走到文件实际变更、查看差异和验证恢复，同时检查窄屏布局、命令中断和消息排队。[登录测试](../clients/web/tests/general-auth.cjs)使用本机模拟认证服务。真实厂商连接、账号权限和操作系统打包需要分别验证。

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

这两条命令只复核现有数据，不启动 Agent。历史上的一次[复杂任务对照](../evals/cross-agent/studies/complex-v1/README.zh.md)中，Jeeves 工作台通过了全部六道夹具题。在[真实仓库回归](../evals/cross-agent/studies/reliability/README.zh.md)中，它交付了六道中的两道。题目和评分口径不同，不能用一个数字代替另一个。两组数据都不能代表 0.2.0 的新一轮模型成绩。

## 报告新实验

在 DeepSeek 评测中，`entry-v1` 和 `complex-v1` 对 Jeeves、FreeHand 和 Pi 显式请求 `medium`。汇总的 `requested_cli_effort` 仅表示命令行参数，跨产品对比还需核对实际请求。公开题的 [Flash 计量器](../evals/studies/decision-points/flash_trial.py)只在工具定义和全部旧消息都相同时复用上次实测输入量来预留空间。新增内容按编码字节保守估算，另留 1,024 token。前缀变化就按完整请求预留。每次均按厂商上报量全额累计，输入上限仍为 192,000 token。历史协议和报告沿用原口径。

[离线验收](../evals/studies/decision-points/observed_trial.py)在进程结束后判断首个范围内补丁是否通过（`first_edit_verified`）。`after_first_pass` 统计首次通过后收到的回复、提出的调用和 token，包含最终答复及后续改坏的情况。未通过时此项为空。被拦截或未收到回复的请求单列。

记录提交、可执行文件摘要、厂商与模型、题目版本、环境、启用的能力和评分规则。分别报告已尝试、受阻、独立验收通过和交付的任务数。计算每次成功交付的请求、时间和 token 时计入失败成本。缓存输入已包含在总输入中。凡是用于调优的题都归入回归集。

真实模型可能产生费用，Agent 也会执行命令。请使用一次性环境、明确费用上限，只提供目标厂商需要的凭据。妥善保管原始对话和登录材料，只共享脱敏后可复核的观察。详见[安全说明](../SECURITY.zh.md)。
