# Jeeves 目标架构

状态：架构基准，2026-12-04 确立。下文描述目标，不代表代码已实现。
代码与本文不一致时，以本文为准，按[当前实现的差距与迁移顺序](architecture.zh.md#与目标架构的差距)对齐。

## 1. 定位

| 维度 | 定位 |
|---|---|
| 产品 | 超级个人 Agent |
| 技术 | 通用 Agent Runtime 与 Harness 平台 |
| 长期 | 承载个人智能、专业智能和企业智能的基础设施 |

一套核心引擎，多种执行模式，多个专业能力，多个上层产品。

共用的是 Agent 的执行基础设施，不是产品逻辑、决策机制和业务流程。个人助理、投研 Agent、企业财务 Agent 共享同一个 Runtime，靠 Profile 获得不同的行为、能力范围和执行约束，而不是各自复制一套 Runtime。

现阶段的重点是做好个人 Agent，同时保证核心架构不阻碍专业和企业能力接入。本文标为「预留」的部分只定接口，不实现。

## 2. 分层与依赖方向

```mermaid
flowchart TD
    Products["Products · 选择并装配"]
    Profiles["Profiles · 只含数据"]
    Capabilities["Capabilities · 专业能力"]
    Execution["Execution · 执行模式"]
    Core["Core · 通用执行底座"]
    Products -.->|读取配置| Profiles
    Products --> Capabilities
    Products --> Execution
    Products --> Core
    Profiles -.->|按 ID 选择| Capabilities
    Profiles -.->|按 ID 选择| Execution
    Capabilities --> Core
    Execution --> Core
```

实线表示允许的代码依赖，虚线表示读取配置或以 ID 选择，不是代码依赖。

以下是目标依赖规则，迁移完成后由 [架构检查](../scripts/check_architecture.py) 强制执行，违反即检查失败：

1. core 不依赖 execution、capabilities、profiles、products。
2. execution 只依赖 core。
3. capabilities 只依赖 core。能力包之间互不依赖，也不依赖 execution：能力包声明的工作流由 execution 层执行。
4. products 是组合根，可以依赖任何下层。products 之间互不依赖。
5. profiles 只有数据文件，不含代码。
6. core 内部自下而上的顺序是：protocol → config → state → model-gateway → security → tools → memory → context → verification → planner → harness → runtime → eval。只允许依赖排在前面的模块。

上层向下层注入行为只用 trait。例如 runtime 需要执行模式，就由 core 定义 `ExecutionMode` trait，execution 层实现，products 在装配时注入。

## 3. Core：通用执行底座

Core 不包含任何行业、业务或产品逻辑。判断标准：一段代码如果只有个人助理会用，或者只在某个能力包里有意义，就不属于 core。

| 模块 | crate | 职责 | 不负责 |
|---|---|---|---|
| Protocol | `jeeves-protocol` | 线类型、JSON-RPC 方法、生成的 TS/JSON Schema | 任何行为 |
| Config | `jeeves-config` | 运行时配置、密钥指针、Profile 加载与校验 | 决定 Profile 内容 |
| State Engine | `jeeves-state` | 持久化状态、检查点、事件日志、回执、账本、迁移 | 业务表的含义 |
| Model Gateway | `jeeves-model` | 厂商适配、流式、重试、模型路由、成本记账 | 选择哪个任务用哪个模型档位（由 Profile 声明） |
| Security Engine | `jeeves-security` | 权限检查、授权与审批、沙箱策略、执行审计 | 权限策略的具体内容（由 Profile 声明） |
| Tool Engine | `jeeves-tools` | 工具注册、发现、调用、MCP、结果处理、通用内置工具 | 能力专属工具（随能力包注册） |
| Memory Engine | `jeeves-memory` | 记忆存储、检索、整理、经验管理 | 记忆范围和学习策略（由 Profile 声明） |
| Context Engine | `jeeves-context` | 提示组装、缓存分段、压缩、检索注入、token 估算 | 人设文本（来自 Profile） |
| Verification Engine | `jeeves-verify` | 确定性验收、证据核验框架、失败检测、恢复决策 | 领域校验规则（随能力包注册） |
| Planner | `jeeves-planner` | 目标分解、动态规划、重规划上限 | 执行计划步骤 |
| Harness | `jeeves-harness` | 单次行动循环：问模型、跑工具、守卫、中断、预算 | 跨回合的任务生命周期 |
| Runtime | `jeeves-runtime` | 回合与任务的生命周期、调度、暂停、取消、恢复、等待、委派；按 Profile 装配回合；JSON-RPC 服务 | 执行模式的策略、能力内容 |
| Eval | `jeeves-eval` | 确定性评测、回放评测、模型评测的框架 | 能力专属用例（随能力包存放） |

### 3.1 State Engine

所有持久状态只有一个归属：`jeeves-state`。每张表属于以下一类，迁移文件按类注释：

- 运行状态：会话、任务、运行、步骤、检查点、等待、审批。
- 账本：事件、用量、回执、操作记录。
- 记忆：事实、片段、技能索引。
- 能力数据：由能力包声明的表，表名以能力 id 作前缀，例如 `research_*`。

数据隔离的单位是 scope，一个 scope 对应一个 `state.db` 和一个 `JEEVES_HOME`。个人部署只有一个 scope；企业部署每个租户一个 scope，由控制面为每个租户启动独立的 Runtime。表里不放租户列：一个进程只打开一个 scope 的数据库，跨租户读取在结构上不可能发生，不靠每条查询都记得加条件。Profile 的 `memory.scope` 决定记忆写在 scope 内的哪一层（个人或租户共享）。

### 3.2 Security Engine

权限决策集中在一个入口：`Security::authorize(subject, action, resource) -> Decision`。`Decision` 只有三种：允许、拒绝、需要审批。工具、执行模式和能力包都不能自己判断权限。

策略来自 Profile 的 `security.permission_profile`，内容包括：可写根目录、命令执行、网络访问、外部操作需要审批的范围、审批超时。每次决策都写入审计账本。

### 3.3 Harness

Harness 只负责一次行动循环，现有 `jeeves-harness` 的设计保持不变：

- 工具边界前后各写一次检查点，崩溃后从边界恢复，不重跑已完成的工具。
- 外部操作效果未知时以 `UncertainEffect` 停止，等待核对。
- 停滞守卫、工具结果预算、上下文溢出处理、截断续写。

Harness 的输入是一个完整的 `Turn`，其中工具集、验收条件和预算都已经确定。执行模式通过构造不同的 `Turn` 来约束 Agent，而不是修改循环。

### 3.4 Verification Engine

验证分两层：

- 确定性验收：文件存在、内容匹配、JSON 值、工具成功次数、回执已回读确认、命令退出码。条件不满足时不调用模型裁判。
- 验证器：实现 `Verifier` trait 的检查器，由 core 提供通用验证器（目标验证、证据验证），由能力包注册领域验证器（例如财务指标校验）。

Profile 的 `verification` 字段列出要启用的验证器 id。

### 3.5 Runtime

Runtime 持有生命周期，不持有策略。它收到一个请求后：

1. 解析 Profile，得到执行模式、能力集合、权限策略、验证器和记忆范围。
2. 识别任务类型，加载对应能力包（Profile 允许的范围内）。
3. 把请求交给 Profile 指定的 `ExecutionMode`。
4. 执行模式通过 `RunContext` 调用 Harness，Runtime 负责持久化、恢复、等待和投递。

## 4. Execution：可插拔执行模式

core 定义 trait，execution 层实现：

```rust
pub trait ExecutionMode: Send + Sync {
    fn id(&self) -> &'static str;
    /// 推进一次任务。返回时任务处于完成、等待或失败之一。
    async fn advance(&self, run: &mut RunContext<'_>) -> Result<Advance>;
}
```

`RunContext` 提供：调用 Harness 执行一个 Agent 步骤、读写工作流状态、发起等待或审批、调用验证器。执行模式只能通过它访问 core。

| 模式 | crate | 适用 | 行为 |
|---|---|---|---|
| Autonomous | `jeeves-exec-autonomous` | 个人助理、开放研究、复杂探索 | 由 Agent 决定下一步，Planner 可选，直到验收通过或需要人 |
| Workflow | `jeeves-exec-workflow` | 报销、审批、数据同步 | 按工作流定义逐步执行，每步是确定性动作，不调用模型 |
| Hybrid | `jeeves-exec-hybrid` | 专业研究、复杂企业任务、个人的高风险操作 | 工作流确定关键边界，其中的 Agent 步骤交给 Harness 自主完成 |

### 4.1 工作流定义

工作流是一个有向图，存为能力包里的数据文件：

- `action` 步骤：调用一个确定性动作（工具、校验、写状态），不调用模型。
- `agent` 步骤：调用一次 Harness，声明允许的工具、目标、验收条件和预算。Agent 只能在这个范围内行动。
- `approval` 步骤：等待人审批，结果决定分支。
- `wait` 步骤：等待外部事件或时间。
- `branch`：按上一步结果或验证器结论选择下一步。

每一步的进入和退出都写入状态库，任务可在任何一步暂停、恢复和重放。这里的重放是从记录重建状态或进行离线评测，不重新执行已完成或效果未知的外部操作。

### 4.2 个人场景的混合模式

订票、发送邮件、修改生产环境等外部操作，在个人 Profile 下也走混合模式：Agent 自主准备，确定性步骤负责审批和执行，执行后回读确认回执。

## 5. Capabilities：可组合的专业能力

专业能力是一个能力包，不只是一段提示或一个 Skill 文件。

### 5.1 能力包的组成

| 组成 | 内容 | 形式 |
|---|---|---|
| Knowledge | 领域知识、方法论 | Markdown 文件，按需注入上下文 |
| Skills | 可复用的操作步骤 | `SKILL.md` |
| Tools | 专属工具 | 实现 `Tool` trait 的 Rust 代码，或 MCP 服务器声明 |
| Workflow | 研究流程、业务流程 | 工作流定义文件（见 4.1） |
| Memory | 能力专属的记忆类型和保留规则 | manifest 声明 |
| Verifier | 领域校验 | 实现 `Verifier` trait 的 Rust 代码 |
| Evaluation | 质量、事实准确性、完整性评测 | `evals/` 下的用例文件 |

### 5.2 Manifest

每个能力包根目录有 `capability.toml`：

```toml
id = "deep-research"
version = "1"
summary = "多来源公开研究，逐条引用原文证据"

[activation]
commands = ["/deep_research", "/web_research"]   # 显式触发
intents = ["research"]                            # 任务类型识别命中时可加载

[provides]
tools = ["research_evidence"]
verifiers = ["evidence-quote"]
workflows = ["workflows/deep.toml"]
knowledge = ["knowledge/method.md"]
skills = []

[requires]
tools = ["search_web", "fetch_url"]               # 依赖的 core 工具
permissions = ["network.read"]
```

### 5.3 代码接口

```rust
pub trait Capability: Send + Sync {
    fn manifest(&self) -> &Manifest;
    fn register(&self, reg: &mut CapabilityRegistry);  // 注册工具、验证器、工作流
}
```

`CapabilityRegistry` 由 core 提供。能力包加载时只能通过它注册内容，不能修改 core 的其他状态。

### 5.4 加载规则

- Profile 的 `capabilities` 决定可加载的范围：固定列表，或 `discovery: dynamic`（允许按任务类型识别加载）。
- 显式命令优先于意图识别。
- 加载顺序是 `user > pack > builtin`，同 id 时用户的胜出。
- 一个能力包既可以由 Jeeves 自主调用，也可以作为某个专业 Agent Profile 的固定能力。

### 5.5 首批能力包

| 能力包 | 来源 | 内容 |
|---|---|---|
| `deep-research` | 现有研究模式与证据核验 | 研究流程、证据工具、引用验证器、研究评测 |
| `coding` | 现有编码任务、worktree 隔离、编辑检查 | 代码导航、补丁、隔离执行、测试验收 |
| `computer-use` | 现有浏览器和桌面窗口操作 | 浏览器工具、窗口操作、控制租约 |
| `personal-ops` | 现有日历、邮件、早报、价格关注、周期职责 | 连接器、通知、定期任务 |

`finance`、`investment` 等专业能力包预留，等有具体场景再做。

## 6. Profiles：Agent 的行为配置

Profile 决定一个 Agent 如何工作，Runtime 负责让它运行。Profile 是数据文件，存放在 `profiles/<id>.toml`，用户可在 `<home>/profiles/` 下覆盖。

```toml
[agent]
id = "jeeves"
name = "Jeeves"
persona = "personas/jeeves.zh.md"

[execution]
mode = "autonomous"          # autonomous | workflow | hybrid
planner = "adaptive"         # off | adaptive | constrained
recovery = true
checkpoint = true

[capabilities]
discovery = "dynamic"        # 或 list = ["deep-research", "coding"]

[security]
permission_profile = "personal"

[verification]
verifiers = ["goal", "evidence"]

[memory]
scope = "personal"           # personal | tenant
experience_learning = "enabled"   # enabled | reviewed | off

[models]
default = "main"
small = "small"
```

规则：

- Profile 只引用 id（能力包、验证器、权限策略、模型档位），不内嵌代码或提示正文。
- 加载时校验所有引用都存在，未知字段报错。
- 现有的环境变量开关并入 Profile 或权限策略。只保留部署相关的变量（home 目录、端口、外部服务地址、密钥指针）。
- 首个 Profile 是 `jeeves`（个人）。`professional`、`enterprise` 目录只放示例，不进入默认构建。

## 7. Products：产品入口

products 是组合根：选择 Profile，装配 Runtime、执行模式和能力包，提供界面。产品之间互不依赖，共享代码放在 core 或 `jeeves-client`（TS）里。

| 产品 | 目标路径 | 说明 |
|---|---|---|
| CLI | `products/cli` | 终端对话与运维命令，Rust 组合根 |
| Desktop | `products/desktop` | Mac 应用（Tauri） |
| Web | `products/web` | 驾驶舱 |
| Channels | `products/channels` | 飞书、Telegram 网关 |
| Agent Server | products/agent-server（待迁入） | Go 网关、控制面、部署清单 |

## 8. 目录结构

以下是目标目录，尚未迁移的路径不代表当前仓库已有对应模块。

```
Jeeves/
├── core/
│   ├── protocol/         jeeves-protocol（含 noop-macros、生成的 schema）
│   ├── config/            jeeves-config
│   ├── state/             jeeves-state
│   ├── model/             jeeves-model
│   ├── security/          jeeves-security
│   ├── tools/             jeeves-tools
│   ├── mcp/               jeeves-mcp（Tool Engine 的 MCP 部分）
│   ├── connectors/        jeeves-connectors（外部账户的连接与投递）
│   ├── memory/            jeeves-memory
│   ├── context/           jeeves-context
│   ├── verify/            jeeves-verify
│   ├── planner/           jeeves-planner
│   ├── harness/           jeeves-harness
│   ├── runtime/           jeeves-runtime
│   └── eval/              jeeves-eval
├── execution/
│   ├── autonomous/
│   ├── workflow/
│   └── hybrid/
├── capabilities/
│   ├── deep-research/     capability.toml  src/  knowledge/  workflows/  evals/
│   ├── coding/
│   ├── computer-use/
│   └── personal-ops/
├── profiles/
│   ├── jeeves.toml
│   ├── personas/
│   ├── permissions/
│   └── examples/          professional / enterprise 示例，不进默认构建
├── products/
│   ├── cli/
│   ├── desktop/
│   ├── web/
│   ├── channels/
│   ├── browser-worker/
│   └── agent-server/      gateway/  control-plane/  cloudkit/  deploy/
├── evals/                 跨层的端到端评测与结果
├── scripts/
└── docs/
```

## 9. 共用与独立

| 架构决策 | 方式 |
|---|---|
| Runtime | 共用 |
| Harness | 共用基础机制，执行模式决定如何调用 |
| 工具系统 | 共用引擎，能力包注册专属工具 |
| 记忆引擎 | 共用引擎，数据按 scope 隔离，策略由 Profile 决定 |
| 任务状态 | 共用 |
| 专业能力 | 能力包，插件化、可组合 |
| 工作流 | 可插拔执行模式 |
| 权限与审计 | 共用接口，策略由 Profile 决定 |
| 用户界面 | 各产品独立 |
| 业务逻辑 | 在能力包或产品里，不进 core |
| 产品与部署 | 按需独立；需要时可把 core 发布成 SDK 或 Runtime 服务 |

## 10. 不变的原则

以下原则来自现有实现，重构中保持：

- 本地优先。能力由人开关，聊天消息里的代码永远不会被加载执行。
- 工具边界检查点，崩溃恢复不重复执行已完成的工具。
- 外部操作需要回执，回读确认后才算完成；效果未知时停下等核对。
- 模型的意见不能关闭任务，验收由确定性检查决定。
- 密钥只存指针，不进日志、不进协议。
- 每个依赖边界都有对应的自动检查。
