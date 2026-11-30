# Jeeves App-Server 拆解与模块边界设计

[English](app-server-decomposition.md) | 简体中文

本文档定义如何将 `applications/engine-server`（`jeeves-app-server`）拆解为薄 JSON-RPC 宿主，使其与 [architecture.zh.md](../architecture.zh.md) 以及 `Codex app-server`、`OpenCode`、`pi` 的分层原则保持一致。

**状态。** 阶段 1 与阶段 2 已在 `codex/architecture-2-execution` 落地。端宿主（任务浏览器、所选 Mac 窗口、配对设备与审批推送）位于 `hosts/`，不再接收 `&Server`；`image_meta` 已在 `jeeves-provider`。110 个 RPC 方法全部经 `rpc/` 下的域薄文件路由，每个文件不超过 150 行，只做解析—调用—响应。`Server` 由 `server/context.rs` 的 `EngineHandles`、`SessionControls`、`HostConfig` 组成；模型、能力与连接器处理器已改为只接收所需切片的领域函数，仅在 CLI 仍需处保留薄委托。所有生产 SQL 语句均已在 `jeeves-state` 中，只有测试夹具自行建行。阶段 3b–3d 已落地：完成回执投递、周期职责与常驻调度器已迁入 `applications/assistant`，并通过 `AssistantExtension` 配合窄化的 `AssistantHost`/`EventOutlet` 注入挂载。`assistant` Cargo feature 默认开启；使用 `--no-default-features` 时，`engine/*`、`applications/engine-local` 与无头 `applications/engine-server`（Session/Turn/Task/Memory JSON-RPC）均可在不链接产品 crate 的情况下编译。由助理 feature 控制的主聊天交互、文档交付与待审批辅助模块仍留在 `applications/engine-server`，是阶段 3 的剩余迁移。阶段 4 已开始：`jobs.rs`、`jobs_buffer.rs`、`jobs_worktree.rs`、`job_delivery.rs` 及其测试已迁入 `jeeves-runtime`，宿主仅注入不透明的 execution-owner 句柄；`approval.rs` 也已迁入 `jeeves-runtime`，并通过注入的审批出口与推送 trait 与宿主交互；随后 `agents_md.rs` 与 `ledger_writer.rs` 也完成下沉；`subagent.rs` 现在位于 `jeeves-harness`，通过 `SubagentHost` 注入工具组装与提示词文本。回合内的能力线推导、附件加载与会话命名（`turn_capability.rs`、`turn_attachments.rs`、`turn_title.rs`）已迁入 `jeeves-runtime`；调用方传 home 路径或 `Chat` 句柄，不再传 `&Server`。通用编码工作树创建与 Git 检查点机制（`task_worktree.rs`、`task_git.rs`）也已迁入 `jeeves-runtime`；宿主只保留任务锁、协议视图与事件发布。会话策略说明、权限视图与审批代理装配也已迁入 `jeeves_runtime::permissions`；宿主只保留权限变更的副作用。启动恢复的时长解析与展示（`resume_timing.rs`）也已迁入 `jeeves-runtime`；检查点驱动的 `resume.rs` 编排仍由宿主持有。阶段 4i 将单写事件帧与 `EventOutlet` 契约、回合上下文与中断辅助、历史加载与折叠、提示词装配及共享上下文预算迁入 `jeeves-runtime`；宿主用已有状态切片实现 `TurnStores`。阶段 4j 将通用任务文件、复核快照、工作区根目录、渠道通知、人工核对与编码集成下沉到 `TaskHost`。阶段 4k 将普通对话操作、任务输入、回合验收执行器、失败收尾、任务结算、共享 `FinishedTurn` 结构及纯生命周期辅助函数下沉到 `TaskInputHost`/`SettlementHost` 之后。按同一“非测试文件行数”口径，`f582f26` 时 `applications/engine-server/src/` 为 19,142 行。阶段 4l 将浏览器、桌面与审批推送宿主核心以及共享控制租约、任务绑定迁入 `jeeves-assistant`，服务端只保留 RPC 侧适配。阶段 4m 将任务准入/恢复守卫、Git 检查点机制、持久交接重建、后台派发与等待轮询下沉到扩展后的 `TaskHost`/`AssistantHost` 端口之后。阶段 4n 将完整回合执行迁入 `jeeves-harness`，通过 `TurnHost`/`TurnExecutionHost` 注入宿主能力；产品侧路由、回执、模型解析与研究能力检查仍由宿主提供。阶段 4o 将回合入口、首次执行、收尾、生命周期守卫及轮次驱动适配迁入同一端口之后。阶段 4p 将检查点对账与恢复迁入 `jeeves-harness`，宿主通过 `ResumeHost` 提供能力，工作台只保留启动门面。阶段 4q 将通用任务视图、历史查询与产物投影迁入 `jeeves-runtime::task_service`，人工任务生命周期命令仍留在宿主。阶段 4u 将后台记忆工作线程与记忆中心视图迁入 `jeeves-memory`，宿主端口只提供计量、所有权守卫与活动状态；阶段 4v 将连接器设置、MCP 工具开关与 OAuth 目标解析迁入 `jeeves-mcp`；阶段 4w 将工作台宿主、产品交互、任务生命周期与 RPC 路由迁入 `jeeves-assistant::workbench`。阶段 4w 将剩余宿主装配、主交互与任务生命周期迁入 `jeeves-assistant::workbench`。按域划分的 `rpc/` 路由随后回迁到 `applications/engine-server`，因此 JSON-RPC 宿主负责传输、路由与薄解析—调用—响应文件，`Server` 与产品实现仍位于 `jeeves-assistant::workbench`、engine crate 或 infrastructure crate。`applications/engine-server/src/` 的非测试 Rust 源码现为 1,706 行，每个路由文件均不超过 150 行。更广泛的宿主模块与双端宿主统一仍未完成。下文第 1–4 节描述的是起始基线与计划。

