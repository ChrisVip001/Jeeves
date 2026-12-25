# Jeeves 架构

[English](architecture.md) · **简体中文** · [文档总览](README.zh.md) · [Agent 使用指南](products.zh.md) · [本地运行](local-execution.zh.md)

最小的 Jeeves 程序只需要模型、环境和一段输入。模型决定下一步做什么，环境控制哪些动作可以执行。内核把每次调用与对应的观察结果配对，并在结果未知时等待。宿主决定保存哪些状态、如何授权，以及中断后怎样恢复。

## 薄 Harness 的边界

Jeeves 的目标是**薄 Harness**。从用户输入到模型看到下一条回执，凡是改变模型可见信息、可选动作或执行顺序的代码，都要一起审视。迁移目录不会减少干预。内核可以增加通用机制，只要它能消除重复编排，并让调用方更容易保证一致性。

- **模型选择下一步。** Jeeves 工作台提供一个 `bash` 动作，一条回复可有多次调用。读什么、何时修改、如何验证、何时回答都由模型决定。
- **引擎维护事实。** 内核统一处理状态转换、调用配对和待确认状态。上下文模块生成请求视图。适配器保留厂商原生状态。环境和宿主落实授权，记录执行意图和回执，禁止自动重放结果未知的写入。
- **Jeeves 各模块解释结果。** 工作台分开报告回答、改动和验证。约定模块核对授权与记录版本。交接核验依赖独立观察和停止确认。模型的文字不能替代这些证据。

