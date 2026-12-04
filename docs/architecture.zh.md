# 技术架构

[English](architecture.md) | 简体中文

每个任务库有独立的 Runtime，处理日常对话与委托，包括需要分多次执行的任务。任务状态持久保存在所选宿主的 `JEEVES_HOME` 中。Runtime 调用已配置的模型服务，并把工具操作交给对应的执行器。
本文描述当前实现，目标以 [Jeeves 目标架构](architecture-target.zh.md) 为准。运行与配置见 [operations.md](operations.zh.md) 和
[configuration.md](configuration.zh.md)。逐层的实现教程在 `docs/internals/` 下。

## 设计原则

1. **Rust 持有逻辑与状态。** agent 循环、记忆、工具和 SQLite 状态库都在 Rust 里；
   crate 按职责拆分。
2. **协议只有一份定义。** `jeeves-protocol` 是跨语言契约的唯一来源：`ts-rs` 生成
   TypeScript，`schemars` 生成 JSON Schema，生成物入库。
3. **一个引擎，多个外壳。** `jeeves-app-server` 是个人工作台的 Runtime 宿主，负责组装策略和适配器。独立 Agent 可使用自己的宿主；同一个 `state.db` 只有一个执行 Runtime。记忆 MCP 可独立开库读写记忆。私网 HTTP API（`jeeves-ops`）把它作为子进程拉起，经 stdio 说换行分隔的 JSON-RPC；
   聊天网关通过 Runtime 的私网 HTTP 端点（`/api/gateway/rpc`）接入；本机 CLI 客户端（终端 REPL、`jeeves memory`、`jeeves schedule`）
   经仅属主可读写的 `<home>/runtime.sock`（权限 0600）连接常驻的 `jeeves runtime`，没有 Runtime 在运行时报错并提示启动方法；其余原生 CLI 命令在进程内嵌入同一个运行时。运行时在恢复前先对规范化的数据库路径加 OS 建议锁，所以同一数据库上的
   第二个执行运行时会明确失败。

