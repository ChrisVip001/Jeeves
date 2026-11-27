# Architecture 2.0 Phase 0 · 目标架构

[English](target.md) · [现状](current.zh.md) · [契约](contracts.zh.md) · [迁移与验收](migration.zh.md)

## 1. 决策与适用范围

**建议采用同一 Rust 模块化单体里的独立 Engine，加上可移除的 Assistant 应用层。** 以恢复、操作和人工授权的共同契约重建执行边界，复用现有可靠实现，不保留旧的并行生产执行路径。本文记录目标。已落地的边界和验证结果见[本地实施记录](migration.zh.md#7-本地实施与证据)。

硬验收是卸载 Assistant、Web、设备和渠道以后，Engine 仍可用临时 SQLite、脚本模型或纯确定性策略创建、批准、运行、暂停、恢复和检查一个任务，并核验产物。另一条硬验收是产品用户仍能在主聊天收到即时交付、必要时转入事项、再回到同一交办位置。两者用同一执行轨迹和操作准入，不要求所有交互展示为任务。

不是本阶段的目标：进程服务化、分布式工作流、完整事件溯源、任意第三方 SDK、通用动态插件、企业组织 IAM、预建多个 UI、强制真实用户数据迁移。允许 SQL/wire/crate 破坏性迁移，不允许丢原始证据、替用户重新授权或悄悄重放动作。

## 2. 候选方案与取舍

| 方案 | 收益 | 代价 / 判决 |
| --- | --- | --- |
| 保持 app-server 作中心，仅搬目录或增插件口 | 最快，现有测试改动少 | C01/C03/C04 依旧，插件要拿到大 `Server`，第二策略继续另建账。仅适合作为短期提取手段。 |
| **单 Rust 执行内核 + 策略协议 + Assistant 应用组合** | 单进程事务和同一租户数据根继续有效，可用 feature/dependency 证明独立；ReAct 与确定性流程共享恢复 | 要重新划分状态、重做协议/引导和迁移。可先跑薄切片并要求第二策略/能力验证，再定 crate 个数。**采用。** |
| 外部持久化工作流或服务化 | 成熟分布式调度和跨节点恢复 | 目前需要双事务边界、密钥与操作协调，单机开发成本明显增加，也不能替代目标核验、授权和未知副作用逻辑。仅在租约负载、租户部署或单库指标证实需要时重评。 |
| 全量重写或长期双跑两套引擎 | 新结构可自洽，双跑易比对 | 丢已验证的不变量、真实模型行为重新学习、两套执行会引入重复外发。允许离线影子数据对照，禁止双写/双发。 |

主取舍在于把事务、权限、预算与恢复放到与策略无关的核心，而不是宣称所有能力都能用一个 DSL 描述。真实外部适配与专业判据允许 Rust 代码，用户的新任务组合默认依赖已注册工具、数据映射、技能和验收。

## 3. 层次与依赖规则

箭头表示编译依赖。组合根可以依赖实现，但内层不依赖它。图上的框首先是职责边界，不是新 crate 配额。

```mermaid
flowchart TD
    H["Host / composition (CLI, app-server, runtime host)"] --> A["Assistant application (conversation, routing, delivery view)"]
    H --> R["Execution Runtime (admission, leases, recovery, settlement)"]
    H --> S["Harness strategies (ReAct, deterministic workflow)"]
    H --> P["Versioned capability packs & policy configuration"]
    H --> W["Wire adapters, SQLite, provider, connectors, executors"]
    A --> R
    R --> K["Domain Kernel & inward ports"]
    S --> K
    P --> K
    W --> K
```

| 边界 | 可以依赖 | 禁止 |
| --- | --- | --- |
| Kernel | 稳定 ID、执行状态、值类型与边界 trait，最小序列化与时间值 | SQL、JSON-RPC DTO、应用命令、HTTP、模型供应商、文件系统 |
| Runtime / 用例 | Kernel，事务、时钟、队列、策略、模型/工具网关、策略引擎端口 | 具体 SQLite、聊天角色内容编码、工具名白名单硬编码、域专用解析、Tauri/Vue、具体 Harness |
| Harness | 稳定执行输入、预算视图、能力描述、模型语义和命令提议契约 | 数据库句柄、设备、真实出站调用、批准/核验写库、主动实现调度、返回自证完成 |
| Adapters / packs | Kernel 公共端口和 Host 注入的窄接口。Pack 能提出策略、工具、验证器和投影 | 依赖 `Server`、访问其他租户、写系统表、凭声明扩大权限、绕过统一模型/工具网关 |
| Assistant / wire / hosts | Runtime 服务、对话与产品投影、组合装配，独立的生成协议 | shell 到 shell 的实现依赖，Go/TS/Swift 各自判定任务完成或把 UI 操作当执行回执 |

落地前把门禁改成以 `cargo metadata --locked` 解析 Kind 区分的依赖矩阵，分别检查运行、开发、build 边和特性激活。Engine-only 构建和 smoke 不启用 Assistant、Go、浏览器、原生或 MCP；反依赖 `app_server`、wire 或产品 capability 的情况自动失败。跨语言检查实际相对导入、生成文件、私有 HTTP 与 worker 样本契约。Tauri/Swift 不得带 SQLite 任务所有权。保持 CLI 二进制可按现有分发方式启动，Compose 不需要新增长驻服务。

## 4. 同一 Runtime，两种策略

最小实现先迁一条 ReAct 切片与一条确定性工作流。两者请求同一组命令 `RequestModel`、`ProposeOperation`、`AwaitInput`、`RequestVerification`、`ProposeDelivery`，无需真实工具的逻辑可直接决定下一条命令。同步会话回合关联 Conversation/Turn，后台 Run 绑定 Task 或 Occurrence；没有 task 的会话执行仍有执行标识、状态或轻量痕迹，但不建工作卡。使用同一个启动准入、预算、暂停、未知操作、核验及交付适配层。子运行只有需要独立暂停、审计、预算或重启时才持久化，否则保留受限子请求。

当前体量保留 SQLite + 单执行所有权和租约，不因拆职责引入分布式一致性。Responsibility 负责触发定义、审阅、修订和 occurrence 去重，**不再拥有另一套运行/外发状态机**。旧 cron 导入为相同触发命令。控制面只读 Runtime 的带代次 IdleSnapshot，不从产品列表猜可否停机。首版宁可为 active 订阅/未来触发保持常驻，也不抢上无资金和正确性证据的缩到零定时器。只有新建调度协议经过重复、唤醒、退役和接管测试才启用缩容。

核心事件按持久顺序可追，外部操作的重复概率取决于外部契约。以授权前置、可核对和不盲重发为默认，不承诺端到端 exactly-once。

## 5. 能力包、上下文和扩展验证

领域、执行策略和治理策略三者正交。App 组合一个能注册 `PackId@Version`、工具、来源 schema、可选策略、权限需求、验证器、输出投影和评测集的封闭注册表。先用静态编译/数据声明 + 窄端口，不做任意脚本加载。Skill 是程序性指导，MCP 是工具接入，Capability Pack 是这些依赖加可测交付的有限组合。发布时校验冲突 ID、闭包依赖、数据范围和最小权限，运行时钉住 Profile。权限取用户授权、来源、租户、资源、包需求与安全限制的交集。包升级不改变已核准运行的含义，权限撤销随时生效。

- **首个包：公开研究。** 提取可复用的来源绑定、正文摘要、精确实体/时效冲突判定、引用和交付哈希校验。Research 问题树、价格和航班解析由包或数据适配器提供。研究来源验证也可用于日常问答，但由应用策略选择，循环不识别站点、SKU 或政策。
- **第二个包：工作区文档交付。** 用结构化文档或 JSON 汇总、文件读取与规格校验，选确定性/混合策略，证明新 capability 不要求修改具体的 Runtime/Harness。Worktree、受控命令与 diff 可随后作为 Coding 包，非这条薄切片的前提。
- **盲测组合：研究周报。** 用户首次给出陌生主题、三个结构化数据源、时间窗、文件验收和私聊交付。首次用已批准读取和自定义字段映射，对指定源缺失就生成带缺口草稿。在改期、暂停并恢复后检查同一 occurrence 引用与批准版本。不能新增主题专用路径、只改 Prompt 跳过包契约或让任一源授予外发权限。
- **上下文与记忆。** Prompt 只是模型策略输入的投影，以不可变请求/修订、未完成决定、证据 ID、预算收据为主；可选的记忆、技能、压缩摘要、供应商续接项各有授权和版本。重启独立重建；不同模型 wire 的 opaque 项永不交叉落入提示。检索失败降级不影响授权和可核对证据。长期/临时记忆与用户编辑/忘记规则保留，独立成存储端口而非快照恢复后门。