## 1. 现状基线与核心瓶颈

在 `codex/architecture-2-execution` 分支当前实测下，`applications/engine-server/src/` 包含 **189 个 Rust 文件、共 51,413 行代码**（生产代码 **28,807 行**，测试 **22,606 行**）。它目前并非薄传输宿主，而是一个被两处结构性瓶颈锁死的五层混合单体：

1. **`Server` 上帝对象（God Object）**（[lib.rs](../../applications/engine-server/src/lib.rs#L160-L271)）：持有 40+ 个字段，涵盖 SQLite 存储、模型路由表、MCP 实时状态、浏览器/桌面执行器、审批队列、运行中回合及后台 worker。由于几乎所有内部模块都直接传入 `&Server`，通用执行逻辑既无法被 `applications/engine-local` 复用，也无法脱离完整服务器单独测试。
2. **单文件巨型 RPC 分发器**（`dispatch.rs`（阶段 2 已拆入 `rpc/`））：1,163 行代码中集中处理 110 个 JSON-RPC 方法，将参数解析、SQL 直查与跨域业务分支全部内联在 `match` 分支里。

## 2. 模块归属与目标边界映射

当前 `applications/engine-server/src/` 中的全部生产模块可按职责精确归位到以下五个架构归属层：

| 当前 `engine-server` 内部模块 | 生产行数 | 目标架构归属 | 剥离方式 |
| --- | ---: | --- | --- |
| `turn/`（16 文件）、通用 `task/` 生命周期/worktree/review/dispatch/waits/inputs/operations（15 文件）、`jobs*`（4 文件）、`approval.rs`、`pending_approvals.rs`、`resume*`、`subagent.rs`、`ledger_writer.rs`、`agents_md.rs`、`control_lease.rs`、`completion_delivery.rs` | ~10,257 | `engine/runtime` 与 `engine/harness` | 将 `&Server` 入参替换为聚焦的小句柄（`TurnFrame`、`TaskStore`、`ApprovalBroker`、`SubagentHost`、`TurnPromptContributor`），让 `engine-local` 与 `engine-server` 共用同一套核心。 |
| `responsibility/` + `responsibility.rs`（17 文件）、`interaction/`（5 文件）、`task/document/`（4 文件）、`scheduler/` + `schedule_output.rs` + `wake.rs`（6 文件） | ~7,104 | `applications/assistant` | 将个人助理产品流程（周期职责、摘要报告、主对话委派、单文件交付审阅、本地定时 outbox）迁出，通过 `AssistantExtension` 挂载到服务宿主。 |
| `browser/`（7 文件）、`desktop/`（4 文件）、`approval_push/` + `devices.rs`（5 文件） | ~3,391 | `applications/engine-host` 或 `integrations/browser/` / `clients/` 下的独立执行器/设备模块 | 将浏览器进程托管、Mac 桌面窗口控制、VAPID Web Push 加密与设备配对抽离为可插拔的 `ExecutorHost` / RPC 扩展。 |
| `models.rs`、`route.rs`、`run_route.rs`、`memory_worker.rs`、`memory_center.rs`、`connector_*`（5 文件）、`capability.rs`、`mcp_renewal.rs`、`image_meta.rs` | ~3,320 | `infrastructure/providers`、`infrastructure/memory`、`infrastructure/connectors`、`infrastructure/mcp` | 将模型档案与并发路由、记忆后台 worker、连接器 OAuth/配置、MCP 续期等运维态逻辑从 `&Server` 解耦并下沉回各自 `infrastructure/` crate。 |
| `stdio.rs`、`lock.rs`、`rpc_error.rs`、`server/*` 宿主装配及 `dispatch.rs` | ~3,714（目标 **~1,500–2,000**） | `applications/engine-server` | 仅保留单实例文件锁、NDJSON stdio 传输、单写者通知出口、按域拆分的薄 `rpc/` 路由与宿主装配。 |

## 3. 目标 `jeeves-app-server` 结构与扩展契约

拆解完成后，`jeeves-app-server` 仅保留四类轻量职责：

```text
applications/engine-server/src/
├── lib.rs              # 轻量化 AppServer：只持 CoreHandles 与已注册的扩展句柄，不再做 40+ 字段上帝对象
├── transport/
│   ├── stdio.rs        # NDJSON stdio 帧读写
│   ├── events.rs       # 单写者通知与响应出口
│   ├── lock.rs         # state.db 排他进程锁
│   └── error.rs        # 协议 ErrorObject 映射
├── host/               # 配置与存储启动、EngineCore 装配、可选执行器与助理扩展挂载
└── rpc/                # 按域拆分的薄路由（每文件 80-150 行：反序列化 -> 调用服务 -> 序列化）
    ├── session.rs
    ├── turn.rs
    ├── task.rs
    ├── memory.rs
    ├── config_models.rs
    └── extensions.rs
```

为保持 `check_architecture.py` 守卫的严格单向依赖，跨层交互统一采用 Trait 注入：

* **引擎提示词与工具扩展钩子**：`TurnPromptContributor` 与 `ToolExtension` 允许 `applications/assistant` 和端执行器向回合注入上下文与工具，而 `engine/*` 无需依赖 `applications/assistant` 或 `capabilities/*`。
* **端执行器与设备扩展注册**：浏览器、Mac 桌面与 Web Push/设备宿主在启动时向服务端注册各自的工具适配器与 JSON-RPC 路由处理器。
* **领域测试随模块迁移**：`models_tests.rs`、`jobs_tests.rs`、`approval_tests.rs`、`responsibility/tests.rs` 等单元测试随所属业务与基础设施模块一起迁走，不再堆积在 `applications/engine-server/src/` 中。

## 4. 四阶段渐进实施路线与验收门禁

每个阶段结束时，工作区必须保持 `cargo fmt`、`cargo clippy --workspace --all-targets -- -D warnings`、`check_architecture.py`、`cargo test --workspace`、`jeeves eval` 与 `jeeves eval --replay` 全部通过。

### 阶段 1：剥离端执行器并下沉基础设施管理态（先减 ~6,700 生产行）

* 将 `browser/`、`desktop/` 与 `approval_push/ + devices.rs` 从 `Server` 内部剥离为独立宿主模块或 crate，由 `Server` 仅持有轻量服务句柄。
* 将 `models.rs`、`route.rs`、`run_route.rs`、`memory_worker.rs`、`memory_center.rs`、`connector_*`、`capability.rs` 与 `mcp_renewal.rs` 去掉 `&Server` 入参，下沉回各自对应的 `infrastructure/*` crate。
* **阶段验收**：`Server` 不再内嵌浏览器/桌面进程管理及模型/连接器业务细节；全量测试与冒烟通过。

### 阶段 2：拆分 `Server` 上帝对象并分解 `dispatch.rs`

* 将 `Server` 剩余字段拆分为聚焦的子上下文（`EngineHandles`、`SessionControls`、`HostConfig`），使内部模块只接收其真正需要读写的状态切片。
* 将 `dispatch.rs`（1,163 行、110 个 RPC）按域拆分为 `rpc/` 下的薄路由文件，把内联 SQL 查询收归 `infrastructure/storage`（`jeeves-state`）或对应领域服务。
* **阶段验收**：每个 RPC 路由文件只做解析-调用-响应映射（<150 行/文件）；`just check` 全通过。

### 阶段 3：个人助理产品域迁入 `applications/assistant`（再减 ~7,100 生产行）

* 将 `responsibility/`、`responsibility.rs`、`interaction/`、`task/document/`、`scheduler/`、`schedule_output.rs` 与 `wake.rs`（连同对应单测）迁入 `applications/assistant`（或助理产品子包）。
* 启动时通过 `AssistantExtension` 契约将助理路由与能力挂载到服务宿主。
* **阶段验收**：关闭或移除 `applications/assistant` 后，`engine/*`、`applications/engine-local` 与无头 `applications/engine-server`（Session/Turn/Task/Memory JSON-RPC）仍可独立编译并通过引擎测试。

本阶段已落地：`schedule_output.rs`、`wake.rs`、`completion_delivery.rs`、`responsibility/`、`connector_settings/publish.rs` 与 `scheduler/`。`AssistantExtension` 拥有职责 RPC 与调度器启动，`AssistantHost`/`EventOutlet` 承载宿主切片。剩余：`interaction/`、`task/document/` 与 `pending_approvals.rs` 仍由默认开启的 `assistant` feature 控制，关闭时使用无头回退实现。

### 阶段 4：通用 Turn/Task/Jobs 下沉 `engine/` 并统一双端宿主（再减 ~10,000 生产行）

* 将 `turn/` 编排（历史折叠、压缩、模型回退、Checkpoint/Settlement 接线）、通用 `task/` 生命周期/工作树/等待与对账逻辑、`jobs*`、`subagent.rs` 与 `approval.rs` 下沉至 `engine/runtime` 和 `engine/harness`。
* 让 `applications/engine-local` 与 `applications/engine-server` 共用同一套底层回合/任务引擎；将 `evaluation/runner`（`jeeves-eval`）中纯引擎不变量的评测从 `jeeves-app-server` 解耦。
* **阶段验收**：`applications/engine-server` 收敛为 ~1,500–2,000 生产行的薄 JSON-RPC 宿主；`check_architecture.py` 强制锁定全仓单向分层边界。

已落地：后台任务注册表、有界环形缓冲、工作树证据采集、完成回执投递及其测试已迁入 `jeeves-runtime`。`applications/engine-server` 现在构造 runtime 的 `Jobs`，并注入类型擦除的 execution-owner 句柄，而不再把自己的 `DaemonLock` 类型借给引擎层。审批桥随后下沉，`ApprovalSink` 与 `ApprovalPush` 只承载它需要的宿主能力。项目指令发现与账本投影连同测试原样迁入。子代理循环迁入 `jeeves-harness`，`SubagentHost` 只提供宿主拥有的工具与提示词装配。后续切片又把回合能力/附件/标题支持、编码工作树与 Git 检查点机制、会话权限展示与审批代理装配、恢复时长辅助函数迁入 `jeeves-runtime`。阶段 4i 又下沉事件帧出口、回合上下文与中断辅助、历史加载与折叠、提示词装配及共享上下文预算；`TurnStores` 是这些切片的宿主 port。阶段 4j 又下沉通用任务文件服务、复核快照、工作区根目录、渠道通知与操作核对，宿主通过 `TaskHost` 提供状态能力。阶段 4k 又下沉对话操作核对、任务输入、回合验收、失败收尾、任务结算、共享 `FinishedTurn` 与纯生命周期辅助函数；`TaskInputHost` 与 `SettlementHost` 将产品钩子留在宿主。阶段 4n 增加 `TurnHost`/`TurnExecutionHost`，并将完整回合执行迁入 `jeeves-harness`。阶段 4o 下沉共享回合入口、首次执行、收尾、生命周期守卫与轮次驱动适配。阶段 4p 增加 `ResumeHost`，将检查点对账与恢复迁入 `jeeves-harness`。阶段 4q 增加 `TaskServiceHost`，将通用任务视图、历史查询与产物投影迁入 `jeeves-runtime::task_service`。

## 5. 迁移期间的不可变约束

1. **单一 `state.db` 归属权**：每个 `JEEVES_HOME` 在恢复前仍严格持有唯一 OS 进程文件锁（`lock.rs`）。
2. **协议单一定义**：所有跨语言线协议继续由 `protocol/`（`jeeves-protocol`）唯一定义，并通过 `write_schema.py --check` 校验。
3. **严格单向依赖**：`engine/*` 绝不依赖 `capabilities/*`、`applications/assistant`、`applications/ops` 或 `applications/engine-server`。
4. **禁止静默退化**：每个阶段都以 `check_architecture.py`、`clippy -D warnings`、`cargo test --workspace`、`jeeves eval` 与 `jeeves eval --replay` 全绿收口。