平台差异只允许出现在壳与适配层：引擎里不许有 `#[cfg(target_os = …)]`、能力判断或状态。壳之间互不依赖是目标，现有产品依赖见[下文](#与目标架构的差距)。引擎里唯一的例外是 `check_architecture` 放行的两个 OS 能力适配
（`jeeves-config` 的凭证存储与 `jeeves-connector` 的 OAuth 浏览器）；新增例外需在 AGENTS.md 写明理由。
所有 WebView 前端放在 `products/web/` 下，共用 dashboard 的 `src/ui` 组件与生成的协议类型。将来的原生
移动端通过 FFI 复用同一个引擎与契约，而不是 Vue 组件：增加平台只增加壳，不增加引擎。

## 多租户

每个租户有一个工作区，按需启动 Rust Runtime。云入口将请求交给
[Go 统一网关](../platform/gateway/README.zh.md)，由网关处理用户账号、会话和 Runtime 路由。
私网中的 [Go 控制面](../platform/control-plane/README.zh.md)为每个租户协调一个 Pod 和一块持久卷，并计量平台模型用量。
聊天、事项、检查点、记忆和交付留在 Runtime 的 `JEEVES_HOME`。源码个人部署可通过 `just local-up`
在回环地址运行相同的网关和 Runtime。

托管部署的请求链路与相关服务如下。

```mermaid
flowchart LR
    User["浏览器或 iOS PWA"] --> Ingress["HTTPS 入口"]
    Ingress --> Gateway["Go 统一网关"]
    Gateway -->|已鉴权的工作区 API 和 SSE| Runtime["租户 Rust Runtime"]
    Gateway -->|查询或唤醒租户| Control["私网 Go 控制面"]
    Control -.->|创建或伸缩| Runtime
    Runtime -->|计量托管模型请求| Control
    Channel["渠道适配器"] <-->|Runtime 私网 API| Runtime
    Mac["已配对的 Mac 执行器"] <-->|配对与设备操作消息| Gateway
```

源码单机部署时，Go 网关默认监听回环地址的 8743 端口。Runtime 把系统分配的回环端口写入
`<home>/runtime-endpoint.json`，网关先验证 Runtime 实例，再携带服务凭据转发请求。
见 [Mac 与 Web 共用开发环境](operations.zh.md#mac-桌面应用)。

引擎侧供宿主依赖的几样东西：

* `GET /healthz` 返回 200 及 `status`、`version`、`protocolVersion`（一次有时限的
  `session/capabilities` 往返），否则 503。
* 容量上限：`JEEVES_MAX_TURNS` 在已有这么多个 turn 在跑时拒绝新 turn；`JEEVES_HOME_MAX_MB`
  在 home 目录超限时拒绝新 turn。两者为 0 即关闭；读取和清理仍可用。
* SIGTERM（容器运行时发的信号）会让运行中的 turn 最多排空 25 秒。

## 模块职责

Cargo、Go 和 npm 的工作区或模块配置都在仓库根目录。

| 源码目录 | 职责 |
| --- | --- |
| [platform/gateway/](../platform/gateway/README.zh.md) | Go 统一入口，负责登录、账号会话、工作区路由和设备配对，并提供 Web 构建产物。 |
| [platform/control-plane/](../platform/control-plane/README.zh.md) | 私网 Go 服务，负责租户实例、资源限制和托管模型计量。 |
| [platform/internal/cloudkit/](../platform/internal/cloudkit) | Go 服务共用的 HTTP、存储和 Runtime 端点代码。 |
| [core/](../core) · [execution/](../execution) · [profiles/](../profiles) · [capabilities/](../capabilities) · [products/](../products) | Rust 执行引擎、持久状态、能力包、工作台宿主（`engine-host`）、助手产品（`assistant`）、JSON-RPC 宿主（`app-server`）、私网 HTTP API（`ops`）、CLI 和评测运行器。 |
| [protocol/](../protocol) | Rust 协议类型、入库的 JSON Schema 和 TypeScript 绑定，以及共用的 TS 事件传输辅助代码。 |
| [products/web/](../products/web) · [products/desktop/](../products/desktop) | 浏览器与 iOS PWA 工作台，以及 Tauri Mac 设备客户端和源码开发外壳。 |
| [products/client/src/](../products/client/src) | `jeeves-client`：Rust 版 Runtime RPC 客户端（HTTP/SSE 连 `jeeves-ops`，stdio 连 `jeeves app-server`），由渠道和终端 REPL 共用。 |
| [products/channels/src/](../products/channels/src) | `jeeves-channels`：飞书、Telegram 适配器，经 `jeeves-client` 驱动 Runtime。 |
| [core/device-hosts/browser-worker/](../core/device-hosts/browser-worker) | 由 Runtime 启动和管理的任务浏览器执行器。 |

`products/app-server` 中的 JSON-RPC 宿主保留 `rpc/mod.rs` 与 `rpc/` 下的按域薄路由文件，`stdio.rs` 负责 NDJSON 传输帧，`lock.rs` 重导出 `jeeves_state::lock` 中 `state.db` 的建议锁。`Server` 与工作台宿主位于 `jeeves-engine-host`，产品功能位于 `jeeves-assistant`，其余由相应的 Core、执行或适配 crate 提供；路由只解析协议参数、调用这些模块并包装响应，不持有业务状态。HTTP 处理器在 `jeeves-ops/src/api/` 下，按资源分组。

## 与目标架构的差距

[**Jeeves 目标架构**](architecture-target.zh.md)是设计基准。本页的模块图和依赖图描述现有实现，不应反过来定义目标。目标是一套执行底座、多个执行模式、可组合的能力包和独立的产品入口。每个数据域（scope）拥有独立的 `JEEVES_HOME`、`state.db` 和执行 Runtime。共享 Runtime 指复用实现，不是多个产品、多个租户共用进程或数据库。

下表以架构拆分分支的实现为基线（远程提交 `ef49b8a`）。目录拆分或接口存在不等于已经迁移。

| 目标 | 当前做到哪一步 | 还要对齐的内容 |
| --- | --- | --- |
| **Core 与依赖方向** | 当前检查禁止 Core 与公共协议反向依赖上层，执行模式、能力包和 Profile 绑定代码只依赖 Core 契约。但这不等于已满足目标的 Core 内部顺序。 | 例如 `harness → runtime`、`tools → memory` 与目标顺序相反。应先拆出更底层的契约和窄端口，再反转依赖。Protocol 仍在仓库顶层，模型在 `core/provider`，安全、上下文、Planner 等仍分散在多个 crate 中。评测器在 `evaluation/runner`，目前依赖 `app-server`，需把通用评测框架与产品集成用例拆开。 |
| **State 与数据隔离** | 托管部署已按租户提供独立 Runtime 和持久卷。现有宿主用 `jeeves-state` 保存任务、运行、审批、操作和结算回执，并对同一数据库加执行锁。 | 盘点独立文档执行、能力数据、回执和文档、记忆等落盘路径，明确 State Engine 的权威记录和迁移边界。不能把已有单租户运行推断为 Profile 支持个人/租户两级记忆。该能力尚未闭环。 |
| **Security 与 Verification** | 现有会话权限、沙箱、审批和审计分散在 Runtime、工具及宿主。独立策略入口在派发前检查绑定的工具范围，并经 `ToolDispatcher::authorize` 授权。通用验证与研究证据检查已有实现。 | 收敛到统一的 `Security::authorize` 和审计入口，以真实授权为上限，Profile 只能收紧范围。独立入口使用单个 `VerifierContract`，尚不是按 Profile ID 组合通用及领域验证器的机制。 |
| **Runtime、Harness 与 Execution** | 当前有两条入口。个人聊天与独立通用任务复用 `Round::execute`，对账 Agent 走 `RuntimeEngine::submit/drive`。后者固定 Profile、策略、能力包、验证器及工具范围，由 `ExecutionStrategy::plan_step` 提议下一步，现阶段支持持久化的步数或工具调用上限。 | 两条路径共用部分任务、运行和回执存储，不等于已经统一运行语义。目标是由 Runtime 统一驱动 `ExecutionMode::advance`，模式经 `RunContext` 调用单回合 Harness。现有流程是代码组装的顺序节点，Hybrid 可走受限调查分支，仍缺数据化有向图、统一步骤状态和节点级目标、验收、时间/令牌预算。个人外部操作也尚未全部迁入 Hybrid。 |
| **Capabilities 与 Profiles** | 研究包已有版本与摘要绑定、证据授权；对账包实现了独立领域验证。`profiles/agent` 是 Rust 绑定原型，产品传入已经解析的模式、能力包、授权和验证器。 | 目标是 `capability.toml`、`CapabilityRegistry` 和纯数据的 `profiles/<id>.toml`。把解析、严格校验和绑定移到 Core Config，补齐显式命令优先、动态发现、`user > pack > builtin` 加载规则。覆盖只能替换获准的实现或配置，不得扩大已授权范围。按研究、编码、计算机操作、个人运维提取能力，其他行业包仍为预留。 |
| **Products 与独立验收** | 独立对账 Agent 不链接现有个人助理、`engine-host`、`engine-local` 或 `app-server`。个人链路仍有 `assistant → engine-host / engine-local`、`app-server → assistant / engine-host`、`cli → app-server` 等依赖，`AssistantExtension` 仍是该产品的挂载接口。Go 网关和控制面仍在 `platform/`。 | 将公共契约、客户端和运行端口从产品宿主中提取出来，让个人与专业 Agent 各自完成装配，不需要借用另一个产品。按目标收拢 Agent Server 的部署入口，迁路径时同步更新构建、部署和检查，不用改目录名代替解耦。 |

### 迁移顺序与验收

1. **先锁定运行契约，再调依赖。** 明确 `ExecutionMode`、`RunContext`、Security、Verifier 和状态归属。保持个人聊天入口，以及 iOS 任务只读与 Mac Cowork 共用任务内容。把当前边界测试与目标约束分开，待迁移的依赖不得被描述为已有保证。
2. **统一一条实际调用链。** 将个人开放任务与独立专业任务接到同一个 Runtime 契约上，再把工作流图、能力 manifest、纯数据 Profile 和单独的验证器接入。以个人外部操作与一个独立任务一起验收审批、执行、回读及结果未知时的核对，不允许因恢复而重跑外部写入。
3. **用编译和行为关闭差距。** 独立专业 Agent 的依赖树不得出现既有产品宿主，并要完成独立编译和跨进程运行。验收 Workflow 不调用模型、Hybrid 只给 Agent 步骤开放获准工具与预算、不同 scope 不共享状态、检查点恢复不重放已经确认的操作。当前对账样例已有编译和跨进程验证，但模型节点用的是脚本模型，不能视为目标架构、真实模型质量或全部生产链路已经验收。

## crate 依赖图

箭头表示 workspace 内的直接生产依赖，节点名省略共同的 `jeeves-` 前缀。架构检查读取锁定的 Cargo 元数据，并检查重命名、可选、平台限定、构建及测试依赖。

<!-- crate-graph:start -->
```text
kernel               → ∅
protocol-noop-macros → ∅
settings             → ∅
workspace            → ∅
config               → settings
profiles             → kernel
protocol             → protocol-noop-macros, settings
reconciliation       → kernel
state                → kernel, workspace
strategies           → kernel
client               → protocol
provider             → config, kernel, protocol
channels             → client, config, protocol
loop                 → kernel, provider, workspace
memory               → config, protocol, provider, state
tool-api             → kernel, protocol, provider, state, workspace
connector            → config, protocol, state, tool-api
device-hosts         → config, protocol, provider, state, tool-api
hooks                → tool-api
tools                → kernel, memory, protocol, provider, state, tool-api, workspace
mcp                  → config, connector, protocol, state, tool-api, workspace
verification         → kernel, protocol, state, tools, workspace
ops                  → channels, client, config, connector, mcp, memory, protocol
packs                → verification
research-pack        → kernel, protocol, state, tool-api, verification, workspace
runtime              → config, kernel, loop, memory, protocol, provider, state, tools, verification, workspace
harness              → config, hooks, kernel, loop, memory, protocol, provider, runtime, state, tools, verification
reconciliation-agent → kernel, profiles, provider, reconciliation, runtime, strategies
autonomous           → config, harness, hooks, kernel, loop, memory, protocol, provider, runtime, state, tools, verification
engine-local         → config, harness (optional), hooks (optional), kernel, loop (optional), mcp (optional), provider (optional), research-pack (optional), runtime (optional), state (optional), tools (optional), verification (optional)
engine-host          → autonomous, config, connector, device-hosts, harness, hooks, kernel, loop, mcp, memory, protocol, provider, runtime, state, tools, verification, workspace
assistant            → autonomous, config, connector, engine-host, engine-local, kernel, loop, mcp, memory, packs, protocol, provider, research-pack, runtime, state, tools, verification, workspace
app-server           → assistant (optional), config, engine-host, mcp, memory, protocol, state
eval-runner          → app-server, config, protocol, provider, state, tools
cli                  → app-server, client, config, connector, engine-local, eval-runner, mcp, memory, ops, protocol, provider, state, tools, workspace
```
<!-- crate-graph:end -->

能力卡与探测位于 `jeeves-mcp`；工作台只传入 `CapabilityHost` 切片，探测过程看不到完整宿主或其存储句柄。模型路由策略、模型档案管理与运行路由指纹位于 `jeeves-provider`，宿主通过 `RoutingHost` 与 `ModelAdminHost` 只传入设置、档案、目录、凭据与路由缓存切片。工作台定时、审批与用量视图位于 `jeeves-engine-host::admin`。Runtime 监管的边缘宿主（任务浏览器、选定的原生窗口、审批推送及其共用的控制权租约）位于 `jeeves-device-hosts`；`jeeves-engine-host::hosts` 只保留需要 `Server` 的设备 RPC，并以只读的 `LiveApprovals` 视图把待答问题交给推送投递。后台记忆工作线程与记忆中心视图位于 `jeeves-memory`；宿主端口只提供模型计量、不透明的所有权守卫与活动状态。原生连接器设置、MCP 工具开关与 OAuth 目标解析位于 `jeeves-mcp`；宿主切片只暴露配置路径与活动连接句柄。

工作台宿主（`Server`、任务生命周期、回合执行、适配器与装配）位于 `jeeves-engine-host`（以 `jeeves_engine_host::workbench` 再导出）；主交互、周期性工作与调度器位于 `jeeves-assistant`，后者同样再导出工作台接口。`jeeves-app-server` 只提供 stdio 传输、进程所有权锁门面与供既有客户端使用的稳定再导出。

助理产品域位于 `jeeves-assistant`：周期工作、常驻调度及冻结的定时输出、完成回执投递、消息路由及其单测。`jeeves-app-server` 通过 `AssistantExtension` 契约挂载该域，并使用窄化的 `AssistantHost` 与 `EventOutlet` trait 注入；`core/*` 不需要了解产品层。`assistant` Cargo feature 默认开启；使用 `--no-default-features` 构建时，无头 Session/Turn/Task/Memory JSON-RPC 宿主、`jeeves-kernel` 与 `jeeves-engine-local` 均可在不链接产品 crate 的情况下编译，剩余由助理 feature 控制的主聊天、文档与审批路由退化为明确不可用响应。

推理循环通过本回合的操作接口获取工具描述、只读并发规则、进度和结果未知信号。宿主将授权、资源租约和调用身份绑定到具体工具。大输出写入共享工作区的溢出存储。

文档能力包选择单文件验收契约，并在人工审批前校验正文。收件后宿主独立读回工作区文件并执行验收。

公共研究包负责解析问题、记录网页正文、校验引文并生成报告。工作台与独立程序通过共享 ReAct 适配器打开已注册的流程。快速答复使用内存会话，长期任务按 Run 保存证据，只有明确续办未完成的研究才会关联上一次运行。执行循环向调用方提供观察记录和输出控制。[注册流程](../capabilities/research-pack/src/public_research.rs) · [运行证据表结构](../core/state/migrations/0001_init.sql)

对于注册的研究流程，共享 ReAct 适配器在准入时解析版本声明、绑定摘要，只向模型提供用户授权且由声明映射的调用。共享任务驱动在交付前按原 Run 的操作记录核实映射来源。各主题的规则与来源映射保存在已安装的声明中。[能力包注册](../capabilities/research-pack/src/capability_pack.rs) · [来源核验](../capabilities/research-pack/src/evidence_scope.rs)

工作台在任务准入时固定该次运行的执行策略。工作台的两类策略在同一事务里写入任务、运行、开始事件和各自的检查点。启动恢复从同一份数据库快照选取工作，主聊天和协议审批均按运行记录找到执行方。通用 ReAct 工具调用和审阅后交付都经过 Engine 的派发准入和结果确认。通用工具逐项保存观察结果，审阅交付保留获准的内容和收件方证据。两类任务在同一事务中结算任务、运行事件和所有者回执，提交后再唤醒依赖任务。

独立 Engine 和工作台的通用 ReAct 任务调用 `jeeves-harness::Round::execute`。该库将任务准入和初始检查点放入同一事务，恢复时校验归属，将人工核对证据绑定到已停止的操作及检查点摘要，并在收尾时记录运行、任务与交付回执。模型计量、会话权限和工具执行也由该层绑定。[生命周期命令](../core/runtime/src/lifecycle.rs) · [任务收尾](../core/runtime/src/settlement.rs)独立命令提供本地账号身份、已配置的 MCP 连接和标准输入审批。工作台提供用户会话、审批卡、设备和任务事件。[独立通用工具任务](operations.zh.md#独立通用工具任务)

测试额外允许 `loop → state, tools` 和 `eval → memory`。`engine` 持有 Runtime 的执行名额与会话互斥，并驱动独立文档任务的操作、审批、对账和结算。`engine-local` 注入策略、SQLite 检查点和独立收件箱；单独构建它即可运行这一流程。对于工作台交办的单附件 Markdown 事项，app-server 在同一事务中保存聊天交办和 Engine 检查点，并提供审批与结果视图。Engine 驱动运行并复用独立命令的收件端。周期私密提醒和飞书文字提醒使用同一 Engine 复制策略及按时点保存的检查点。飞书研究周报使用同一 Engine 的单次生成策略。请求模型前持久化已核验证据与本次生成记录，返回的提案和报告正文一起提交。各收件端提供审批依据与交付证据。飞书适配器在 POST 前持久化发送记录，按远端消息 ID 读回消息。[独立文档执行](operations.zh.md#独立文档执行) [依赖规则](../scripts/check_architecture.py)

依赖单向、从不成环。`jeeves-eval-runner` 通过与所有客户端相同的公开 API（`Server`、`run_turn`、
`install_provider`）驱动内核：评测能黑盒驱动的，任何前端都能。

## 一轮 turn 的数据流

```
用户消息
  → [记忆检索] 事实 + 情节（FTS5，top_k）→ 提示词尾部
  → [Skills] 每轮注入目录（名字 + 一行）；命中才载入正文
  → [提示词装配] 稳定前缀（soul + 模型身份 + 对话规则）
      + 每轮尾部（时钟 · 能力说明 · todo · 项目约定 · 记忆命中 · 各目录 · 摘要）
      前缀在一个会话内逐字节不变：这就是缓存边界
  → [循环] 观察 → 推理 → 行动 → 重复
        · 每次模型调用都与取消令牌（turn/interrupt）竞速
        · 每次工具执行同样竞速；错误以文本返回
        · 最后一步允许的迭代是收尾：撤掉工具，让模型总结
  → [账本] 每行追加（user / assistant / tool_use / tool_result）；
      超过 JEEVES_LEDGER_INLINE_MAX 的载荷落盘到 <home>/ledger/
  → [持久化] 对话 + meta（工具/模型/用量）写入 chat_log
  → [固化] 每 N 轮，小模型提炼事实 + 一条情节
  → [知识包] 后台 worker 把它们写进 <home>/memory/ 并重建索引
  → [轨迹] traces/<日期>.jsonl
  → [通知] turnStarted → textDelta → toolStarted → toolCompleted →
      consolidationCompleted → turnCompleted
```

完整通知集见 [protocol.md](protocol.zh.md#turnstart-的通知序列)。

独立程序和工作台都用[同一个轮次驱动器](../core/harness/src/driver.rs)实测结果、决定补做或自检，并判断用户给定的目标条件。轮次切换在[同一事务](../core/harness/src/round_ledger.rs)中保存验收证据、下一轮反馈、自检标记和连续停滞次数。重启从这个边界继续。需要命令验收时，工作台提供获准的执行器。

验收补做与目标续跑会把用户原始委托和本轮反馈一起交给模型。检查点分别保存原始委托和当前轮的模型对话，恢复时可以接续对应轮次，历史中保留用户实际交办的内容。

## 关键机制

### 状态层（jeeves-state）

一个 `state.db`：`facts` / `episodes`（各带 FTS5 trigram 索引和同步触发器）、保存消息的 `chat_log`、
保存会话名称和工作目录的 `sessions`、只追加的
`ledger`、任务 / 运行 / 检查点 / 操作等表。迁移通过 `sqlx::migrate!` 在编译期嵌入，
二进制自带 schema。无空格文字（中日韩）的查询被切成相邻重叠的双字词，按每行命中个数
排序；其他查询走 FTS5 trigram，并带 LIKE 兜底。记忆后端契约在 `store.rs`：
`SemanticStore` / `EpisodicStore` trait 加 `conformance` 验证；加第二个后端就是实现 trait
并跑同一套测试。

### 记忆层（jeeves-memory）

* **记忆检索**会在新回合查询本地事实和情节。一个索引不可用时仍使用另一个索引的结果。两者均不可用时，回合可以不带记忆继续。
* **固化**：每 N 轮（`JEEVES_CONSOLIDATE_EVERY`）把未固化的对话提炼成事实（标注来源）和
  一条情节；失败从不丢原始日志。
* **压缩**：被挤出工作记忆窗口的轮次折叠进每会话一份的滚动摘要（存于
  `context_rollups`，向前累积，不会从头重算）。摘要模型挂了就退回确定性摘录，淘汰
  从不等于失忆。
* **Skills（程序性记忆）**：`SKILL.md`（Agent Skills 格式）渐进披露：frontmatter 每轮
  扫描，正文只在消息命中时进入提示词。
* **知识包（派生知识）**：后台 worker 把事实提炼成 `<home>/memory/` 下的页面（OKF 形态，
  一个概念一个文件），并对其建 FTS5 索引。提示词带的是目录而不是页面；模型用
  `read_page` 取一页。人可以手改页面，下次 `jeeves memory rebuild` 以文件为准。
* **账本优先**：每个 turn 逐行追加进 `ledger` 表（每行带摘要，超大载荷落盘到
  `<home>/ledger/`），记忆中心从这里读回 turn。

### 上下文预算（模型每轮到底看到什么）

模型每轮看到的一切都在 `build_system` 里装配一次，再由记忆中心的仪表测量：

| 段 | 来源 | 旋钮 |
|---|---|---|
| soul | `SOUL.md`（精简或完整） | `JEEVES_SOUL_MODE` |
| memory | 检索命中 + 知识包目录 + skill 目录 | `JEEVES_RETRIEVAL_TOP_K` |
| skills | 命中本条消息的正文 | 无 |
| tools | 已注册工具的 JSON schema | `JEEVES_TOOL_POLICY=deferred` 可缩小 |
| history | 从 `chat_log` 读取最近 N 轮对话 | `JEEVES_HISTORY_TURNS` |
| summary | 滚动压缩摘要 | `JEEVES_COMPACT_THRESHOLD` |

对话规则规定：只有本轮调用返回的输出、错误或效果，Jeeves 才能当作当前结果报告；更早的结果要注明来自哪一轮。

尾部有四样东西刻意不计入六段仪表：时钟、todo 面板和能力说明（各几十个恒定 token），以及
**项目约定**（`agents_md.rs`）。从本轮工作目录向上到外围 `.git`，每个目录按
`AGENTS.override.md`、`AGENTS.md`、`CLAUDE.md` 的顺序取一个文件，从根到内拼接。总量上限
32 KB，由内向外填充：离工作区最近的文件保持完整，外层的被丢弃（只有最内层文件自己就超预算
时才截断，并注明截断）。它放在尾部而不是稳定前缀，因为它随目录变化。子智能体拿不到它。
仪表显示的是随会话增长的部分，所以在 `AGENTS.md` 很胖的仓库里它会低估提示词（见
[limitations](limitations.zh.md#上下文)）。

会话历史在开始前压缩。执行中的模型请求保留当前指令与最近的工具往来，必要时整理更早的内容。
[模型循环与执行中压缩](internals/03-model-and-loop.zh.md#314-退出与收尾)

### 工具层（jeeves-tool-api、jeeves-tools）

工具契约和内置工具是两个 crate。`jeeves-tool-api` 定义所有工具遵循的形状（`Tool`、`ToolCtx`、
`ToolRegistry`）以及宿主接入的接口：审批、权限、资源、后台任务、浏览器、桌面、编辑后检查和生命周期
hooks。`jeeves-tools` 放内置工具（文件、搜索、命令、网页、记忆、定时任务、子任务），并在原路径上
重新导出契约。MCP、连接器、设备宿主、hooks 和 research pack 作为平级能力依赖 `jeeves-tool-api`，
不依赖内置工具。

内置工具和 MCP 工具合并进同一个 `ToolRegistry`（确切清单见
[internals/04-tools.md](internals/04-tools.zh.md)，并与代码核对）。契约：`execute` 永不返回 Err。
错误以 `Error: …` 文本回给模型，循环继续；工具失败是模型能纠正的信息，不是崩溃。

### 生命周期 hooks（jeeves-hooks）

主人在 `<home>/hooks.json` 里配置的命令和 HTTP 端点，在七个节点触发。hook 的逻辑全部在这个
crate 里：配置与执行、工具事件（`registry.rs`，实现工具表的 `ToolHooks` 接口）和 turn 事件
（`turn.rs`：`UserPromptSubmit`、`Stop` 和子任务事件）。接口定义在契约 crate
（`core/tool-api/src/hooks.rs`），所以 hooks 依赖契约，工具层不依赖 hooks。宿主只构造
一个 `Hooks`，把同一个 `Arc` 交给工具表（工具事件，随每个视图和子任务工具表一起复制）和 harness
（turn 事件，经 `Round`、`TurnExecutionHost::hooks` 和 `Delegated` 传入）；loop 只看到一个
`StopHook` 回调。hook 只能收紧：拒绝、拦截、改写或追加上下文，从不批准。
见[配置](configuration.zh.md#生命周期-hookshomehooksjson)。

### 打断（turn/interrupt）

每个 turn 注册一个取消令牌；模型调用和工具执行通过 `tokio::select!` 与它竞速，落败的
future 被丢弃（HTTP 连接随之关闭）。部分回复如实存下，带 `meta.interrupted = true`。

### 修改操作准入

生产环境的工具注册表跨会话共用一个由宿主注入的修改协调器。文件修改、命令、声明式命令
和保守归类的 MCP 调用共持一个运行时许可；后台命令把它一直持有到进程、输出和账本落定。
读取以及任务/作业的查看与取消保持可用。准入最多等待两秒，忙时返回可见的工具错误。

这是单个运行时内的单写者协调，不是文件系统隔离，也不是分布式租约：独立的 `JEEVES_HOME`
运行时、人工编辑和外部进程仍可能冲突。

### 主会话与任务

Web、Mac 开发外壳和已连接的聊天渠道使用常驻的 `jeeves-main` 会话和 `interaction/start`。Runtime 把人的消息路由为普通
讨论、澄清，或最多四个独立任务，并负责准入、任务目录、分发、重试和继承的权限；客户端渲染
共享的任务控制。默认一个 worker 执行任务，可配置至八个，主会话 turn 保持可用。主提示词带的是有界的
任务进度，而不是 worker 的对话记录。协议细节见
[protocol.md](protocol.zh.md#主交互入口)。

### 评测（jeeves-eval-runner）

确定性评测在进程内用脚本化模型驱动同一个 `run_turn`：离线、0/1、可复现，场景在
`evaluation/evals/deterministic/*.jsonl`。**除已声明的已知缺口，所有适用用例都必须通过**（`jeeves eval` 的退出码）。即使用例标记了已知缺口，准备或执行出错仍会导致门禁失败。报告写盘失败会输出提示。judge 让真模型
作答、由更便宜的模型按评分细则打 0-10 分；分数只报告，不阻塞发布。报告落在
`eval_report.json`，历史追加到 `eval_runs.jsonl`。

## 安全边界

模型 profile 显式选择凭据来源，见[凭证处理](../SECURITY.zh.md#凭证处理)。响应和日志里只带密钥所在位置的指针。MCP OAuth
令牌落在 `mcp-auth/`（0600，临时文件再原子重命名）。`send_message` 只起草；skill 名强制为
slug 以防路径穿越。完整清单见 [SECURITY.md](../SECURITY.md)。

## 设计决策

### 为什么中文检索需要专门的迁移

FTS5 默认的 `unicode61` 分词器把一串中文当作一个 token，所以「早上」永远匹配不到
「Alex likes morning meetings」。`0002_cjk_trigram` 迁移改用 `trigram`（滑动三字切片），
中文自然就能用；trigram 切不了的最短查询（两字中文词很常见）退回 LIKE 子串扫描。个人记忆
库只有几千行，一次全表 LIKE 是微秒级。

### 为什么生成物要 check-in

「改了 Rust 协议、忘了重新生成」从不报错，只会让前端悄悄读到过期类型。把生成物提交进库，
就让这种漂移出现在 PR diff 里；CI 用 `--check` 把关。

### 为什么生成逻辑只在 test 构建下编译

`jeeves-protocol` 的运行时依赖是 `serde`、`serde_json` 和 `jeeves-protocol-noop-macros`；
`ts-rs` 与 `schemars` 是 dev-dependency：

```rust
#[cfg(test)]      pub(crate) use ts_rs::TS;
#[cfg(not(test))] pub(crate) use jeeves_protocol_noop_macros::TS;   // 空宏
```

所以 `cargo build` 从不碰生成器，二进制里也没有它们。

## 记忆的三层

* **账本就是事实。** `ledger` 表，只追加：每个 turn 的 user / assistant / tool_use /
  tool_result 行，每行都有对规范化载荷的 `digest`。超过 `JEEVES_LEDGER_INLINE_MAX` 的载荷挪到
  `<home>/ledger/…`，行里保留指针、摘要和字节数。任何 turn 都能由它重建。经由
  `jeeves memory backfill` 进来的行带 `fidelity: folded`，这是「此工具输出只剩摘要」的诚实标签。
* **知识包是派生知识。** `<home>/memory/` 下 OKF 形态：每个概念一页 Markdown，frontmatter
  带 `title` / `kind` / `sources`，`index.md` 是目录，`changelog.md` 是历史。人改了某页后，该页
  摘要与索引不再一致，下次 `jeeves memory rebuild` 以**文件**为准。
* **索引是缓存。** 记忆检索使用的 SQLite FTS5。丢了只是重建索引，不会丢事实。

提示词带的是前两层的目录，而不是百科全书：模型看到目录并按需取页（`read_page`），这与
skill 目录、延迟工具表是同一种渐进披露。
