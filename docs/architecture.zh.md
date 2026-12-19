# Jeeves 架构

[English](architecture.md) · **简体中文** · [文档总览](README.zh.md) · [Agent 使用指南](products.zh.md) · [本地运行](local-execution.zh.md)

最小的 Jeeves 程序只需要模型、环境和一段输入。模型决定下一步做什么，环境控制哪些动作可以执行。内核把每次调用与对应的观察结果配对，并在结果未知时等待。宿主决定保存哪些状态、如何授权，以及中断后怎样恢复。

## 薄 Harness 的边界

Jeeves 的目标是**薄 Harness**。从用户输入到模型看到下一条回执，凡是改变模型可见信息、可选动作或执行顺序的代码，都要一起审视。迁移目录不会减少干预。内核可以增加通用机制，只要它能消除重复编排，并让调用方更容易保证一致性。

- **模型选择下一步。** General 提供一个 `bash` 动作，一条回复可有多次调用。读什么、何时修改、如何验证、何时回答都由模型决定。
- **引擎维护事实。** 内核统一处理状态转换、调用配对和待确认状态。上下文模块生成请求视图。适配器保留厂商原生状态。环境和宿主落实授权，记录执行意图和回执，禁止自动重放结果未知的写入。
- **产品解释结果。** General 分开报告回答、改动和验证。Personal 保留授权与交办版本检查。Robot-use 依赖独立观察和停止确认。模型的文字不能替代这些证据。

