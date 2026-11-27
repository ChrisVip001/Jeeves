# Architecture 2.0 Phase 0 · 核心契约

[English](contracts.md) · [现状](current.zh.md) · [目标](target.zh.md) · [迁移与验收](migration.zh.md)

## 1. 实体、身份与权威

以下为拟议的内部契约，具体 Rust/SQL 名称待 Phase 1 薄切片确认。公共 DTO 不是领域实体。每个 ID 在 workspace/tenant 内解析并校验 owner，错误或缺失不回退到「最近一次」。

| 实体 | 唯一写入所有者 | 关键边与不变量 |
| --- | --- | --- |
| Conversation / Request / Turn | 应用 Conversation 服务 | 保存不可变人工请求、来源/内容摘要、消息幂等键及交付引用。Turn 属于 Conversation，可指向一个 Run；任务可以从聊天、授权 API、调度/事件或由父 Run 授权委派创建，不要求存在 chat session。 |
| Task / GoalRevision | Task Runtime | Task 保存持久目标、原始请求、工作区、依赖、预算、验收规格。修订只追加，激活目标草案须有可验证的人工命令。可多个 Run，最新交付指向指定已结算 Run，不用当前运行覆盖历史。 |
| Run / Step | Execution Runtime | Run 的 Parent 为 `Interaction`、`Task`、`Occurrence` 或授权 `ParentRun`。起始 `RunId` 不等同 `TurnId`，固定目标和策略版本，step 只追踪需恢复或解释的决策、模型、观测、校验；不用为每个 token 建事件。 |
| Operation / Observation | Effect Gateway + 适配器证明 | 稳定身份绑定 `RunId + StepId + ordinal`，输入/准备摘要固定，供应商 call id 只是关联信息。读也可有操作观测，模型规划/推理不是外部 Operation。证据归属必须可核对，外部幂等键按连接器范围绑定，不跨租户复用。 |
| Checkpoint / ModelAttempt | Runtime + Model Gateway | Checkpoint 按执行序号追加或保留可回读的恢复边界，明确 pin、已消费输入和观察水位，不以 messages JSON 作唯一事实。逻辑模型请求和底层尝试分别有计数和用途；一个 reported usage 一次入账。 |
| Artifact / Evidence / Delivery | Artifact/Verification/Delivery 服务，Runtime 事务授权 | Artifact 按内容摘要或不可变版本索引；Evidence 保留出处、采集时刻、请求及最终源、完整性与原字节引用。Delivery 绑定验收报告、产物和目的地版本，`produced_unverified` 与 `verified` 区分。 |
| Responsibility / Occurrence | 触发定义与 occurrence 接纳归 Trigger Service，实例执行归 Runtime | `ResponsibilityId + revision + triggerKey` 可以解释历史，但去重键还要定义跨修订的槽位/事件 fence，不能因修订重送旧事件。一次 occurrence 关联一个被准入的 Run，重启不新建 Run。暂停/过期破坏后续准入，不改写历史；已派发未知转核对。 |
| AgentDefinition / ProfileSnapshot | Compose 注册定义，Runtime 固化选用 | 名称、策略与包版本、验证器、模型/工具能力需求、上下文/记忆 scope 和预算策略引用。只有存在独立身份或持久权限/记忆时才加 AgentInstance；Profile 不成为权限授予。 |

## 2. 命令、状态与持久事务

- `AdmitRun(origin, revision, idemKey, profileRef)` 先验租户、身份、目标修订、工作区、依赖、并发与预算，再进入模型路由/工具。事务认领来源、建立 Run 和初始执行边界并写事件。相同范围/摘要返回同一 Run，冲突参数拒绝。因简单聊天使用轻路径，其持久粒度可以更低，但外发前完全相同的写前保障。
- `AcquireLease / Renew / Pause / Cancel / Resume` 用 `expected_revision` 或递增 `lease_epoch` 做条件写。一个可写 Run 一个有效持有者。对旧 worker 回包按 epoch/身份处理为证据或核对，不得覆盖新状态。Task 状态由显式生命周期及当前被选 Run 投影，Run 状态分 queued、running、waiting(kind)、paused、needs_review、terminal(result)。等待原因包括人审、外部输入、作业和资源。失败不抹去已经发生的效果，主动暂停不能被新到达事件解除。
- `Strategy.decide(RunInput, CheckpointView, Observations, BudgetView) → DecisionBatch` 可以建议模型调用、操作、等待、核验或递交。返回的是提议，不是审批。Runtime 验证上下文版本、预算、步骤排序和策略许可，统一调度工具并提交结果。纯只读独立调用允并发，结果按提议顺序送回策略；落地批次按依赖或共享资源串行。
- `CommitBoundary` 事务包含已完成操作、检查点水位、可投影事件、用量水位及必要的下一步状态。最终结算在同事务写 Delivery、证据指针、任务/Run 终态及持久 outbox；失败不发成功。文件与外部系统无法共享 SQLite 事务，先写可校验字节并持久关联，孤立文件可隔离回收，引用缺失则待核对。
- `CheckpointEnvelope(version, strategyId@version, runId, inputRevision, leaseEpoch, seq, consumedEventKeys, pendingDecisionIds, observationRefs, budgetCursor, strategyState, providerContinuationRef?)`。实现保存兼容解码器或升级器；不支持/损坏/缺证据明确阻断恢复。可替换模型只能重启策略的安全步，不得把供应商 opaque 数据当可读上下文或重播已发生动作。