评审时用相同输入对比实际请求、自动插入的模型调用、重复执行、回执丢失和每次完整交付成本。核对改动是否删掉了一个决策点，或让一份事实只由一个地方维护。详见[复审与实施验收](planning/harness.zh.md#薄-harness-复审)。

## 按改动目标找代码

| 想改什么 | 从哪里开始 | 这层负责什么 |
|---|---|---|
| 模型怎样进入下一步 | [内核循环](../engine/kernel/src/loop.rs) · [状态](../engine/kernel/src/state.rs) | 内存历史、待完成调用、观察结果、用量和结束状态 |
| 模型每次收到什么 | [上下文](../engine/kernel/src/context.rs) · [模型适配](../engine/models/src) | 从历史生成请求视图、处理流式响应、协议格式与厂商特有的回放字段 |
| 中断后怎样接续 | [运行时](../engine/runtime/src) | 带版本的目标和委托、本地存储、租约、回执与调度 |
| 产品如何判断进展 | [工作台](../jeeves/src/workbench) · [约定与记忆](../jeeves/src/commitments) · [交接核验](../environments/physical/src/handoff.rs) | 产品指令、会话元数据、交办、偏好和交接判定 |
| 动作在哪里执行 | [Jeeves 宿主与服务](../jeeves/src) · [设备宿主](../environments/physical/src/device/mod.rs) | 一个产品 crate 装配身份、任务、记忆和模型服务。本机命令使用[数字环境](../environments/digital/src/)，设备任务使用[仿真环境](../environments/physical/src/) |
| 用户怎样操作 | [命令行](../clients/cli/src/) · [Web](../clients/web/) · [桌面端](../clients/desktop/) | 产品之上的薄通道：终端和非交互会话、浏览器界面、原生系统集成 |

仓库按四层组织为七个 crate：`clients/` 是薄通道，`jeeves/` 是唯一的产品（身份、任务、记忆、约定、工作台、交接接线、宿主与服务，以及 `jeevesd` 服务进程），`engine/` 包含带上下文投影的内核、模型适配和运行时，`environments/` 包含数字 Shell 与物理仿真。[依赖规则](../scripts/layout.py)和[架构检查](../scripts/check_architecture.py)确保引擎不包含产品代码、客户端不直接装配模型厂商或环境。

## 一个事项跨环境接续

[跟进](../clients/web/follow.js)和 `jeeves follow` 共用[本地宿主](../jeeves/src/followups/mod.rs)。[交办](../jeeves/src/commitments/work.rs)保存目标版本、原会话引用、可选文件基线、约定和检查回执。单次文件检查结束后还能关联一次仿真交接。普通对话直接进入原来的执行路径。

产品层的 [`task.rs`](../jeeves/src/task.rs) 汇总事项，[`followups/`](../jeeves/src/followups) 处理跟进请求与后台执行，[`handoff.rs`](../jeeves/src/handoff.rs) 核对设备授权与回执。[`commitments/`](../jeeves/src/commitments) 管理本机账号和版本化调度规则，[`memory.rs`](../jeeves/src/memory.rs) 处理偏好的更新和共享。命令行与回环 API 共用一个跟进入口。

1. **观察和通知。** 启动 Web 服务后先补查，随后约每五秒由唯一的[事件处理器](../jeeves/src/followups/mod.rs)把到期的定时器和变化的文件写成持久化事件，再逐个处理。文件锁让第二个服务保持空闲。工作目录身份、文件路径和用户确认的版本决定读取范围，按路径逐级打开并拒绝链接。一次检查在同一事务内核对版本、读取单个文件、消费触发条件并写入本地发件箱。崩溃中断的事件会重新执行并再次核对版本，因此不会重复通知。检查失败时最多退避五分钟，不影响其他检查。每周执行由[调度器](../engine/runtime/src/scheduler.rs)合并错过的周期。关闭服务期间无法捕获已被还原的临时变化。
2. **授权后处理。** [后台处理](../jeeves/src/followups/response.rs)每个事件处理一次已批准的变化，排在待处理的检查之后。单条命令在独立副本运行，候选稿另用新副本验证。模型请求限定到审批时的提供商、地址、模型和推理设置，使用独立上下文，输出上限为 8,192 tokens。发送前持久化唯一一次准入。进程中断后无法确定费用时仍保留这条记录。事件可以重新执行，动作只会标为结果未知，不会重试。候选文本按摘要核验后单独读取。
3. **设备回执。** 产品层通过[仿真协议](../environments/physical/src/protocol.rs)装配[设备宿主](../environments/physical/src/device/simulation.rs)。观察前固化操作编号、包裹、目的地、到期时间、目标和文件版本。提交时再次核验观察记录。查询只针对原操作。交接完成与停止分别取决于设备证据。到达后在授权范围内对比原文件，结果不推断包裹内部状态。

[账本](../jeeves/src/commitments/ledger.rs)把账号、定时器、事件和发件箱保存在同一个 SQLite 数据库 `JEEVES_HOME/personal/account.db`。首次启动会导入旧的 `account.json`，并将其改名为 `account.json.migrated`。之后若数据库丢失，Jeeves 会报错，不会新建空账号。[事项记录](../jeeves/src/task.rs)和账号存放在一起，通过引用关联现有对话与跟进。候选稿和仿真回执也保存在该私有目录。所有者接口可以解析工作区引用。设备凭据只允许读取一个事项的状态，有效期和撤销都在账号事务内核对。远端客户端通过另行配置的加密隧道接入本机回环服务。会话与工作区继续由工作台管理。原生 Shell 有本机用户权限，处理不可信项目时需另行隔离。普通问答不读取个人偏好。详细范围见[统一工作台](planning/unified-agent.zh.md)。

[飞书渠道](../jeeves/src/service/feishu.rs)从投递表发送消息，投递记录与回执在同一事务中写入。每条消息有固定标识，一小时内重试不会重复显示。卡片答复先存为事件再确认。一次答复只尝试一次，会话先消费决定再执行，所以崩溃不会让已批准的命令重复执行。

## 内核什么时候停下来

[`Agent::run`](../engine/kernel/src/loop.rs) 在状态为 `Ready` 时持续推进。工作台使用 `run_until` 在两次决策之间响应取消，环境在同一组命令之间再次检查。需要持久化整组决策与单条授权的宿主仍可使用 `decide`、`pending_group` 和 `accept`。恢复时先校验已完成的前缀，再执行下一条调用。

| 遇到的情况 | 内核如何处理 |
|---|---|
| 模型直接回答，没有发起调用 | 记录为 `Answered`。首次回复为空会报错，后续回复既无文本也无调用时返回 `NoText` |
| 一组调用中有一项无效 | 整组都不执行。若只有一次调用且参数不合格，环境可以向模型反馈原因，供下一步决策使用 |
| 环境返回 `Complete` | 按 ID 核对全部结果。ID 缺失、重复或不属于本组时，保留等待状态 |
| 无法确认动作是否生效 | `Pending` 让内核保持 `Waiting`。宿主必须先核对原调用，才能继续 |
| 已确认取消 | `Cancelled` 结束本次运行。仅发出取消请求，仍无法判定正在执行的动作是否生效 |

例如，测试命令失败并返回错误信息，模型仍能读到完整的执行结果，接着尝试修复。若写文件后丢失回执，修改可能已经落盘，此时重跑命令可能造成重复修改。

### 执行前的人工决策

工作台仍只声明一个 `bash` 动作。普通参数为 `command`、可选的 `timeout_s` 和 `background`。单独的 `{"decision":{"kind":"clarify","prompt":"选择格式","options":["CSV","JSON"]}}` 或 `review` 请求不会启动进程。混合请求整组拒绝，全部调用 ID 都收到回执。宿主的薄策略直接执行常规工作区工作，只对关键动作暂停：对外或不可逆改动、工作区外操作、可能外发密钥，以及宿主无法归类的动态脚本。模型不能请求或授予审批。

[宿主](../jeeves/src/workbench/decision.rs)在执行首条命令前冻结整组调用。内核保留 `Waiting`，会话把待决策记录和原调用一起落盘，索引只记录请求编号。用户答复时重新取得会话写锁和工作区执行锁，核对请求、调用参数、目录身份、配置和钩子。批准和接受还须匹配快照。执行前先持久化消耗审批，再按原顺序写意图、执行和配对。用户显式选择后，宿主可在内存中为本会话记住一个关键类别和目标；工作目录、Shell、配置或钩子变化、分叉和重启都会忘记它。用户还可在 `approval-rules.json` 保存纯命令词前缀的允许规则，只匹配单条简单命令；拒绝规则、安全底线、每组确认模式和动态脚本仍优先。无人值守会话直接拒绝关键命令组并返回回执，不等待人工。每次发送模型请求前都会检查单会话 `max_cost_usd` 上限，成本未知或缺失时保守停止。丢失回执的 `Waiting` 没有可批准请求，不能自动重跑。拒绝可离线配对，恢复或分叉不会复制已用授权。

## 跟踪工作台的一轮执行

### 请求和命令执行

1. [`GeneralHost`](../jeeves/src/workbench/turn.rs) 锁定会话，检查上次工作是否中断，解析模型连接，再按规范化路径锁定工作区。它可以恢复已保存的 `AgentState`，也可以开始新会话。[本机服务](../jeeves/src/service/turns.rs)先占用会话，再确认请求已接受，并通过独立的事件流发送进展。网页和桌面端共用这条路径。
2. [指令装配](../jeeves/src/workbench/instructions.rs)将产品约定和受信任的项目内容组装成有名称、顺序固定的区段。扩展可以追加区段，或按名称原位替换。权限区段说明会话的 Shell 边界。技能按名称列出简短描述和文件位置，正文按需读取。技能目录在固定字符预算内始终保留每个名称和路径；完整描述超出预算时按剩余空间均匀缩短。原生模式还可列出全局技能与 MCP 服务，通过 `bash` 调用 CLI。
3. [`EventModel`](../jeeves/src/workbench/turn.rs) 附加图片并通过[上下文视图](../engine/kernel/src/context.rs)组装请求。窗口充足时保留原始回执。有压力时只缩短较早且能从日志找回的成功输出，保留最近一组、错误、配对与模型状态。若厂商拒绝超长请求且仍能缩短，先用较小视图重试一次。需要模型摘要时沿用已有的历史压缩，保留本轮调用、回执与新增输入。
4. [模型适配层](../engine/models/src)处理包括 DeepSeek 在内的 Chat Completions、OpenAI Responses 和 Anthropic Messages，保留 DeepSeek 的 `reasoning_content` 等协议回放字段。宿主流式发送文本和推理事件，在重置时撤回临时输出，并[分类记录](../jeeves/src/workbench/usage.rs)重试、压缩、后续建议的消耗以及用量缺失的请求。
5. [`GeneralEnv`](../jeeves/src/workbench/env.rs) 只提供 `bash`。[宿主](../jeeves/src/workbench/shell.rs)按序执行调用，实时转发输出并分别记录完整日志。模型收到有长度上限的预览。[恢复日志](../jeeves/src/workbench/recovery.rs)先写执行意图，再追加结果。存在未核实影响时暂停后续执行。
6. [工作台交付](../jeeves/src/workbench/delivery.rs)从结构化回执统计成功、失败和未确认的命令。`completed` 只说明模型给出了回答。[宿主](../jeeves/src/workbench/evidence.rs)在运行用户选择的检查前后核对工作区快照。

[配置](../jeeves/src/workbench/config.rs)统一解析实际模型的窗口参数。[上下文编辑](../jeeves/src/workbench/context.rs)通过内核修改完整交互，由[适配器](../engine/models/src/history.rs)同步原生回放字段。摘要只读取当前模型上下文。[后续建议](../jeeves/src/workbench/suggestions.rs)需要显式开启，按轮次去重，独立计量。

切换进度汇报从下一轮起只替换沟通区段。GPT‑6.2 及更新的 Responses 模型把工作约定和工作区区段放在第一条 `developer` 消息里，把沟通区段放进本轮的 `instructions` 字段，模型看到它时已读过可复用的历史。同一会话使用同一模型时，跨轮沿用缓存键。[OpenAI 提示缓存](https://developers.openai.com/api/docs/guides/prompt-caching)

DeepSeek Flash 的官方 Chat Completions 路径把工作约定及 Shell 权限放在第一条系统消息。当前受信任的项目说明、可用技能、MCP 服务和沟通规则放在最新用户输入之后、本轮助手回复和工具回执之前。宿主每轮按当前授权重建这条系统消息，会话历史只保存原有消息和回执。这样配置变化时，前面的历史仍可形成相同前缀。其他 DeepSeek 路径沿用首条系统消息。实际命中取决于厂商已保存的前缀。[DeepSeek 工具调用](https://api-docs.deepseek.com/zh-cn/guides/tool_calls/) · [DeepSeek 上下文缓存](https://api-docs.deepseek.com/zh-cn/guides/kv_cache/)

默认原生模式沿用用户权限与登录搜索路径。macOS 可在新建会话时显式选择隔离 Shell。模型连接和用户主动发起的宿主操作单独管理。详见[安全说明](../SECURITY.zh.md)和 [Harness 计划](planning/harness.zh.md)。

### 状态与恢复

| 记录 | 能回答什么问题 |
|---|---|
| [会话与检查点](../jeeves/src/workbench/session.rs) | 保存了哪些对话、配置和历史？检查点可以复用不可变的历史前缀，直到上下文被编辑或压缩 |
| [命令日志](../jeeves/src/workbench/recovery.rs) | `progress.json` 先保留第一条未确认意图，`progress.jsonl` 逐条追加结果和后续意图。两者一起备份。兼容旧式单文件记录，遇到未核实影响、缺失或损坏时暂停，禁止自动重放 |
| [Git 快照](../jeeves/src/workbench/snapshot.rs) · [回退](../jeeves/src/workbench/rewind.rs) | 哪些改动可检查或恢复？私有快照支持查看差异、选择性还原和三方合并，需要本机可用的 Git。快照会跳过生成目录、嵌套仓库和超过 1 MiB 的文件 |
| [Web 服务登记](../jeeves/src/service/mod.rs) | 桌面端可以复用哪个服务？`web-server.json` 保存当前服务的私有启动地址和进程 ID。它的生命周期与会话相互独立 |

[Web 服务](../jeeves/src/service/mod.rs)在本机回环地址提供共用界面，检查 API 凭据和请求来源，签发限定范围的只读票据，支持重连时回放带编号的会话事件。[桌面外壳](../clients/desktop/main.js)通过 `jeevesd --background` 启动或复用服务，定期访问 `/api/ping` 检查状态。[隔离的预加载脚本](../clients/desktop/preload.js)负责原生目录选择和读取剪贴板图片等操作。

[操作电脑](desktop-control.zh.md)在临时会话里复用当前 Responses 连接（固定使用 `gpt-6.1-terra`）或 DeepSeek 连接以及同一内核。[工作台](../jeeves/src/workbench/desktop/)只提供一个参数限定为 `desktop` 的 `bash` 动作。身份稳定、画面可用的单窗口使用 `none` 快速操作和 `low` 复核。其他范围使用 `low` 和 `medium`，其中无需复核的完整语音首轮可用 `none`。复核复用下一次判断。[模型适配器](../engine/models/src/responses.rs)负责授权后的提前建连、WebSocket、生成中的改口和 HTTP 回退。每次操作都要有当前视图。[单窗口采样](../clients/desktop/native/WindowMotion.swift)保留同一授权下的短时变化。[判断时的参考画面](../jeeves/src/workbench/desktop/motion.rs)只在一条指令内短时复用，不写入内核会话，旧编号不能投递操作。生成中的改口可以沿用上一版响应，只有通过校验的后继响应能产生动作。

[本机管道](../environments/digital/src/desktop.rs)连接[Mac 面板](../clients/desktop/native/)。服务端只能打开或重新显示面板。会话、模型和共享范围由本机绑定。[听写](../clients/desktop/native/Speech.swift)在音频回调中撤销旧操作，按用户选择发送稳定分句、完整指令，或等用户校对后再提交。每个分句最多允许一次判断。[指针采样](../clients/desktop/native/SpeechTimeline.swift)按语音时间对齐参考画面。原始音频只在本机处理。

[后台模式](../clients/desktop/native/WindowControl.swift)核对系统窗口与辅助功能控件的身份，只使用该窗口的控件，不发送全局键鼠事件。前台模式按当前范围复核焦点和画面。[本机检查](../clients/desktop/native/Review.swift)对高风险或不明确的后果要求单次确认。模型只能追加确认。[连续动作](../clients/desktop/native/Sequence.swift)先核对同一画面内的所有目标，每步检查接管和投递后的目标帧。[持续手势](../clients/desktop/native/Gesture.swift)按单调时钟投递。回执保留已确认的前缀，缺失回执时停止并要求重新打开后人工核对。

## 扩展引擎

- **更换模型。** 实现 [`Model`](../engine/kernel/src/model.rs)，用关联状态保存厂商特有的回放数据，通过 `Reply` 返回文本、调用和已上报的用量。
- **更换环境。** 实现 [`Environment`](../engine/kernel/src/action.rs)。参数校验应无副作用，执行时再核实权限。无法确认结果时返回 `Pending`。空环境 `()` 只允许对话。
- **按需加入持久化执行。** [`Store`](../engine/runtime/src/storage.rs) 依赖私有本地目录和遵守相同协议的进程。持久化文档与同目录的锁文件需要一并保留。[委托](../engine/runtime/src/delegation.rs)会核对已批准的消息、接收方、动作、输入、有效期和撤销情况。工作台使用自己的命令日志来恢复本机 Shell 工作。

### 验证改动

```sh
just check-architecture
cargo test --locked -p jeeves-kernel --lib
cargo test --locked -p jeeves --lib lost_journal_or_unconfirmed_command_cannot_be_treated_as_idle
cargo check --locked -p jeeves-cli --bin jeeves
```

更多测试见[本地演练](rehearsal.zh.md)，完整检查流程见[贡献指南](../CONTRIBUTING.zh.md)。