评审时用相同输入对比实际请求、自动插入的模型调用、重复执行、回执丢失和每次完整交付成本。核对改动是否删掉了一个决策点，或让一份事实只由一个地方维护。详见[复审与实施验收](planning/harness.zh.md#薄-harness-复审)。

## 跟着一次决策读源码

在仓库根目录运行[库存示例](../examples/minimal.rs)。示例使用脚本模型和内存中的数据，无需账号和远程服务。

```sh
cargo run --locked -p agent-kernel --example minimal
```

1. 环境只声明 `lookup` 一个动作。模型在同一条回复里分别查询 `boxes` 和 `units`。
2. 内核先检查整组调用。环境收到请求后，故意倒序返回两个结果。
3. 内核按调用 ID 匹配结果并恢复原顺序。模型在下一次决策时计算 7 × 12。示例验证结果并打印 `84 units`。

**一次决策可以多次调用同一个动作。** 环境也可以不提供任何动作，Personal 的只读咨询就采用这种方式。[内核清单](../kernel/Cargo.toml)中的生产依赖只有 `serde_json` 和可选的 `serde`。

## 按改动目标找代码

| 想改什么 | 从哪里开始 | 这层负责什么 |
|---|---|---|
| 模型怎样进入下一步 | [内核循环](../kernel/src/loop.rs) · [状态](../kernel/src/state.rs) | 内存历史、待完成调用、观察结果、用量和结束状态 |
| 模型每次收到什么 | [上下文](../context/src/lib.rs) · [模型适配](../adapters/models/src/) | 从历史生成请求视图、处理流式响应、协议格式与厂商特有的回放字段 |
| 中断后怎样接续 | [协议](../protocol/src/) · [运行时](../runtime/src/) | 带版本的目标和委托、本地存储、租约、回执、调度与恢复 |
| 产品如何判断进展 | [General](../agents/general/src/) · [Personal](../agents/personal/src/) · [Robot](../agents/robot/src/) | 产品指令、会话元数据、交办、偏好和交接判定 |
| 动作在哪里执行 | [本地宿主](../hosts/local/src/) · [设备宿主](../hosts/device/src/lib.rs) | 装配产品、模型服务和环境。本机命令使用[数字环境](../environments/digital/src/)，设备任务使用[仿真环境](../environments/physical/src/) |
| 用户怎样操作 | [命令行与服务端](../clients/cli/src/) · [Web](../clients/web/) · [桌面端](../clients/desktop/) | 终端和非交互会话、本地 HTTP 与事件、浏览器界面、原生系统集成 |

[依赖规则](../scripts/layout.py)和[架构检查](../scripts/check_architecture.py)将具体模型厂商与环境的装配留在产品 crate 之外。General 可以在不启用 Personal 的情况下独立构建。

## 内核什么时候停下来

[`Agent::run`](../kernel/src/loop.rs) 在状态为 `Ready` 时持续推进。General 使用 `run_until` 在两次决策之间响应取消，环境在同一组命令之间再次检查。需要持久化整组决策与单条授权的宿主仍可使用 `decide`、`pending_group` 和 `accept`。恢复时先校验已完成的前缀，再执行下一条调用。

| 遇到的情况 | 内核如何处理 |
|---|---|
| 模型直接回答，没有发起调用 | 记录为 `Answered`。首次回复为空会报错，后续回复既无文本也无调用时返回 `NoText` |
| 一组调用中有一项无效 | 整组都不执行。若只有一次调用且参数不合格，环境可以向模型反馈原因，供下一步决策使用 |
| 环境返回 `Complete` | 按 ID 核对全部结果。ID 缺失、重复或不属于本组时，保留等待状态 |
| 无法确认动作是否生效 | `Pending` 让内核保持 `Waiting`。宿主必须先核对原调用，才能继续 |
| 已确认取消 | `Cancelled` 结束本次运行。仅发出取消请求，仍无法判定正在执行的动作是否生效 |

例如，测试命令失败并返回错误信息，模型仍能读到完整的执行结果，接着尝试修复。若写文件后丢失回执，修改可能已经落盘，此时重跑命令可能造成重复修改。

## 跟踪 General 的一轮执行

### 请求和命令执行

1. [`GeneralHost`](../hosts/local/src/general/turn.rs) 锁定会话，检查上次工作是否中断，解析模型连接，再按规范化路径锁定工作区。它可以恢复已保存的 `AgentState`，也可以开始新会话。
2. [指令装配](../hosts/local/src/general/instructions.rs)合并产品指令与受信任的项目内容。技能按名称列出简短描述和文件位置，正文按需读取。原生模式还可列出全局技能与 MCP 服务，通过 `bash` 调用 CLI。
3. [`EventModel`](../hosts/local/src/general/turn.rs) 附加图片并通过[上下文视图](../context/src/lib.rs)组装请求。窗口充足时保留原始回执。有压力时只缩短较早且能从日志找回的成功输出，保留最近一组、错误、配对与模型状态。若厂商拒绝超长请求且仍能缩短，先用较小视图重试一次。需要模型摘要时沿用已有的历史压缩，保留本轮调用、回执与新增输入。
4. [模型适配层](../adapters/models/src/)处理包括 DeepSeek 在内的 Chat Completions、OpenAI Responses 和 Anthropic Messages，保留 DeepSeek 的 `reasoning_content` 等协议回放字段。宿主流式发送文本和推理事件，在重置时撤回临时输出，并[分类记录](../hosts/local/src/general/usage.rs)重试、压缩、后续建议的消耗以及用量缺失的请求。
5. [`GeneralEnv`](../hosts/local/src/general_env.rs) 只提供 `bash`。[宿主](../hosts/local/src/general_shell.rs)按序执行调用，实时转发输出并分别记录完整日志。模型收到有长度上限的预览。[恢复日志](../hosts/local/src/general/recovery.rs)先写执行意图，再追加结果。存在未核实影响时暂停后续执行。
6. [General 产品](../agents/general/src/delivery.rs)从结构化回执统计成功、失败和未确认的命令。`completed` 只说明模型给出了回答。[宿主](../hosts/local/src/general/evidence.rs)在运行用户选择的检查前后核对工作区快照。

[配置](../hosts/local/src/general/config.rs)统一解析实际模型的窗口参数。[上下文编辑](../hosts/local/src/general/context.rs)通过内核修改完整交互，由[适配器](../adapters/models/src/history.rs)同步原生回放字段。摘要只读取当前模型上下文。[后续建议](../hosts/local/src/general/suggestions.rs)需要显式开启，按轮次去重，独立计量。

默认原生模式沿用用户权限与登录搜索路径。macOS 可在新建会话时显式选择隔离 Shell。模型连接和用户主动发起的宿主操作单独管理。详见[安全说明](../SECURITY.zh.md)和 [Harness 计划](planning/harness.zh.md)。

### 状态与恢复

| 记录 | 能回答什么问题 |
|---|---|
| [会话与检查点](../hosts/local/src/general/session.rs) | 保存了哪些对话、配置和历史？检查点可以复用不可变的历史前缀，直到上下文被编辑或压缩 |
| [命令日志](../hosts/local/src/general/recovery.rs) | `progress.json` 先保留第一条未确认意图，`progress.jsonl` 逐条追加结果和后续意图。两者一起备份。兼容旧式单文件记录，遇到未核实影响、缺失或损坏时暂停，禁止自动重放 |
| [Git 快照](../hosts/local/src/general_snapshot.rs) · [回退](../hosts/local/src/general/rewind.rs) | 哪些改动可检查或恢复？私有快照支持查看差异、选择性还原和三方合并，需要本机可用的 Git。快照会跳过生成目录、嵌套仓库和超过 1 MiB 的文件 |
| [Web 服务登记](../clients/cli/src/general_web.rs) | 桌面端可以复用哪个服务？`web-server.json` 保存当前服务的私有启动地址和进程 ID。它的生命周期与会话相互独立 |

[Web 服务](../clients/cli/src/general_web.rs)在本机回环地址提供共用界面，检查 API 凭据和请求来源，签发限定范围的只读票据，支持重连时回放带编号的会话事件。[桌面外壳](../clients/desktop/main.js)通过 `web --background` 启动或复用服务，定期访问 `/api/ping` 检查状态。[隔离的预加载脚本](../clients/desktop/preload.js)负责原生目录选择和读取剪贴板图片等操作。

## 扩展引擎

- **更换模型。** 实现 [`Model`](../kernel/src/model.rs)，用关联状态保存厂商特有的回放数据，通过 `Reply` 返回文本、调用和已上报的用量。
- **更换环境。** 实现 [`Environment`](../kernel/src/action.rs)。参数校验应无副作用，执行时再核实权限。无法确认结果时返回 `Pending`。空环境 `()` 只允许对话。
- **按需加入持久化执行。** [`Store`](../runtime/src/storage.rs) 依赖私有本地目录和遵守相同协议的进程。持久化文档与同目录的锁文件需要一并保留。[运行恢复](../runtime/src/recovery.rs)适用于绑定了目标、模型路由和环境版本的宿主。[委托](../runtime/src/delegation.rs)会核对已批准的消息、接收方、动作、输入、有效期和撤销情况。General 使用自己的命令日志来恢复本机 Shell 工作。

### 验证改动

```sh
just check-architecture
cargo test --locked -p agent-kernel --lib
cargo test --locked -p agent-local --lib lost_journal_or_unconfirmed_command_cannot_be_treated_as_idle
cargo check --locked -p agent-cli --no-default-features --bin agent-general
```

更多测试见[本地演练](rehearsal.zh.md)，完整检查流程见[贡献指南](../CONTRIBUTING.zh.md)。