## 3. 权限、效果与人工决定

| 顺序 | 规则 |
| --- | --- |
| 1. 提议与准备 | 捕获动作类别、工具与版本、对象/账号/范围、参数 canonical digest、预期效果和脱敏预览。Schema 校验、文件根/执行沙箱、SSRF、真实设备租约仍由相应边界执行。工具或网页自称只读不能自证，未知保守分类。 |
| 2. 授权 | 交集为 workspace 安全上限 ∩ 人的来源与授权 ∩ 已启用连接及动作 gate ∩ scope/resource ∩ 包需求。动作授权绑定 `operation + preparedDigest + principal + destination + policyRevision + expiry`。允许前检查，取资源锁/等待后再检查，紧邻 dispatch 以一次性消费加代次围栏。单次、会话内和持久授权是不同动作，迁移不扩大。 |
| 3. 分发 | 分发前持久 `DispatchAuthorized`（含 epoch 和幂等键/能力声明）。`Proposed / Rejected / NeverDispatched` 可区分。执行器是否曾实际收到消息与「有意图」不同。只可在协议证明未派发，或同一幂等键由服务端保障的情况下考虑再调用。 |
| 4. 观察与提交 | 执行器返回 `Succeeded / KnownFailure / Unknown`、预览、可寻址证据及可核对句柄。状态不从自然语言推断。已派发但无观察默认为 Unknown，部分写入/多文件补丁失败不是原子回滚。仅声明最多一次或幂等可能性的工具不获隐式重试。 |
| 5. 核对与继续 | 人工决定传 `operationId + expectedCheckpointDigest + resolution + evidenceRef`，不替代执行器收据，不发起新动作。核对和继续是两个命令。自动核对若有连接器查证仅做读，仍需绑定账号/资源；有副作用的重试须新的适格授权或同键幂等契约。 |

`BestEffortNotice` 与 `RequestedDelivery` 分开。前者可声明至少一次或丢失，仍须可观测，不许标「只投一次」。后者拥有持久 `DeliveryId`、按 run/revision/destination 去重，丢回执必须可核对或停请用户决定。仅本地队列项写入、HTTP 200、SMTP 已接受、远端可读记录、人工确认及用户已阅读是不同的证据等级。历史无据永不提升。

## 4. 上下文、预算与验证

- 构造 `ContextSnapshot` 从不可变请求、当前修订与剩余工作、已提交观察索引和待定详情派生，加入严格范围的可选记忆、目录、角色内容。压缩不得改授权、状态、附件来源、证据链接或逐请求用量。长工具结果用可读 spill 引用，标缺失/截断且拒绝补造。保留每次压缩前后 token 估算、供应商实报和出处，不存无必要敏感正文。
- `ModelGateway` 统一 purpose 维度，至少含 route、plan、execute、compact、judge、title、delegate、memory、recurring、vision。一次逻辑请求对应若干真实 HTTP 尝试；记录 scope、attempt、provider/model、开始、结算、终止与 unknown，必要时对账平台代理请求。预算明确输入全量/输出、缓存拆分、墙时、工具与实际请求，预留和结算原子，未知不给零成本也不伪造发票。
- `Verify(spec@rev, candidate, committedEvidence) → VerificationReport`：每项检查含方法、结果、证据和失败原因。文件内容/命令退出/引用/月日与资源标识等客观检查和模型评审分列。验证读取也是按权限可追溯的操作，验证命令走正常 Effect Gateway。只有匹配本 Run 的契约、当前产物版本与核验收据一起结算，前置任务才能解锁。模型「我完成了」、提纲齐全和文件存在不能代替源支持。

## 5. 跨语言与部署

Rust 负责 Domain → DTO 映射，协议源生成 TS/JSON，必要时生成 Go DTO 或通过共享 schema 样例固定反序列化，不手写第二套流程状态。wire 有显式版本，Task/Run/Operation/Delivery 使用类型化判别，事件有 cursor/resync 语义，用于通知的 SSE ping 不作可靠队列。RPC 方法需要按主用户、受限渠道、配对设备或内部控制面约束，校验记录归属，设备控制仍由 Runtime 和 adapter 双层校验。

`IdleSnapshot` 只提供工作所有权代次、未结算类别、活跃任务/委托数、下一唤醒边界等必要数据，不暴露标题/正文。`PrepareDrain(epoch)` 阻止新认领，等已准入边界结算或记为 Unknown，若有新事件则拒绝旧缩容。无可验证的世代/调度协议时活跃订阅和定时一律保留常驻。Go 不判定任务业务成功。Tauri/Swift/TS worker 只持目标句柄、传输和本机授权，不自行执行下一步或复用过期观察。

现有可复用证据基元见[操作记录](../../../runtime/crates/jeeves-state/src/operations.rs)、[事务检查点](../../../runtime/crates/jeeves-state/src/checkpoints.rs)、[审批授权](../../../runtime/crates/jeeves-state/src/grants.rs)、[逐请求计费表](../../../runtime/crates/jeeves-state/migrations/0003_request_accounting.sql)与[协议源](../../../protocol/src/protocol/v2.rs)。
