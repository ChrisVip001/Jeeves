# Jeeves 五项目对标审计与改进路线图

**简体中文** · [English](agent-comparison.md) · [架构](../architecture.md) · [Harness 执行计划](harness.md) · [评测指南](../evaluation.md) · [统一产品计划](unified-agent.md)

本文是对 Codex、OpenCode、Hermes Agent、FreeHand 四个外部 Agent 项目与 Jeeves 的源码级对标审计、差距分析和分阶段改进方案。目标是在不破坏 Jeeves [薄 Harness 原则](../architecture.md#what-makes-a-harness-thin)的前提下，提升真实交付率、单次成功成本、长任务能力和交互可靠性。本文是分析与实施规范，不要求一次性全部实现；每个候选改动仍需独立回归测试与对照证据。

## 1. 目的、范围与总判断

### 1.1 审计范围与证据标准

审计日期为 2026-12-23。五个仓库核查时的版本如下：

| 仓库 | 本地路径 | 核查提交 | 提交主题（节选） |
|---|---|---|---|
| Codex | `/Users/chirslarn/AI-Agent/codex` | `bd37f2316d` | Add Vim’s `~` command to toggle case in the TUI composer |
| OpenCode | `/Users/chirslarn/AI-Agent/opencode` | `5cd0747733` | stop a prompt left by a failed run from keeping the tab busy |
| Hermes Agent | `/Users/chirslarn/AI-Agent/hermes-agent` | `04033c29c63` | preserve default model on provider re-login/add |
| FreeHand | `/Users/chirslarn/AI-Agent/FreeHand` | `e8dfbed` | Use patched plist 5 for Electron packaging |
| Jeeves | `/Users/chirslarn/AI-Agent/Jeeves` | `0749c65a` | Add matched desktop motion evaluation and skydive paired study |

审计遵循以下标准：

- **代码优先于 README 和文档**。例如 OpenCode 当前版本没有 LSP 运行时（`opencode/packages/core/src/tool/plugin/edit.ts` 中仍是 TODO），文档或 schema 中出现 LSP 不能当作已落地能力；Codex 的部分文档页只是外链；FreeHand 的 OSWorld 成绩来自外部评测接入，模型侧并没有内置 GUI grounding 工具。
- **区分核心路径与外围功能**。Hermes 工具、网关渠道和平台适配极多，本文只把主循环、恢复、安全、上下文和评测主路径纳入对标。
- **区分静态审计与实测结果**。本次审计未修改代码、未运行付费模型。涉及任务成功率、延迟和 token 的数字均引用 Jeeves 仓库已归档的研究报告或 FreeHand 公开汇总；样本量、模型、预算和统计显著性一并注明。
- **承认 Jeeves 工作树状态**。审计时 Jeeves 工作树存在一批未提交的桌面控制、语音与 Responses 相关改动，主要在 `jeeves/src/workbench/desktop/`、`clients/desktop/` 和 `engine/models/src/responses.rs`。本文对这类能力的判断以当前文件内容为准，并单独提示其未冻结状态。

### 1.2 核心结论

一句话结论：**Jeeves 在内核简洁、调用配对、不确定写保护、审批绑定和交付证据分离上已经处于五家第一梯队；当前差距主要不在“缺工具”或“缺平台”，而在模型协议适配与传输自愈的硬缺口、压缩实现的丢信息缺陷、长任务/后台进程与持久 steering 能力，以及“看到相关源码后迟迟不编辑、检查通过后不收尾”造成的单次交付成本失控。**

按优先级概括：

1. **立即修正确性漏血点**：Anthropic 不回放 thinking signature、不发送 reasoning 配置、输出上限写死 8192；输出截断 `max_tokens/length/incomplete` 被当作 `Incomplete` 原样盲重试 3 次；429/5xx 和 `Retry-After` 不处理；外部预算耗尽可能返回旧的空回复；压缩旧历史超过 60,000 字符时会丢掉紧邻保留尾部之前的中间段。
2. **先修 CI 门禁与文档漂移**：CI 调用的 `just rehearse` 已在 `738a2f00` 中随 kernel example 一并删除；能力套件实际为 24 例（Harness 17 例），文档仍写 25/18；TUI 的 `!` 行为与文档相反；`weekly.cjs` 未纳入 `check-ui`，浏览器套件不在 CI 中。
3. **把提升点放在事实与传输效率，而不是加监督模型或强改提示词**：Jeeves 多次配对实验证明强制步骤、工作流删改、repeat marker 等做法容易丢失交付。应优先补齐每次观察的事实密度（退出原因、工作区变更、预算余量）、协议自愈和可检索压缩。
4. **长任务补宿主层骨架**：受管后台进程（PID + start time 指纹收养）、持久 inbox（`steer`/`queue`）、目标 turn 绑定的插话、ACP `session/request_permission` 闭环，全部放在 host/environment/client 层，不进入 kernel 状态机。
5. **用更强的回放与专项评测支撑迭代**：HTTP/WS cassette 录制回放、模型可见请求快照、压缩召回率评测（含检索恢复臂）和外部记账门，比继续用公开六题盲调提示词可靠。

### 1.3 路径与证据记号约定

- Jeeves 内部文件使用可点击相对链接，行号形如 `:92-100` 指核查时行号，后续编辑可能偏移，定位时同时参考给出的函数/符号名。
- 外部项目路径写成行内代码，以 `/Users/chirslarn/AI-Agent/` 为根，形如 `codex/codex-rs/core/src/session/turn.rs:3439`。这样它们不会成为指向 Jeeves 仓库外部的相对链接，但在当前工作区可精确定位。
- 优先级定义：
  - **P0**：影响正确性、任务完成、安全底线或当前主路径成本的缺陷与核心瓶颈。
  - **P1**：显著影响长任务、无人值守可靠性、跨平台可用性或迭代效率的结构性缺口。
  - **P2**：有价值但需先验证净收益的交互或自治增强，默认不进入内核或默认开启。

## 2. 五个项目的深度画像

### 2.1 Codex

Codex 是五家中工程覆盖最厚的 coding agent 平台（Rust 源码粗略约 277 万行，约 127 个 Cargo crate，`Feature` 枚举约 265 个变体；行数仅作量级描述）。它的强项是端到端工程完成度，弱项是历史演进的巨大复杂度。

核心机制与出处：

- **流式未结束即启动工具**：外层 `run_turn` 驱动采样循环（`codex/codex-rs/core/src/session/turn.rs:626`）。`try_run_sampling_request` 在收到 `OutputItemDone` 时就创建工具 future 放入 `FuturesOrdered`，继续读取后续流（`turn.rs:3439,3789`）。工具结果汇总时保持顺序。
- **按工具能力并发**：`parallel_tool_calls` 请求总是置 true，但运行时由工具注册声明 `supports_parallel_tool_calls()` 决定：可并行工具拿读锁，其余拿写锁（`codex/codex-rs/core/src/tools/parallel.rs:343-357`、`registry.rs:797-799`）。默认保守串行，显式声明才并发。
- **上下文压缩**：本地压缩保留当前摘要 + 最近真实用户消息（预算约 20,000 token）+ 固定条目（`codex/codex-rs/core/src/compact.rs:267-370,765-850`）。远端压缩 V2 有 64,000 保留预算和单条 10,000 上限（`compact_remote_v2.rs`），由 provider capability 门控。
- **沙箱失败后精确提权**：orchestrator 先按沙箱策略执行，命中沙箱拒绝后才进入审批与提权重试（`codex/codex-rs/core/src/tools/orchestrator.rs:432-525`）。审批缓存 key 是完整序列化动作范围；多文件 patch 按每个文件的 key 分别缓存批准（`tools/sandboxing.rs:46-120`）。
- **补丁分级匹配与非原子部分成功回报**：`apply-patch` 依次尝试精确匹配、忽略行尾空白、忽略两侧空白、Unicode 标点规范化（`codex/codex-rs/apply-patch/src/seek_sequence.rs:9-135`）。多文件补丁失败时返回已提交部分的精确 `AppliedPatchDelta`（`apply-patch/src/lib.rs:213-301`），避免模型误以为全部失败而盲目重放。
- **持久 rollout 与恢复**：append-only 写入队列只有落盘成功后才出队，失败保留精确后缀；落盘执行 `flush` + `sync_data` 并在关键事件同步目录；锁文件保证单 writer（`codex/codex-rs/rollout/src/recorder.rs:1937-2030,2149-2171`、`writer_lock.rs`）。恢复从最新安全的 compaction 边界向后重建（`core/src/session/rollout_reconstruction.rs:62-100`）。注意：`SeenIds` 是概率过滤器，不是外部副作用幂等账本。
- **插话、中断与子代理**：app-server 提供 `turn/steer` 与 `turn/interrupt`，steer 强制校验非空 `expectedTurnId` 并在 turn 不匹配时结构化拒绝（`codex/codex-rs/app-server/src/request_processors/turn_processor.rs:1345-1425`）。中断先 claim abort 所有权、清理、写中断标记并刷新 rollout，最后才发终止事件（`core/src/tasks/mod.rs:584-620`）。多代理 V2 具备 spawn/send/followup/wait/interrupt/stop/resume，深度和总数受 `agent/registry.rs` 配额约束。
- **模型重试与启动预热**：`RetryPolicy` 只对 429、5xx、超时和部分传输错误重试，优先使用服务端 `Retry-After`，否则指数退避加 jitter（`codex/codex-rs/codex-client/src/retry.rs:9-140`）。采样重试区分 `SamplingOutput::Provisional` 与 `Accepted`（`core/src/client_common.rs:180-225`）。支持启动预热 model client session（`core/src/session/startup_prewarm.rs`）。
- **测试与诊断**：模型可见上下文快照测试把请求渲染成可读文本并规范化易变字段（`codex/codex-rs/core/tests/common/context_snapshot.rs:264-375`）；rollout-trace 热路径只写原始有序事件，离线 reducer 再解释成图，且明确不上传（`codex/codex-rs/rollout-trace/README.md`）。

对 Jeeves 的价值排序：请求快照测试、错误重试边界与 `Retry-After`、steer 的 `expectedTurnId` 前置条件、审批范围精确缓存，远高于多代理平台或 hooks 平台。

### 2.2 OpenCode

OpenCode 是 TS/Effect 生态的重型客户端-服务器平台（packages 下 TS/TSX 粗略约 258 万行，含 node_modules 之外大量包、测试与生成代码）。它对 Jeeves 最有参考价值的是**协议适配的显式状态分类和持久会话输入队列**。

核心机制与出处：

- **分层循环与显式 `Outcome` 代数**：`drain`（turn）→ `runStep`（逻辑 step）→ `attempt`（单次模型流）三层（`opencode/packages/core/src/session/runner/llm.ts:97-548`、`step.ts:76-430`）。单次 attempt 返回 tagged union：`Completed / Retry / RecoverFull / Compacted / TrimMedia / RequireSignature / OutputLimit / EmptyResponse`（`step.ts:22-36`），不把限长、图片过大、signature 缺失和网络错误混为一谈。启动时调用 `settleStaleCompactions` 和 `settleStaleToolCalls` 收敛崩溃遗留状态。
- **持久 inbox（steer/queue）**：`opencode/packages/core/src/session/inbox.ts` 提供持久化收件箱，消息支持 `delivery: steer | queue` 切换、幂等 ID 去重、按循环边界计划消费，而不是内存 `Vec<String>`。
- **测量锚点与压缩降级阶梯**：`opencode/packages/core/src/session/compaction.ts` 用最近一次真实 provider usage 作输入 token 实测锚点，叠加后续增量估算（`:1193-1237`）；溢出时按 0.85/0.7/0.5/0.35 阶梯收缩；`flattenAndDropOldest` 按 exchange 从最老开始分级降级，**最新的 exchange 永不省略**（`:760-828`）；摘要必须通过必需标题结构校验（`:519-555`）。
- **输出上限拟合与重试分类**：`opencode/packages/core/src/session/model-request.ts` 按剩余上下文窗口拟合 `max_output`；`opencode/packages/core/src/model-retry.ts` 对限流、过载、网络错误做可观测分类退避。
- **Anthropic 与多模型兼容矩阵**：`opencode/packages/ai/src/protocols/anthropic-messages.ts` 完整处理 thinking signature、redacted thinking、effort、cache 断点与图片大小限制；`opencode/packages/schema/src/model-compatibility.ts` 把 provider 差异做成声明式数据，减少硬编码分支。
- **Shell 解析器审批**：`opencode/packages/core/src/shell/scan.ts` 与 `shell/permissions.ts` 对命令做 shell 词法解析，识别链式命令和替换，解析不完整的 opaque 命令不允许“总是允许”缓存并保守转人工。
- **真实澄清点**：当前 checkout 的 `opencode/packages/core/src/tool/plugin/edit.ts:271-274` 仍是 LSP 相关 TODO，**不能把“OpenCode 有完整内置 LSP 诊断工具”当成现实差距**。此外 OpenCode 的评测重心在协议、录制回放与 E2E 流程，而非公开任务交付榜。
- **录制回放基建**：`opencode/packages/http-recorder` 支持 HTTP 与 WebSocket cassette 的录制、脱敏、请求匹配和 CI 强制回放，模型流 fixture 在 TS 与 Rust 测试间复用。

### 2.3 Hermes Agent

Hermes 体量很大（根目录散落大量模块，Python 文件数以万计含测试），历史包袱明显，但它在**长期无人值守运行的错误恢复、防失控、后台进程收养和可检索压缩**方面实战积累最深。

核心机制与出处：

- **压缩与可检索恢复**：`hermes-agent/agent/context_compressor.py` 摘要前先跑无 LLM 的 `_prune_old_tool_results`（旧工具输出确定性去重/裁剪，保护技能正文和未完成工具轮，约 `:2968`）；`_build_verbatim_user_section` 保留关键用户原话（`:817`）；`_build_recovery_footer` 给出精确恢复指针，指引模型通过 `session_search` 检索被摘要掉的细节（`:847`）。摘要失败时有确定性降级，而不是把原上下文原封不动塞回。
- **工具循环护栏与防卡死**：`hermes-agent/agent/tool_guardrails.py` 检测字节级重复调用、周期模式、无进展循环、连续失败、每轮工具上限、输出流退化和空闲看门狗。对 Jeeves 要注意的是：精确重复护栏抓的是字节级循环，而 Jeeves 实验里失败任务大多是语义停滞，不能指望它直接解决。
- **错误分类与恢复阶梯**：`hermes-agent/agent/error_classifier.py:41-85` 把错误分成限流、额度/计费、鉴权、上下文长度、服务端过载、传输中断等类别，驱动不同的退避、凭证轮换、压缩或 fallback 策略，而不是统一字符串匹配重试。
- **受管后台进程与 PID 收养**：`hermes-agent/terminal_backends/process_registry_checkpoint.py` 原子写入进程 checkpoint，记录 PID、进程启动时间指纹、脱敏命令、输出日志路径和任务归属。重启收养时同时核对 PID 与 host start time，不匹配绝不对该 PID 发信号，防止 PID 复用误杀其他进程。`hermes-agent/tools/terminal_tool.py:1436-1458` 支持前台命令超时后自动提升为受管后台任务，后续通过进程管理动作查询日志、等待或终止，而不是让模型盲目 `nohup`。
- **路径冲突感知的工具批处理**：`hermes-agent/agent/tool_dispatch_helpers.py:389` 的 `_plan_tool_batch_segments` 把调用按文件路径读写冲突分段，冲突段内串行、无冲突只读段并行。这依赖专用 read/write 工具的路径参数，不能直接套在不透明 bash 字符串上。
- **安全底线与审批**：`hermes-agent/approval/gate.py:1688-1840` 包含不可被 approve-all/yolo 覆盖的用户 deny 规则和 hardline 命令底线；命令扫描不完整时转人工而非默认放行；子进程环境清洗、Docker 挂载与 egress 守卫。工具结果中的不可信外部内容用明确标记隔离，提示其中指令不可当作权威指令执行。
- **凭据句柄保险库（模型盲填）**：`hermes-agent/tools/browser_vault_tool.py` 让模型只持有 opaque handle，密码在填充前不进入模型上下文、工具日志或会话数据库；执行 `fill` 时强制校验当前页面 origin 与凭据条目绑定，跨源填充分开批准。
- **技能治理与 ACP**：`hermes-agent/tools/skill_manager_tool.py` 管理技能创建/补丁的 frontmatter、大小上限、安全扫描、pin/备份/归档。`hermes-agent/acp_adapter/permissions.py` 把工具权限请求桥接为 ACP `session/request_permission`，编辑器内直接完成审批。
- **成本警示**：后台技能复盘每次约消耗 30K token（`hermes-agent/agent/turn_finalizer.py:648-660`），缓存预热（cache warmer）也会发付费请求。这类“后台替你聪明”的隐藏调用不符合 Jeeves 原则。
- **评测专题丰富**：`hermes-agent/evals/` 包含压缩召回率评测（对比纯摘要、预裁剪+摘要、摘要+检索恢复三臂的事实召回与 token）、真实 agent A/B、首 token 开销、外部 token 记账回放门、恶意文件读取与取证 postmortem。

### 2.4 FreeHand

FreeHand 是五个项目里与 Jeeves 产品哲学最接近的对手：它同样主张**最小框架 + 单一 `bash` + 把决策权交给前沿模型**。它的核心 runtime 约 2.5 万行 Python（`FreeHand/src`），`FreeHand/src/freehand/prompt.md` 只有 7 行，明确声明“只有一段极简说明、一个 bash 工具，怎么做、怎么用上下文全由你决定”。

需要纠正的两个常见误解：

1. **FreeHand 不是 GUI/computer-use 优先项目**。它没有内置截图 grounding 工具；模型只有 bash。它的 OSWorld 成绩来自外部评测框架接入环境，模型通过 bash 驱动环境脚本。
2. **它的仓库明确拒绝 plan/todo/subagent**（`FreeHand/AGENTS.md` 明确禁止加入 plan、todo、subagent 工具）。它的公开基准总分（如 Terminal-Bench 4 上 GPT-6-astra 57.1%、$3.34/task；同页 GPT-6 Sol 参考档 29.2%）是作者自报汇总，仓库内没有公开的逐题任务结果与独立 scorer，且不同模型/8h 预算的数字不能直接和截断预算的本地试跑比较。Jeeves 自己的配对研究提供了更可靠的同模型对照。

核心机制与出处：

- **可编辑上下文（前沿模型特化）**：模型可直接编辑框架落盘的 transcript 文件来删改、压缩或重组上下文，框架在下一轮发送模型版本（`prompt.md:5`）。为防止弱模型改坏配对和角色顺序，`FreeHand/src/freehand/runtime/agent.py` 有 `repair_tool_pairs`（为未配对 call 补占位、丢弃孤儿 tool result），以及压缩归档与拒绝不缩容摘要的逻辑。FreeHand README 自己也承认弱模型上传统 harness 可能更好。
- **每轮计量状态行**：每轮在上下文末尾追加一行（turn 号、当前上下文大小、累计 token/成本、耗时，约 `agent.py` 每轮组装处），让模型在做决策时知道自己还剩多少上下文和预算。不做强制停止指令。
- **bash 的 `description` 字段**：交互模式下 `bash` schema 要求一个简短人话 `description` 作为步骤标题展示在 UI，headless 模式不带该字段（`FreeHand/src/freehand/runtime/agent.py:277-324`），不增加额外模型调用。
- **模型与传输自愈**：`FreeHand/src/freehand/runtime/providers.py` 在 wire 层清洗非法 thinking（无 signature）、畸形图片块、合并相邻同 role 的 tool result，**不修改持久历史**（`:1370-1414`）；图片或 reasoning 被 provider 拒绝时剥离重试（`agent.py:1947-1971`）；`_StallWatch` 只把真实 reply data 视为活性，SSE 心跳/注释不算活跃，超时切断重连（`providers.py:564-630`）。Anthropic 原生断点按缓存前缀稳定性摆放（`providers.py:1284-1312,1466-1575`）。
- **重试策略**：`agent.py:1212-1302` 按错误码、网络异常分类退避，支持 `Retry-After`；但默认可无限重试断网，适合实验脚本，不适合预算硬约束产品。
- **无损 calltrace**：`FreeHand/src/freehand/runtime/calltrace.py` 用内容寻址 blob 和增量哈希记录每次 attempt，`freehand trace --verify` 能按 SHA 精确重建当时实际发出的请求载荷，同时避免重复存储未变化的大段上下文。
- **持久 MCP stdio daemon**：`FreeHand/src/freehand/mcp.py:48-55` 保持 stdio MCP server 常驻，让模型仍通过 bash 调用 CLI 但不必每次重启 server 进程。
- **交互式工作台与回滚 UX**：`FreeHand/docs/workbench.md` 提供 diff 行评论加入输入框草稿、三方合并回滚（保留用户后来改动）、“Put them back”（恢复刚被回滚掉的修改）、跨 provider 的 `/model` 会话内切换（转换 transcript，丢弃不兼容 reasoning 并明确提示）。注意 headless 跑分路径 `run_headless` 会绕过交互快照，不应把跑分时的低耗时误当作回滚免费。

### 2.5 Jeeves 当前基线

架构事实见 [architecture.md](../architecture.md)。代码组织为四层七个 crate：`clients/`（CLI/TUI/ACP、Web、Desktop Electron）、`jeeves/`（唯一产品 crate，含 `GeneralHost`、`workbench/`、identity、task、memory、commitments、followups、handoff、service、`jeevesd`）、`engine/`（`kernel`、`models`、`runtime`）、`environments/`（`digital` shell、本地 desktop pipe 与 `physical` 模拟设备）。

已核实的当前能力：

- **内核状态**：`AgentState` 只持 `history/phase/usage`；一个回复内多个 `bash` 调用先整组参数校验，环境内顺序执行并在调用间检查取消（`jeeves/src/workbench/env.rs:396-412`）。
- **模型连接**：支持 OpenAI Chat（含 DeepSeek）、OpenAI Responses（含 WebSocket 与 HTTP fallback，桌面控制 lane 已实现 `response.steer`）、Anthropic Messages。流式文本在失败时通过 `StreamReset` 撤回临时展示（`jeeves/src/workbench/turn.rs:60-71`）。
- **审批**：工作台模型面只有一个 `bash`；`clarify`/`review` 请求和敏感命令可触发整组暂停。审批绑定目录 `cwd` 的 dev+ino、配置、hooks、快照 revision，并先持久消费授权再执行（`jeeves/src/workbench/decision.rs:187-308`）。审批卡可内联编辑命令（`revise`）或在组内改口。
- **恢复与快照**：journal 先写 intent 后写 receipt，区分 confirmed/unconfirmed，重启时丢失或不确定记录进入人工 review；私有 bare Git 快照支持 preview plan token、三方合并、选择性恢复与 `put-back`（`jeeves/src/workbench/rewind.rs`）。
- **上下文**：`Window::view` 保留最近 6 组完整输出，压力下折叠更早且有 backing log 的成功输出并附 log 路径；溢出或主动压缩走 `compact_stored`（`jeeves/src/workbench/context.rs`）；宿主提供 `context_action("drop"/"edit")` 修改投影（UI/TUI 用）。`$JEEVES_TURN_STATUS` 向模型暴露 elapsed/context/usage。
- **安全默认**：Native 默认以本机账号权限执行，新 macOS 会话可选 `sandbox-exec` 隔离（无网络、不可 resume 切换、禁 hooks/MCP）；Linux 显式拒绝不支持的隔离模式。子进程环境白名单清洗已存在（`jeeves/src/workbench/shell.rs`）。公网网页只读接口 `read-public` 强制 HTTPS、GET、禁重定向并限 2 MiB，正文以不可信数据隔离提示返回。

## 3. 横向对比矩阵

### 3.1 循环、工具与上下文

| 维度 | Codex | OpenCode | Hermes Agent | FreeHand | Jeeves 现状与差距结论 |
|---|---|---|---|---|---|
| 模型面工具 | 多工具 + 动态 MCP + 插件 | 多工具 + 插件（LSP 运行时当前缺失） | 41+ 工具、49 工具集 | 仅 `bash` | Jeeves 仅 `bash`，与 FreeHand 同路线，**不构成短板** |
| 组内/回复内执行 | 流未结束即并发调度，按读写锁互斥 | 多工具按元数据并发与事件流 | 路径冲突分段并行 + 护栏 | bash 多调用/串行 | Jeeves 组内顺序执行、整组先校验，安全保守；不透明 bash 不宜盲目并行 |
| Steering / 中断 | `turn/steer` + `expectedTurnId`，claim abort | 持久 inbox `steer/queue`，边界消费 | 平台消息打断 + 循环内检查 | 交互取消 + 流内请求标识 | Jeeves 有中断与两轮间输入收集；缺持久 inbox、`expectedTurnId` 与普通 lane 的生成中插话；ACP 审批断链 |
| 压缩 | 本地/远端 V2 多路径，保留近期用户消息预算 | usage 锚点 + 收缩阶梯 + 分级丢最老 + 标题校验 | 无 LLM 预裁剪 + 原话保留 + 检索指针 + 确定性降级 | 模型自编辑或 LLM 摘要，归档并拒绝不缩容 | Jeeves 无 LLM 摘要可选且默认关，**但 60k 截断会丢中段、近期组拍平成文本、无标题/缩容校验、归档指针不明确** |
| Token 预算 | 窗口与压缩阈值分离，软阈值+硬上限 | provider usage 锚点 + 增量估算 + `max_output` 拟合 | 分类压缩 + token 预算护栏 | 每轮计量行 + 成本状态 | Jeeves kernel `bytes/3` 与 host `chars/4` 口径不一，`keep_recent` 不改 `Window` 的 6 组常量；普通 turn 无拟合 `max_output` |
| 缓存经济学 | 共享缓存 key、prompt 结构按前缀排序 | 模型级 cache 断点与 effort 标记 | 缓存 TTL 追踪（另有付费 warmer） | 断点随前缀稳定性摆放，缓存经济学内建 | Jeeves 对 DeepSeek/Responses 前缀有优化，但 Anthropic 无 `cache_control`；压缩/编辑后前缀重置成本未量化 |

### 3.2 可靠性、安全与长任务

| 维度 | Codex | OpenCode | Hermes Agent | FreeHand | Jeeves 现状与差距结论 |
|---|---|---|---|---|---|
| 重试与限流 | `RetryPolicy` 分类重试，遵守 `Retry-After` | `model-retry` 分类退避 | 错误分类 + 凭证轮换 + fallback 阶梯 | 分类退避 + `Retry-After`，断网可无限重试 | **429/5xx 与 `Retry-After` 完全不处理**，`Incomplete` 原样重试 3 次，输出限长与网络截断混同 |
| 流活性与中断恢复 | provisional/accepted 边界，启动预热 | 显式 attempt outcome，启动收敛 stale 状态 | 数据活性看门狗、空闲超时、退化检测 | `_StallWatch` 忽略心跳 | Jeeves 有 `StreamReset` 撤回临时文本；固定 120s read timeout，缺少只按真实数据计时的活性看门狗与 UI 重试倒计时事件 |
| 崩溃/副作用恢复 | rollout 落盘强，非外部写幂等账本 | 持久 DB 消息/工具状态收敛 | 多层 ledger + 重启断路器 + 进程收养 | 补占位错误并提示模型重跑 | **Jeeves 领先**：intent/receipt journal、unknown 停 `Waiting`、绝不重放 |
| 后台/长任务 | 任务生命周期与后台代理控制面 | 持久 Job 表与后台任务状态 | 受管后台进程 + PID/start-time 收养 + 超时提升后台 | 偏单任务 bash，长跑依赖外部 | **明显缺口**：超时杀进程组，模型自行 `nohup` 后脱离 journal 追踪 |
| 沙箱与审批 | OS 沙箱 + 沙箱拒绝后精确提权 + execpolicy | shell 解析器权限 + opaque 禁永久授权 | hardline 底线 + 扫描不全转人工 + 容器隔离 | 无沙箱无审批（信任模型+备份回滚） | Jeeves 审批绑定最严；但 Native 无沙箱、Linux 无内置隔离、`sensitive()` 靠字符串词表 |
| 凭据保护 | 凭据文件规则、环境策略 | 环境变量与权限规则 | 子进程环境清洗 + 浏览器凭据句柄盲填 | 环境白名单/脱敏 | Jeeves 已有 env 白名单与日志不回显部分保护；CLI 输入 key 仍回显；浏览器/桌面无模型盲填保险库 |

### 3.3 扩展、产品与评测

| 维度 | Codex | OpenCode | Hermes Agent | FreeHand | Jeeves 现状与差距结论 |
|---|---|---|---|---|---|
| MCP / Skills | 工具延迟暴露与字节预算，skills frontmatter，hooks 平台 | MCP 连接池、skills、插件生命周期 | 工具集按场景裁剪，技能创建/补丁/curator 治理 | MCP 常驻 stdio daemon、skills | Jeeves skills 按需读全文（好），MCP 走 bash CLI 但 stdio 每次重起、缺常驻会话 |
| 编辑器 / 协议 | 丰富 app-server JSON-RPC、TUI、IDE | TUI/Web/Desktop/SDK、事件流完善 | 21 渠道 gateway、ACP 权限桥接 | ACP、CLI/TUI、`freehand web`、Electron | Jeeves CLI/Web/Desktop 共享 host 路径（好）；ACP `waiting_for_user` 只回文本并 `end_turn`，无 `request_permission` |
| 变更审阅与撤销 | TUI diff、rewind/fork | 快照/revert（本版本部分路径简化） | 文件变更追踪 | 三方回滚、Put them back、diff 行评论 | Jeeves 快照、三方合并、put-back 已强；可补 diff 行评论入草稿、非 Git 兜底 |
| 评测公开纪律 | 大量 wiremock/快照测试，外部基准 | 协议测试、cassette 重放强；答案质量榜少 | 专题 eval 极丰富，防复发文化强 | 自报 5 基准汇总，无逐题公开记录 | Jeeves 评测方法学严谨（hidden grader、pass/delivery 分离），但公开六题被反复调参、无当前 HEAD live 基线、缺 cassette 与压缩召回门 |
| CI 与离线门禁 | 大规模自动化 CI | 录制回放纳入 CI | 大量单元测试（主路径外历史测试复杂） | runtime 单测 + trace verify | **当前 HEAD CI 因 `just rehearse` 缺失必失败**，`check-ui` 未进 CI 且漏 `weekly.cjs` |

## 4. 必须保留的 Jeeves 优势（非回归不变量）

后续任何优化都不得突破以下不变量。若一项优化需要违反其中一条才能成立，默认判定为不值得做：

1. **模型决策、内核记事实、宿主管权限与恢复**（[AGENTS.md](../../AGENTS.md)、[architecture.md](../architecture.md)）。内核只拥有 `history/phase/usage`、状态转移与调用配对；审批策略、沙箱实现、模型路由重试、后台进程表都在 host/environment/adapter 层。
2. **模型面保持单一 `bash` 动作**，一次回复允许多个调用，整组参数无侧效校验。不重新引入第二套并行 shell 环境或平行的 read/edit/grep 工具集。
3. **绝不自动重放不确定写操作**。`Pending` 保持 `Waiting`；命令 journal 在 dispatch 前落 intent、完成落 receipt；重启时丢失或不确定记录只走 review。受管后台进程扩展时也必须遵守同一规则。
4. **审批由人类授予且绑定原始上下文**：批准请求不可被模型授予；释放前校验目录 inode、配置、hooks、快照 revision；先持久消费再执行；rewind/branch 不继承已消费授权。
5. **交付、命令成功、独立验收分开记账**：模型声称完成不等于验收通过；`verify` 绑定 revision，过期失效；错误退出码不能改写成成功，也不能替模型决定“它其实已经做完了”。
6. **无隐藏模型调用、无付费保活、无默认开启的模型监督者**：任何新增模型请求（压缩、建议、技能草稿）必须显式触发或明确 opt-in、可独立计量、计入预算并留下审计记录。
7. **真实命令安全边界如实说明**：不把 cwd 说成沙箱，不把审批说成沙箱，不支持的隔离模式显式报错而不是悄悄降级为 Native。

## 5. 差距与问题的分级清单

### 5.1 P0-A 工程门禁与文档基线漂移

以下问题已逐行核实，属于不需要模型预算即可确认的事实：

1. **CI 引用已删除的 recipe**：[.github/workflows/ci.yml](../../.github/workflows/ci.yml) 第 24 行执行 `just rehearse`；该 recipe 原先运行 `cargo run --locked -p jeeves-kernel --example minimal`，在 `738a2f00`（"Remove the offline kernel example references"）中已随 example 从 [justfile](../../justfile) 一并删除。实测 `just --summary` 无 `rehearse`。按现状，新 push 的 CI 跑到该步必失败。
2. **能力套件数量与内容过期**：当前 `evals/capabilities/run.py` 为 **24 个 case（Harness 17 个）**，`replace` 工具已移除；但 [evaluation.md](../evaluation.md) 第 41 行、[harness.md](harness.md) 第 106 行和 [evals/capabilities/README.md](../../evals/capabilities/README.md) 仍写 25/18 与 checked replacements。`evals/capabilities/README.md` 声称由测试校验 README 数量，实测并未锁住文档数字。
3. **TUI `!` 行为与文档相反**：[clients/cli/src/tui.rs](../../clients/cli/src/tui.rs):947-952 的 `!` 调用 `run_shell_command(..., false)`，恒为 `share=false`；[local-execution.md](../local-execution.md):143 写的是 `!` 加入下一轮模型输入、`!!` 不加入。Web 端实现与文档一致。
4. **浏览器测试未进 CI 且漏文件**：`justfile` 的 `check-ui` 没有执行已存在的 `clients/web/tests/weekly.cjs`；CI 只跑 `just check`（其中 `check-web` 是 JS 语法/嵌入资源检查，非 Chromium 交互测试）、`smoke-native`、`check-harness`、`rehearse`（已失效）和 Python 校验，Chromium 套件只在本地可选执行。
5. **CLI 输入密钥明文回显**：[local-execution.md](../local-execution.md):106 已承认 CLI 读取 API key 时未关闭终端回显，存在终端录屏/旁观泄露风险。
6. **live 基线未随 HEAD 更新**：[evaluation.md](../evaluation.md) 推荐的基线仍是 `66c8eb21`（基于 `738a2f00` + 本地改动）；此后 HEAD 已前进多个提交（决策卡、审批策略、`0749c65a` 桌面评测），且工作树另有未提交改动。当前二进制没有新的同协议 live 对照数字。

### 5.2 P0-B Anthropic 与模型协议正确性

1. **Anthropic thinking 状态完全丢失**：`engine/models/src/anthropic.rs`（[链接](../../engine/models/src/anthropic.rs)）：
   - `encode`（`:27-101`）在 `:59-74` 只生成 `text` 与 `tool_use` content block，不回放历史 thinking 块或 `signature`；
   - `Stream::push_with`（`:165-171`）收到 `thinking_delta` 只向外发 `Delta::Reasoning` 供 UI 显示，没有存入 state，也不处理 `signature_delta` / `redacted_thinking`；
   - `finish`（`:228`）把 `Reply.state` 写死为 `Value::Array(vec![])`；
   - 请求体从不发送 `thinking`、`output_config` / effort 字段，`max_tokens` 硬编码 `8192`（`:86`），无 `cache_control` 断点。
   结果：Claude 系列无法真正使用扩展思考与 effort 设置；启用思考的服务端要求 thinking block 与 tool_use 连续配对时，Jeeves 回放会违反协议或被降智。
2. **输出限长被误判为传输截断并原样重试**：
   - Anthropic `stop_reason == "max_tokens"` 返回 `Error::Incomplete`（`anthropic.rs:205-207`）；
   - Chat `finish_reason == "length"` 返回 `Error::Incomplete`（`engine/models/src/chat.rs`）；
   - Responses `status == "incomplete"` 除桌面 `steered` 外返回 `Error::Incomplete`（`engine/models/src/gpt.rs`、`responses.rs`）；
   - `Client::send`（[engine/models/src/lib.rs](../../engine/models/src/lib.rs):583-588）对 `Incomplete` 最多原样重试 2 次（共 3 次请求），既不增大输出上限，也不做续写。同样输入和同样上限大概率重复截断，白付 3 次输入成本。相比之下 OpenCode 用独立的 `OutputLimit` outcome 拟合 `max_output` 并处理限长收尾。
3. **`ContextLimit` 识别面过窄**：`receive`（`lib.rs:657-675`）只在 HTTP 400 且 JSON 满足 `error.code == "context_length_exceeded"` 且 `usage/output/choices` 全 null 时返回 `Error::ContextLimit`。Anthropic 常见的 `type: invalid_request_error` + `"prompt is too long"`、Bedrock 或第三方兼容网关的变体不会进入 `turn.rs` 的 `window.on_overflow` 或压缩恢复分支。

### 5.3 P0-C 限流、流活性、重试与预算耗尽

1. **429/5xx 无重试，`Retry-After` 未读取**：`lib.rs:677-679` 对非 2xx（除特判 400）直接返回 `Error::Http(status)`；`engine/models` 中没有 `Retry-After` 解析。Jeeves 的 Harbor 多任务实测中 7/14 题因 429 直接无法执行（`evals/cross-agent/studies/harbor-tb4-gpt-multitask/README.md:26-40`）；决策点实验亦出现 40 槽位 11 次 TLS 中断（[harness.md](harness.md):129）。注意该轮同时有 `insufficient_quota/credit_balance_exhausted`（充值前不该重试）和普通 RPM/TPM 限流（应遵守 `Retry-After`），当前未区分。
2. **重试无 UI 反馈且无抖动**：现有固定 `250ms * 2^(attempt-1)` 退避没有 jitter、不尊重服务端建议；重试期间没有 `GeneralEvent::RetryScheduled`，用户在 UI 上只能看到转圈或静默。
3. **流活性依赖底层 read timeout**：固定 120s read timeout 在网络持续收到 SSE `: ping` 注释或 keepalive 字节时会反复重置，无法发现“连接活着但模型数据已停滞”。FreeHand 的 `_StallWatch` 专门区分真实 reply data 与心跳字节。
4. **外部预算拒绝路径有缺陷**：`allow(bytes)` 返回 false 时 `send` 返回 `Error::NotSent`（`lib.rs:575-576`）。在 `send_reply`（`:605-611`）中 `Err(Error::NotSent) if last.is_some()` 会把上一次缓存的空回复 `last` 直接返回！其余情况下也只是一条笼统模型错误。P0–P3 实验中两个未交付任务都因 reserve 超过 192,000 输入上限而在没有最终答复的情况下结束（[flash-p0-p3 README](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md):49-50）。

### 5.4 P0-D 压缩丢信息与上下文预算口径

1. **60k 截断丢的是“最靠近保留尾部的旧中段”（已核实代码缺陷）**：`compaction_split`（[jeeves/src/workbench/context.rs](../../jeeves/src/workbench/context.rs):72-103）计算 `recent` 后，从 `history` 索引 0（最老）开始向后拼 `older`，预算 `left` 不够时在第 94-96 行直接 `break`：
   - 保留下来送摘要的是最开头约 60k 字符；
   - **被丢弃的是第 60k 字符之后、最近保留尾部之前的所有组**——这通常是任务后半段的调试结论、错误尝试和方向修正；
   - 而替换后的提示词第 343 行却告诉模型 `"earlier files, decisions and constraints are preserved."`，与事实不符。
2. **近期保留并非原生 verbatim**：`group_text(group, true)`（`:45-66`）把用户消息、工具名/命令、输出序列化成一段带标签的普通字符串，再在 `:345-349` 拼进唯一的 `stored.prompt` 字符串中，同时 `stored.state = None`（`:341`）清空原生 replay state。工具调用不再是结构化的 tool_use/tool_result 对，用户目标只按截断后的文本参与摘要，没有独立的原文保留段。
3. **摘要质量与失败处理不严**：
   - 仅检查 `summary.is_empty()`（`:334-337`），不检查必需标题是否存在，也不检查摘要体积是否真的小于被替换历史；
   - 固定传 `low` effort（`:311`）；
   - 主动压缩调用 `let _ = self.compact_stored(...).await;`（`jeeves/src/workbench/turn.rs:289`）忽略错误，同时 `summary_attempted` 已为 true，导致后续同轮真实触发 `ContextLimit` 时 `!summary_attempted` 条件不满足，不再做压缩恢复（这是为了防止重复计费的有意设计，但忽略了“主动压缩本身失败、什么都没改”的情形）。
4. **预算口径不一致**：`engine/kernel/src/context.rs` 定义 `const RECENT_GROUPS: usize = 6;` 并用 `bytes.div_ceil(3)` 估算；host `context.rs` 的 `needs_summary` 用 `chars.div_ceil(4)`；`keep_recent_tokens` 配置只传给压缩切分，不改变 `Window::view` 固定保留 6 组的行为。

### 5.5 P0-E 交付效率、尾部成本与桌面证据

外部公开宣传和本地实测必须分开看：

1. **同模型同任务的六题 DeepSeek Flash 对照**（[flash-paired README](../../evals/cross-agent/studies/flash-paired-20261221/README.md)）：

| 组 | 独立通过 / 交付 | 请求数 | Token 总数 | 总耗时（秒） |
|---|---|---|---|---|
| Jeeves 基线 | 5/6 / 5 | 55 | 403,876 | 178.211 |
| FreeHand 0.1.6 | 4/6 / 4 | 53 | 514,503 | 126.768 |
| Pi 1.5.0 | 5/6 / 5 | 54 | 625,817 | 155.719 |

   在四家共同交付的 4 题上，Jeeves 39 次请求 / 102.558s，FreeHand 29 次请求 / 52.110s，Jeeves 慢 50.448s，其中模型等待差占 **70.9%**（`:28-43`）。中继缓冲了完整响应，现有数据无法把差异拆成 TTFT、排队、推理与生成时间。
2. **P0–P3 候选优化未过全量验收**（[flash-p0-p3 README](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md)）：公共 4 题请求降到 30、耗时降到 44.774s（短时优于 FreeHand 参考），但全六题交付从 5 降到 4，总 token 增加 27.64%（403,876 → 515,509）。两个未交付题消耗 370,274 token：Django 11087 在第 3 请求已出现全部 20 个参考源码特征行，后续 10 次请求中 6 次无新源码/测试特征仍不编辑；Sphinx 10466 在第 11 组已获得独立验收通过的补丁，随后因额外失败信号又做 4 次无新修订的动作直到预算耗尽（`:45-51`）。之后 `replace`、repeat marker 和改过的指令被撤回，当前基线又退回原始指令。
3. **语义停滞而非字节级死循环**：同报告第 51 行明确指出 58 次工具启动中**没有任何完全重复的命令或非空输出**。这意味着照搬 Hermes 的精确重复工具 guard 抓不到 Jeeves 的核心失败模式。
4. **Terminal-Bench 4 实测**：
   - 单题 `foodstuff-beta-activity` 首次 5 家 pilot（288s 上限、Rosetta x86 模拟）：所有 agent 两模型全 0 分；Jeeves 是唯一在 DeepSeek 和 GPT 上都按时正常退出的 agent（[freehand-harbor-pilot README](../../evals/cross-agent/studies/freehand-harbor-pilot/README.md)）。
   - 多任务 GPT-6.2-sol 采样（480.96s 上限）：有效完成 3/7 通过（含超时 3/9），与 FreeHand README 的 GPT-6 Sol 参考 29.2% 差异不具统计显著性（单边二项检验 p≈0.335）；另有 7 题被 API 额度耗尽 429 阻断。`intrastat-meldung` 单题 78 次模型调用、2,985,674 输入 token、估算约 $30.6，导致整体估算均值约 $6.99/task（`cad-model` 与 `interleaved-vigenere` 481s 超时）（[harbor-tb4-gpt-multitask README](../../evals/cross-agent/studies/harbor-tb4-gpt-multitask/README.md)）。FreeHand 的 57.1% 来自 GPT-6-astra、63 题全集与 8h 预算，不能与本实验直接比较。
5. **桌面与实时语音证据**：公开结果表 `evals/desktop/results.md` 中 12 个带通过标准的 public Arena 游戏为 0/12（桌面专项结果页注明主要瓶颈不在初始 GUI 速度）；`evals/studies/skydive-paired/README.md` 中 Jeeves 总分高于 MiniSkydive，但 Audio-visual 组明显落后（91 vs 286）。当前工作树正在大改桌面控制与语音链路，这些数字只代表各自实验构建，不能当作当前未提交版本的结论。

### 5.6 P1-A 后台进程、持久队列、steering 与 ACP

1. **无受管后台进程**：命令超时直接终止进程组（`environments/digital/src/shell.rs`），宿主没有后台 job 生命周期管理。模型若用 `nohup` 绕过，命令立即返回 0 并生成确认收据，而真正干活的子进程已脱离 journal、快照取消和桌面/服务关闭语义。Harbor 任务 481s 超时和长时间编译任务正卡在这里。
2. **队列在内存中**：`jeeves/src/workbench/session.rs` 的 `queue_for` / `pending_for` 把 steer 队列和 next-turn 队列存在 `HostInner` 的 `HashMap<String, Arc<Mutex<Vec<String>>>>` 中。守护进程或服务重启后队列全部丢失；消息没有持久 ID、没有幂等去重、没有 `expected_turn_id` 目标校验。
3. **普通 workbench 的 steering 延迟到决策边界**：`steer` 只在 `collect_input` 决策边界被取走；生成中的 Responses 原生 `response.steer` 只在桌面控制 lane 使用。OpenCode/Codex 的 steer 语义清楚区分“尽快打断当前生成”和“当前组结束后接着做”。
4. **ACP 审批断链**：`clients/cli/src/acp.rs:566-578` 在 `turn.status == "waiting_for_user"` 时只发送一条纯文本说明并返回 `stopReason: "end_turn"`，没有调用 ACP `session/request_permission`。在编辑器里运行 Jeeves 的用户遇到审批只能切回 Web/CLI 手动处理，且该 turn 已经退出。ACP 错误也只回 `-32603 "The turn failed or reached a usage limit."`，丢掉结构化失败原因。
5. **组内执行与取消边界**：组内顺序执行本身是合理安全取舍，不建议为并行而盲目并发不透明 bash。但当环境取消发生在两条命令之间时，已完成命令有回执、未执行命令在宿主侧补齐或保持待决，需确保 UI 和 ACP 展示都能准确区分“命令被拒绝”“命令取消未执行”和“命令结果未知”。另外进程取消直接 SIGKILL 进程组，不给工具清理临时文件或刷新缓冲的机会。

### 5.7 P1-B 隔离边界、审批解析、凭据与 MCP 生命周期

1. **隔离平台覆盖窄**：Native 为默认；macOS `sandbox-exec` 隔离只限新会话且不支持 network/MCP/hooks/resume；Linux 上请求隔离会直接拒绝（`jeeves/src/workbench/shell.rs` 与 [SECURITY.md](../../SECURITY.md)）。用户跑不可信开源项目时只能依赖外部 Docker/VM，工作台没有内建的外部容器执行 profile。
2. **`sensitive()` 是字符串词表启发式**：`jeeves/src/workbench/decision.rs:41` 起的 `sensitive` 用 `EFFECTS` 等关键字扫描命令文本，注释也承认用启发式识别链式和简单引号包装。它会被 shell 变量、间接脚本路径、编码参数等绕过，也可能把包含敏感单词的普通文本误判为敏感操作。
3. **没有不可绕过的硬底线**：Jeeves 有 `confirm`/`always`/`confirm_all` 等审批策略，但缺少 Hermes 那种连 approve-all 也不放行的 hardline floor（例如清空 `JEEVES_HOME`、覆盖当前运行的 `jeeves`/`jeevesd` 二进制、磁盘毁灭性写入）与“命令无法解析时强制人工复核”规则。
4. **凭据与模型盲填**：Jeeves 已有子进程环境白名单（好），但 `read` API key 回显未关；做网页或桌面自动登录时，模型需要密码就只能自己输入或通过 bash 读取环境变量，明文密码会进入模型上下文、journal 命令文本和会话 transcript。Hermes `browser_vault` 的“模型只拿 handle、执行层校验 origin 并注入密码”完全绕开了这个泄露面。
5. **MCP stdio 每次重启**：`jeeves/src/workbench/mcp.rs:222-327` 每次通过 bash CLI 调 MCP 工具时为 stdio server 起一个新子进程（60s 超时）。有状态 server（已登录浏览器、数据库事务连接）无法保持状态，慢启动 server 每次都付出握手开销。

### 5.8 P1-C 回放测试、请求快照与压缩召回评测

Jeeves 的独立 hidden grader 和离线能力脚本 `evals/capabilities/run.py` 已比多数对手强，但底层模型协议测试仍缺三件基础设施：

1. **无 HTTP/WebSocket 级 cassette 录制回放与自动脱敏**：现在模型单测多靠手写 JSON/SSE 字符串，难以覆盖 Anthropic thinking/signature 交错流、Responses WS 断流回退、`Retry-After` 头、`response.incomplete` 以及非标准兼容网关错误体。OpenCode 的 `packages/http-recorder`（CI 无 cassette 即失败）和 Codex 的 wiremock SSE 测试证明这类基建能直接防协议回归。
2. **缺模型可见请求的 golden snapshot**：Jeeves 测试常断言“状态字段是否正确”，较少把整个发给模型的 request（instructions + messages/history + tools + native replay 字段）规范化后做快照。压缩丢中段、resume 后顺序变化、context edit 破坏 native state 这类问题，用 Codex `context_snapshot.rs` 式的整请求快照最容易一眼发现。
3. **缺压缩召回与记账回放专项评测**：Jeeves 目前没有把“压缩前事实问答 → 只给压缩后上下文让全新模型回答 → 对比纯摘要与摘要+检索”作为门禁（Hermes 的 compaction recall eval），也没有“用固定假 usage 回放验证压缩阈值与预算扣费”的专用测试。同时公开六题已被多轮调参污染，没有稳定未见任务集做泛化验证。

### 5.9 P2 可选体验与模型自治实验

以下不是当前最优先事项，但值得在 P0/P1 完成后以受控实验验证：

1. **`bash` 的人话 `description` 字段**：借鉴 FreeHand `agent.py:277-324`，交互模式下给每条 `bash` 调用加一句短描述用于 UI 标题。风险是改变工具 schema 和请求前缀，可能反过来影响模型行为，必须离线 A/B 后决定；headless 基准路径不携带。
2. **上下文明细可视化与 diff 行评论**：后端 `context_detail` 已返回每个 exchange 的字符数、token 估算与可编辑性（`workbench/context.rs:105-180`），Web 可展示各项 token 占比、哪些组已被压力折叠、压缩前后节省量；Changes 面板支持对选中 diff 行写评论放入 composer 草稿（用户确认后再发送）。
3. **受控的模型上下文自管理（仅前沿模型试验）**：FreeHand 的招牌是直接编辑 transcript，但它自己承认弱模型效果会反转。Jeeves 不必开放原始 session 文件写入；可以利用已有的内核安全操作 `context_action("drop"/"edit")`，设计一个仅在宿主空闲决策点执行、写审计回执的模型触发入口，做小规模配对 A/B。若不能稳定提升交付或降低每成功 token，立即不做。
4. **用户显式触发的技能草稿沉淀**：借 Hermes `skill_manager_tool.py` 的 frontmatter、大小限制、安全扫描、pin/备份机制，提供手动命令“根据本会话生成技能草稿到待审目录”。不做每 N 轮后台自动 fork 复盘（隐藏 30K token 调用）。
5. **非 Git 工作区的轻量快照兜底与 Worktree 流程**：无 Git 目录提供小文件内容寻址的有限回滚兜底；在 Git 仓库中提供显式用户触发的分支/worktree 隔离操作（复用现有 host 能力，不进内核）。

## 6. 详细实施方案（设计卡）

本节给出每项改动的边界、设计要点、落点文件、测试与验收/回滚条件。卡片按依赖关系编号 D0–D9，不代表同一批全部合并。

### 6.1 D0 工程门禁与文档基线修复

- **范围与边界**：只改 CI、justfile、CLI 局部行为、文档和静态脚本；不改 kernel，不改模型协议。
- **具体动作**：
  1. 删除 [.github/workflows/ci.yml](../../.github/workflows/ci.yml) 中的 `- run: just rehearse`；为替代其“离线恢复演示”初衷，改跑已存在的显式测试，例如 `cargo test --locked -p jeeves --test workbench`（实施前先运行确认测试名与耗时）。
  2. 统一能力套件数量来源：在 `evals/capabilities/run.py` 或测试中断言 README 中的 case 数字与实际 `cases` 注册表一致；同步更新 [evaluation.md](../evaluation.md)（及 `.zh.md`）、[harness.md](harness.md)（及 `.zh.md`）和 [evals/capabilities/README.md](../../evals/capabilities/README.md)，删除对 `replace` 的现行描述（保留历史实验记录中的 `replace` 原文不改，但注明为历史构建）。
  3. 统一 TUI 与 Web 的 `!`/`!!` 语义：要么按文档让 TUI `!` 传 `share=true`（并把输出作为下一轮输入），要么修正文档为 `!` 仅本机显示；推荐对齐 Web 已有行为并加单元测试。
  4. 把 `node clients/web/tests/weekly.cjs` 加入 `justfile` 的 `check-ui`。评估在 CI Linux job 增加一个安装 Playwright Chromium 的 `ui` job（用 loopback fixture，无外部网络模型调用），若不急于扩 CI 耗时，至少在 PR 模板与 [CONTRIBUTING.md](../../CONTRIBUTING.md) 明确要求本地跑 `just check-ui`。
  5. CLI 密码输入改用无回显读取（Rust `rpassword` 或 termios 关闭 ECHO 并恢复，优先选零新依赖或成熟最小依赖方案，检查终端非 TTY 时的 pipe 输入兼容）。
- **测试与验收**：`just check-docs`、`just check`、`python3 -B evals/capabilities/run.py --suite harness`；确认 CI workflow 中每个 `just <recipe>` 都在 `just --summary` 中存在。
- **回滚**：纯门禁与文案修复，无行为回滚风险；`!` 改动保持向后兼容提示。

### 6.2 D1 模型错误分类、重试预算与预算终态

- **范围与边界**：全部在 `engine/models`（错误类型、HTTP 状态与响应头解析、退避策略）和 `jeeves/src/workbench/turn.rs` / `usage.rs`（事件透传与终态映射）完成。内核只看到 `Model` trait 的最终 `Result`，内核状态机不增加重试循环。
- **错误分类扩展**：在 `engine/models/src/lib.rs` 的 `Error` 中拆分/细化：
  - `Incomplete`：仅表示网络/SSE 流在终止事件前断开（可安全重试，走 provisional `StreamReset`）；
  - `OutputLimit`：表示模型正常返回但因 `max_tokens` / `length` / `max_output_tokens` 截断（**不进入同请求盲重试**）；
  - `RateLimited { retry_after_ms: Option<u64>, quota_exhausted: bool }`：429 时解析 `Retry-After` 秒数或 HTTP-date，以及错误体 code/type（如 `insufficient_quota`、`credit_balance_exhausted`、`billing`）区分额度耗尽与速率限制；
  - `Overloaded`（503/529 等）、`ContextLimit`（由各 adapter 提供 wire 级匹配器，见 D2/D3）、`Http(StatusCode)`（其余 4xx 不重试）、`Transport` / `Interrupted`。
- **有界重试策略（adapter/host client 层）**：
  - 可重试集合：连接失败、请求未确认发出的网络错误、流中断（在工具未 dispatch 前，Jeeves 已保证工具只在完整 `Reply` 后执行）、RPM/TPM `RateLimited`（`quota_exhausted=false`）、502/503/504/529 等临时服务端错误。
  - 不可重试：`insufficient_quota` / 余额耗尽、401/403 鉴权、400 参数错误、`ContextLimit`、`OutputLimit`、`NotSent` 预算拒绝。
  - 退避：优先 `Retry-After`（上限封顶，如 60s），否则指数退避 0.5s、1s、2s、4s 上限并加 ±20% jitter；最多重试次数默认 3（不含首次）与单次模型请求总重试耗时上限（如 90s）双重封顶；尊重取消 future，sleep 用 `tokio::select!` 监听取消（当前 sleep 在 future 内被 drop 即可取消，但保留显式接口更清晰）。
  - 观测：每次计划重试时向 observer/事件流发 `RetryScheduled { attempt, delay_ms, reason }` 或等价 `RequestEvent` 映射，Web/TUI 显示倒计时；`Meter` 保留每次实际发出的尝试与已上报 usage（现有 `RequestEvent::Reported` 去重逻辑保留）。
- **预算耗尽终态**：
  - 修复 `send_reply` 中 `Err(Error::NotSent) if last.is_some()` 返回旧空回复的分支；`NotSent` 绝不转换成模型回复。
  - 宿主把因外部预算 reserve 被拒绝终止的 turn 映射为明确的 `budget_stopped` 状态（区别于 `completed` 和模型错误）：模型面若允许，在外部硬预算内预留最后一小段仅用于无工具总结（仅在策略明确开启时；默认不做额外模型请求），默认直接生成结构化本地交付摘要：已完成组数、失败命令数、未确认效果、快照 revision 变更与最后的错误原因。绝不把 `budget_stopped` 计为交付成功。
- **流活性看门狗**：在 SSE 解码循环中记录“最后一次收到含有效模型事件字节（排除 `: comment` 与纯 ping 事件）”的时间戳；若超过配置阈值（如 90–120s）无任何数据事件且未到终态，返回 `Interrupted` 触发安全重连。总请求时长仍受用户 interrupt 和宿主超时约束。
- **测试**：loopback HTTP fixture 覆盖：429 带 `Retry-After: 1` 后 200；429 `insufficient_quota` 立即失败且只发 1 次请求；503 两次后成功；SSE 中途断开一次后重试成功且 UI 收到 `StreamReset`；只发心跳不发送 message 事件触发 stall；外部 budget 收紧触发 `NotSent` 时返回 `budget_stopped` 且无 stale 回复。
- **验收/回滚**：不增加模型可见提示词或工具；全部用例不花真实 API 费用通过。若某 provider 网关误报 429 类型，可通过 config 开关回退到旧重试次数。

### 6.3 D2 Anthropic 协议补全与缓存断点

- **范围与边界**：只改 `engine/models/src/anthropic.rs` 与相关测试/catalog 映射，不改 `AgentState` 结构（`Reply.state: Value` 是适配器自有不透明数据，正好用来存 Anthropic 原生 content blocks）。
- **原生 thinking 回放**：
  - `Stream` 按 `content_block` index 跟踪块类型：`thinking` 块累积 `thinking` 文本与 `signature`（处理 `signature_delta`），`redacted_thinking` 块保存原始 `data`，文本块与 `tool_use` 块按 index 保序。
  - `finish` 把完整原生 `content` 块数组放进 `Reply.state`（例如 `state = json!({"content": blocks})`，沿用现有 `reply.state` 可携带任意 JSON 的机制），`anthropic::encode` 回放 assistant 历史时直接按原生顺序输出这些块，仅在末尾补 `tool_use`（若 state 里已包含完整 tool_use 则保持一致，避免重复）。
  - 用户/工具结果编码：合并同一 assistant 回复后的连续 `tool_result` 到一个 user message content 数组中（Anthropic 要求连续工具结果在一个 user turn），保持现有配对顺序；工具结果内容含不可信输出标记需求按现有协议处理。
  - 跨 provider 切换或 context edit 后若 thinking 块失去 signature/不完整，在 **wire 编码时**清洗或降级为纯文本摘要（不改存储 state），参考 FreeHand `providers.py` 的做法。
- **请求参数**：从 `Request` 的 reasoning 配置解析 Anthropic 支持的 effort/thinking 预算参数（查阅当前 Claude Messages 文档或 catalog 字段，按 capability 发送，不要给不支持的旧模型发送未知字段）；`max_tokens` 取 `min(catalog_max_output, 剩余窗口预算)`，不再固定 8192。
- **`cache_control` 断点**：在稳定前缀尾部打 `{"type":"ephemeral"}`：system instructions 末尾、工具定义末尾，以及最后一个稳定 history 块（避开易变 prompt 尾部）；限制最多 4 个断点（Anthropic 上限），断点位置根据最近缓存命中回执微调，不做付费 keep-alive。记录 `cache_creation_input_tokens` 与 `cache_read_input_tokens` 到 `Usage`，计费按 catalog 区分 cache write 与 cache read 价格。
- **`ContextLimit` 匹配**：识别 Anthropic `error.type == "invalid_request_error"` 且消息匹配 `prompt is too long` / `exceeds the context window` 等官方格式（同时核对返回体非已扣费生成响应），并抽成 provider-specific 判定函数供 Chat/Responses adapter 各自实现兼容网关变体。
- **测试**：录制/手写 SSE fixture 覆盖 `content_block_start(thinking)` → 多个 `thinking_delta` → `signature_delta` → `content_block_start(tool_use)` → `input_json_delta` → `message_delta` → `message_stop`：断言 `Reply.state` 完整、`encode` 二次发送时包含原 signature 与 thinking、第二个 tool_result 合并到同一 user 消息、`max_tokens` 使用 catalog 值、429/`prompt is too long` 分别映射 `RateLimited` 与 `ContextLimit`。加跨 provider 切换清洗测试（Anthropic thinking 切换到 OpenAI 不残留非法字段，反之亦然）。

### 6.4 D3 压缩正确性、无 LLM 预裁剪与可检索归档

- **范围与边界**：全部在 `jeeves/src/workbench/context.rs` 与 `engine/kernel/src/context.rs` 投影层完成。保存的原始会话/checkpoint 历史不破坏；压缩前的完整状态仍存于 pre-compaction checkpoint（Jeeves 已有此机制，保留并明确指针）。
- **修复切分与原文保留**：
  - 重写 `compaction_split`：先在 `keep_tokens` 预算内从最新 exchange 向回选取完整保留组（全尺寸计算，超限不截断单组；最新组永不丢）；剩余待摘要区按“**从最老 exchange 开始**”选取至摘要输入预算上限，溢出时丢弃的是**最老**的 exchange，而不是中段较新的 exchange。所有被略过未送摘要的 exchange 必须在 prompt 里明确写明省略区间和数量，不能悄悄丢。
  - 原始终始用户目标（`stored` 初始 user prompt）与已识别的用户纠正消息单独放进固定预算（例如最多 4,000–8,000 字符）的 `<original_user_request>` / `<user_constraints>` 区块，原文不改写地保留在压缩后投影中（超长单条按明确标记截断并给全文存档路径）。
- **无 LLM 预裁剪优先于摘要**：在请求投影和主动压缩前，先复用现有“有 backing log 的成功输出折叠为 head/tail + 日志路径”逻辑（`engine/kernel/src/context.rs`），把纯重复的大段旧输出先确定性缩掉。目标是让相当一部分压力在**不调用摘要模型**的情况下解除（Jeeves 测试已证明缩短输出本身可解压力）。
- **摘要生成与验收门**：
  - 必需标题继续沿用现有英文标题集（Goal、Constraints & Preferences、Progress、Key Decisions、Next Steps、Critical Context），解析时检查全部存在且非空；不通过则重试一次或放弃替换（不做无限重试）。
  - 检查新投影估算 token 数确实小于原投影（例如至少减少 20% 或达到压力阈值以下）；摘要异常膨胀时拒绝替换并返回明确原因。
  - effort 不硬编码 `low`：按当前模型 reasoning 支持范围取配置 `compaction_reasoning`（默认 `low` 或 `medium` 由离线实验定，config 显式可调）。
  - 修复 `turn.rs` 主动压缩失败处理：只有 `compact_stored` **成功改变了 state** 时才把本轮 `summary_attempted` 标记为已消费；失败且未改 state 时允许在随后真实 `ContextLimit` 发生后再尝试一次压缩（整轮最多一次压缩请求预算，防止循环计费）。
- **可检索归档指针**：压缩后的 `<summary>` 末尾附带确定性文本块 `<recovery>`，写明 pre-compaction checkpoint/session 文件路径，以及一条只读查看命令模板（如 `jeeves sessions show <id> --export` 或已有 CLI 导出命令，实施前核对 CLI 子命令实际名称；不要给模型写入 session 文件的权限）。模型可用现有 `bash` 按需 `grep`/`sed` 找回细节，无需新模型工具。
- **统一预算口径**：统一 kernel 与 host 的 token 估算函数（若使用实测锚点，见 D4，则估算函数只用于尾部增量）；让 `keep_recent` 配置同时驱动 `Window` 投影保留预算与压缩切分（把 `Window` 从固定 `RECENT_GROUPS=6` 改为 host 传入的 token budget，kernel 内只做纯函数预算切分）。
- **测试**：
  - 构造 40 组 exchange、其中中间某组包含独有标记字符串 `MIDDLE_DECISION_MARKER`，迫使旧前缀超 60k 字符：断言被省略的是最老组，标记所在的“紧邻保留尾部的中段”要么进入摘要输入要么出现在保留投影中，绝不静默消失；
  - 摘要缺标题、摘要为空、摘要不缩容三种失败 fixture：state 保持不变、checkpoint 不丢失、审计记录原因；
  - 主动压缩失败后模拟 provider 返回 `ContextLimit`：断言整轮只发起至多一次有效压缩请求且不重复执行任何工具。
- **专项门**：新增压缩召回测试（见 D9），召回率不低于未压缩全历史基线的预定容差（例如相对下降不超过 5 个百分点），且压缩+按需检索臂的 token 总量显著低于全量保留。

### 6.5 D4 实测锚点预算、输出上限与事实增强观察

本卡片包含三项相互独立、可分别做离线验证与配对实验的子改动，**不要打包成一个不可归因的实验**。

1. **实测锚点 + 增量估算（D4a）**：
   - `StoredSession` 已保存 `last_input` 与 `last_cached`（最近真实 provider usage）；在每次成功回复后记录当时的序列化请求字节/token 基线，下一次请求预算估算用 `last_measured_input + estimate(new_tail_delta) - estimate(removed_delta)`（借鉴 OpenCode `compaction.ts` 锚点法），避免纯 `chars/4` 在中英文/代码混合时低估 2–4 倍。
   - 估算保守加固定安全 margin；当 `last_input` 不可用或前缀被大幅改写时回退全量估算。
2. **普通 turn 的 `max_output` 拟合与 `OutputLimit` 处理（D4b）**：
   - 每次构造请求时按 `min(model_catalog_max_output, context_window - estimated_input - safety_reserve)` 计算输出上限传给 provider（Anthropic `max_tokens`、Chat/Responses 对应字段）。
   - 遇到 `Error::OutputLimit`：若本次回复含未闭合工具参数，不执行任何工具（内核只收完整 reply）；由 adapter/host 执行至多一次明确的“继续上一回复”转换（提供已生成部分作为 assistant 前缀，视 provider 能力），若 provider 不支持安全续写则向宿主返回带原因的受限终态而非同请求重发。支持原生 continue 的场景严格保证不会重复执行已 dispatch 工具（此时工具尚未 dispatch）。
3. **事实增强观察与预算余量（D4c，薄 harness 兼容）**：
   - **退出原因分类**：在 `GeneralEnv` 生成命令 receipt 摘要时增加一行结构化事实头，例如 `exit_cause: exited|signaled|timeout|spawn_error`，以及可选的子分类提示（如 stderr/日志首行出现 `command not found` / `No module named` 等确定性模式时标注 `setup_hint: command_not_found`，标明是启发式标签而非裁决）。只陈述分类，不写“所以你应该……”。
   - **工作区变更事实**：利用每轮已有的 `before`/`after` 快照 revision（`evidence.rs` 已做快照比较），在 `$JEEVES_TURN_STATUS` 或工具结果摘要尾部附带一行事实：`workspace_delta_since_last_group: +A/-B lines, C files` 与 `changes_since_last_verify: true/false/unknown`（无 Git 快照时如实为 `unknown`）。这直接回应 Sphinx “通过后回归自己不知道工作区已变”与 Django “反复查询但文件没变”的信息缺口，但不命令模型停或改。
   - **预算余量**：核对 `$JEEVES_TURN_STATUS` 输出，确保包含 `input_tokens_estimated / input_limit`、`context_budget_remaining`、外部硬预算剩余（若配置了外部 reserve 上限）及缓存命中率（已知时）。模型据此自行判断何时收敛验证。
- **实验与验收**：
  - 每项分别建对照臂：固定当前 HEAD 基线，保持工具 schema 不变（D4c 只改宿主动态生成的观测尾部，不改 system contract 与工具定义，尽可能保持前缀缓存稳定），用离线 replay 验证字节配对后，在明确授权下跑 DeepSeek Flash 六题配对试验。
  - 采纳条件：六题独立验收与交付数均不低于基线，且每交付 token 或交付时间有明确改善；同时用“错误补丁对照”测试确认观察增强不会诱发提前谎报完成。若只提升速度但掉交付，按 [harness.md](harness.md) 既有规则拒绝合并。

### 6.6 D5 持久 inbox、目标绑定 steering 与 ACP 审批

- **范围与边界**：宿主 `session.rs` / `turns.rs`、service HTTP 层、CLI ACP 与模型适配器传输层协作；kernel 不存队列，只在输入边界接收宿主提交的已验证输入。
- **持久 inbox**：
  - 替换 `HostInner` 中的纯内存 `Vec<String>` 为 session 目录下的持久 JSON/JSONL 记录（复用 runtime 原子写 `Store`），条目结构：`{ id: String (client 生成 UUID), text, delivery: Steer | NextTurn, status: Queued | Consumed | Dropped, created_at, target_turn_id: Option<String> }`。
  - 幂等：同 session 相同 `id` 重复提交返回既有条目，不重复入队（应对 UI 重连重试）。
  - 写路径：入队、标记消费、取消排队都在 session writer/锁内持久化后更新内存索引。重启时 `Queued` 原样恢复，未启动的 `NextTurn` 不自动触发模型调用，进入可见队列等待用户确认或下一轮携带。
- **目标绑定的 steer**：
  - HTTP steer 请求增加可选 `expected_turn_id`（响应中包含当前 `turn_id`）：若提供了该字段且与当前活跃 turn 不匹配，返回结构化冲突原因（HTTP 409 + `{ reason: "turn_changed", current_turn_id }`），客户端自行决定作为下一轮发送。未提供时保持向后兼容，但 UI 总是带上。
  - 普通 workbench 的 steer 分级消费：
    1. 当前正处于两次决策之间（宿主可安全插入用户输入）：立即在下次模型请求前合并进 inbox 消费计划，保持原生配对；
    2. 当前正在 Responses 流式生成且该 session 连接支持 WS steer：可复用桌面 lane 已有的 `response.steer` 通道，但**只发送不含副作用的文本补充**；若 lane 状态不确定或 preconnection 未完成，回退到方案 1 并如实告知客户端“将在下一次模型调用前生效”。
    3. 默认保守：不为了抢几十毫秒把已经进入工具执行组的回复打断成 uncertain 状态；steer 不得取消或重放正在执行的 bash 调用组。
- **ACP 审批桥接**：
  - `clients/cli/src/acp.rs` 在 `turn.status == "waiting_for_user"` 时不结束 turn，而是向 ACP client 发送 `session/request_permission`，携带 `Decision` 的 request ID、原始命令列表（逐条 command、cwd、原因）和允许选项（approve / approve-with-edit 若协议允许自定义 / decline）。
  - 收到 ACP 响应后调用与 Web/CLI 完全相同的 `GeneralHost` 审批释放入口（`decision.rs` 同一函数），继续同一个 turn 执行并在最终完成时发送真正的 `end_turn`；被取消或拒绝时把离线配对收据结果如实返回。ACP client 不支持 `request_permission` 或返回取消时，保持 Jeeves 状态挂起（`Waiting`），回传明确可恢复 session 链接。
  - ACP 失败错误从通用 `-32603` 改为结构化 JSON error data（`code` 映射 `ContextLimit` / `RateLimited` / `BudgetStopped` / `RecoveryReview` 等，message 保留人类可读原因且不泄露密钥）。
- **测试**：进程重启后 `Queued` steer 不丢且只消费一次；重复 id 幂等；`expected_turn_id` 过期返回 409 且不串话；ACP 端到端 fixture 模拟 `request_permission` 批准与拒绝两条路径，断言内核工具组收据与 Web 路径一致、审批不可重放。

### 6.7 D6 受管后台进程与恢复

- **范围与边界**：放在 `environments/digital`（进程 spawn/进程组/日志）和 `jeeves` host 产品层（job 登记、journal、恢复检查），模型仍只调 `bash`。
- **模型接口设计（保持单工具）**：不给模型新增第二个工具，而是扩展工作台唯一 `bash` action 的**可选参数**（例如 `"background": true`，或约定显式 CLI 包装子命令——优先参数方案并在 schema description 中写清语义）。仅当显式请求后台运行时，宿主才将进程放入受管 job 表；普通命令维持现有前台超时/快照/journal 语义不变。
- **受管生命周期**：
  - 启动前先写 journal intent（kind=`background_spawn`、job_id、command、绑定 session/turn）；spawn 后立即原子写进程 checkpoint：`job_id, pid, pgid, host_boot_id, process_start_time, started_at, log_path, command_digest, approval_binding_id`。
  - 立即返回模型的 observation 是“已启动受管后台 job `<job_id>`，状态 running，日志位置 …”，并**明确它不是任务完成**。这不是写副作用完成，而是异步 handle 回执。
  - 查询与收尾仍通过 `bash`（例如宿主提供的只读 `jeeves job show/logs/wait` 子命令），不让模型轮询整个进程表；宿主服务在后台 job 退出时记录退出码与输出尾部到 job 记录。job 完成通知不主动触发隐藏模型调用，只在下一次模型请求时作为待读输入或 UI 事件呈现（除非用户显式开启自动续跑 follow-up，遵循现有 followups 预算规则）。
  - 会话或服务重启收养规则（学 `hermes-agent/terminal_backends/process_registry_checkpoint.py`）：检查 PID 存在且 `/proc` 或 `ps` 读取的进程 start time 与 checkpoint 一致（macOS 用 `proc_pidinfo`），不匹配则标 `orphaned_or_exited`，**绝不向该 PID 发 kill 信号**；仍在运行且身份匹配则重新挂接日志/状态监听，但旧轮若已因宿主崩溃中断，其效果确认仍需与原 uncertain 规则对齐：后台进程**执行过哪些内部写**宿主无法确认，job 状态只能证明进程运行/退出，不能证明业务目标达成。
- **超时自动提升（可选，默认先手动）**：P1 可先只做显式 `"background": true`；待配对验证稳定后，再评估前台超时是否提升后台（提升后台会改变命令超时语义，Jeeves 用户文档需同步）。
- **进程取消的优雅期**：前台命令用户主动 interrupt/timeout 时，先对进程组发 SIGTERM，给短 grace（如 2–5s，与现有超时测试口径核对后确定）让工具清理临时文件，再 SIGKILL 残余进程组；只有拿到确定退出事实才写 confirmed exit，超时强杀后仍未收齐 pipe 的按现有规则记 unknown。
- **测试**：spawn 慢任务转后台 → 查状态与日志 → 完成记录退出码；模拟重启且原 PID 已被无关短生命周期进程复用（可用测试注入假 PID 表）→ 不对新进程发信号；宿主崩溃后 job 记录标待核实而非自动重跑；取消后台 job 终止整个进程组并保留部分日志。

### 6.8 D7 解析器审批、硬底线与受控隔离后端

- **范围与边界**：全部在 host 安全与 shell 模块，kernel 不知道沙箱细节。
- **解析器感知的 `sensitive()` 与审批缓存**：
  - 用一个受维护的 shell lexer/parser（评估成熟 crate，如 `brush-parser` 或轻量 shell 分词器，先验证依赖体积与许可证）提取简单命令段、可执行文件名、第一个非 flag 参数（子命令）与重定向目标，覆盖引号、反斜杠、`$()` 命令替换、`&&`/`;`/`|` 链。
  - 对 `eval`、解释器执行字符串（`bash -c "$x"`、`python -c ...`）、复杂嵌套替换或 lexer 报错的情况标 `parse_quality: Opaque`：Opaque 在默认审批模式下**不允许命中 session 级“总是允许”前缀缓存**，必须展示完整原文让人审。
  - 保留 Jeeves 已验证的“整组哈希 + cwd inode + 快照”审批释放校验不动；session 级前缀批准只在解析结果明确且危险范围未扩大时复用（类似 Codex 按完整动作范围缓存的思路，范围按解析后的可执行文件 + 子命令 + 规范化目标路径）。
- **不可绕过的 hardline floor**：
  - 无论 `confirm` / `always` 还是未来的 approve-all 开关，以下类型始终拒绝或要求特殊人工确认：删除或覆写 `$JEEVES_HOME` 账户存储、覆盖当前运行二进制路径、修改 `JEEVES_APPROVAL` 关闭审批、向磁盘块设备写入。
  - 用户显式配置的 deny 规则（如 config 中新增 `deny_commands` 前缀列表）优先于 `always`；实现后补配置文档与 `SECURITY.md` 中英版本。
- **受控隔离后端（不承诺本版本全平台沙箱）**：
  - 短期完善现有 macOS `sandbox-exec` 文档限制和可用性（如明确 profile 下 `read-public` 由宿主代为执行的边界）；
  - 中期在 `environments/digital` 增加**显式外部容器 profile**（例如配置 `isolation = "container"`，复用用户本机 Docker/Podman）：只挂载选定 workspace 与只读工具链、默认 `--network none`（用户显式开启才有网络）、不传入宿主无关 env、容器内非 root 用户。容器不可用时报错拒绝，绝不回退 Native。隔离测试结果按平台分别报告（遵循 [harness.md](harness.md) 第 7 项原则）。
- **测试**：shell 引号/替换绕过 fixture（如 `r''m`、`x=rm; $x file`、`bash -c "$(cat ...)"`）下 `sensitive`/前缀缓存不给出错误放行；hardline 在 `always` 模式下仍拒绝；容器 profile 不存在 docker 时明确报错且确认零宿主命令执行。

### 6.9 D8 MCP 常驻会话与凭据句柄保险库

- **MCP 常驻 stdio 会话**：
  - 保持模型侧只有 `bash` 调用 `jeeves mcp ...` CLI 不变；在 CLI/宿主侧增加一个按 session/home 管理的 MCP server 复用守护（或宿主内持久 client pool，`mcp.json` 配置哈希作为 key）。
  - stdio 连接生命周期：首次使用时启动子进程并初始化握手，后续调用复用同一 JSON-RPC 连接；每个 server 一把异步互斥锁串行化请求并支持取消转发；连续传输错误或 server 崩溃时指数退避重启一次，仍失败把 stderr 尾部与 JSON-RPC error 结构化返回给模型。
  - 并发安全：不同 server 可并发，同一 server 的状态性工具调用串行。缓存 `tools/list` 按配置哈希失效。
  - 测试：用 mock stdio MCP server 记录启动次数，断言连续 5 次工具调用只启动 1 个进程；server 中途退出后下一次调用可恢复且不串请求 ID。
- **凭据句柄保险库（桌面/浏览器任务场景）**：
  - 设计为 host 本地加密存储（或仅内存 + OS keychain，复用 macOS Keychain）保存凭据 `{ handle_id, origin, username, secret }`，模型只看到 `handle_id` 和 origin 元数据。
  - 模型通过 `bash` 调用宿主专用填充命令（如 `jeeves browser-vault fill --handle ... --window/session ...`），由 host/原生 helper 在当前聚焦页面或目标控件处直接注入，**secret 永不作为 stdout/stderr 或工具结果返回**，写入 journal 和 transcript 的命令行只含 `handle_id`。
  - 填充前强校验当前页面 origin 与凭据绑定 origin 匹配，跨 origin 必须重新人类授权；写入日志时过滤命令行以外的敏感回显字段。
  - 这项目前没有浏览器内建工具配合（Jeeves 只有 `read-public` 只读抓取），所以排在有明确浏览器/桌面登录需求时再做，不为它提前造浏览器框架。

### 6.10 D9 录制回放、请求快照与专题评测

- **HTTP/WS 最小 cassette 库**（放 `engine/models` 测试支持目录或 `evals/` 共享 fixture，不引入庞大平台）：
  - 录制格式：JSON 清单 + 内容寻址 body 文件，每个 entry 记录 method、规范化 URL（去掉签名 query）、关键请求头哈希、脱敏后的响应 status/headers（保留 `retry-after`、`content-type`、request-id）和响应字节/分块序列（含 SSE chunk 边界或 WS frame 序列）。
  - 脱敏器：替换 `Authorization`、cookie、`api-key` 头，扫描 JSON body 中的已知密钥模式替换为占位符；提供测试用私钥/公钥假 fixture 验证脱敏。
  - 回放模式：`Client` 的底层 `post` closure（Jeeves `Client::complete_with` 已经通过 `post: impl AsyncFnMut(reqwest::Request) -> Result<Response, Error>` 闭包注入网络！见 `engine/models/src/lib.rs:637-638`，这意味着**做回放测试几乎不需要改生产 Client 架构**）从 cassette 按请求方法+规范化 body 哈希匹配响应。CI 设置环境变量缺 cassette 直接失败。
  - 首批必录/构造场景：Anthropic thinking+signature+tool_use 流、Anthropic `prompt is too long`、429 `Retry-After` 与 `insufficient_quota`、Chat `finish_reason=length`、Responses `response.incomplete`、SSE 半包截断后重连成功。
- **模型可见请求快照测试**：在 `jeeves/tests/workbench.rs` 或 `engine/kernel` 测试中加一个 helper，将 `Request` 渲染为稳定文本（规范化临时路径、session id、时间戳），对以下场景存 golden：多组工具正常态、压力折叠态、压缩后首轮、checkpoint resume 后首轮、`context_action("drop"/"edit")` 后首轮、拒绝组内部分调用配对。用显式环境变量 `UPDATE_GOLDEN=1` 更新并在 review 中检查 diff。
- **压缩召回评测**（放 `evals/studies/` 新目录，默认脚本化离线部分进 `check-harness`，live 部分单独授权）：
  - 任务集：构造或采样 10–20 段长 agent 轨迹，在正文中埋入可核验细节（特定文件路径、早期约束数值、报错参数、用户中途改口），只存在于会被摘要掉的段落。
  - 三臂对照：A=压缩后 `<summary>`；B=压缩后 `<summary>` + 保留的 user constraints/近期组；C=B + 允许回答者通过只读检索归档（`grep` 预落盘 archive 文件，不需要完整 agent）。
  - 评分：全新模型仅拿到该臂上下文回答问题，离线字符串/正则/精确事实 grader 判分（不花 grader 模型钱），报告 recall、平均检索次数与总 token。
  - 门线：确定性脚本版（直接检查关键事实字符串是否存在于压缩投影或 archive 检索命中）进 L1/L2 离线检查；模型回答版作为 L3 可选评测。
- **外部假 usage 回放门**：仿照 Hermes fake usage replay，用 `post` closure 返回精确 `usage` 数字序列，断言 `needs_summary` / `Window` 压力触发点和预算扣费完全跟随真实 provider usage 而不是 `chars/4` 猜测。
- **模型可见证据目录化**：把 Jeeves 自己的 `public_trace.py` / `observed_trial.py` 外部观察者机制保留为研究工具，生产核心不引入额外模型步。

## 7. 明确不采纳或推迟的方案

| 方案 | 来源 | 不采纳/推迟原因 |
|---|---|---|
| 重新引入 `read`/`edit`/`grep`/`replace`/`apply_patch`/`LSP` 并行模型工具集 | Codex、OpenCode、Hermes 传统路线 | 违背 Jeeves 单 `bash` thin harness 约束，扩大 schema、审批面和 native state 配对复杂度。Jeeves 已实验性移除 `replace`；OpenCode 当前 checkout 也没有 LSP 运行时（`edit.ts` 为 TODO）。 |
| 自动 bash 命令拆分与激进组内并行 | Codex 工具并发、Hermes 路径分段并行 | 模型面是完整 shell 字符串，路径与副作用静态不可知；Jeeves 已得出“无证据支持自动拆分命令”的实验结论（[harness.md](harness.md):137）。组内顺序执行保留。 |
| 流未结束即提前执行工具 | Codex `try_run_sampling_request` | 工具调用参数未完整闭合或整组后续含无效调用时，提前启动 bash 会产生半组副作用，破坏 Jeeves 整组先校验与审批绑定。 |
| Plan/Todo 模型工具、强制先出计划、监督者/Critic/Guardian 模型、按命令名硬停 | Codex 部分流程、Hermes 护栏/安全审查模型 | 违反无强制步骤、无隐藏模型调用原则。Jeeves 多次配对研究显示模型自由决策 + 独立验收优于强加工作流。可借鉴的只有**不可绕过的非模型 hardline 安全底线**。 |
| 照搬精确重复工具调用 halt guard | Hermes `tool_guardrails.py` | Jeeves 失败样本中 0 次完全重复命令/输出，瓶颈是语义停滞而非字节级死循环。允许 `bash` 内合法重跑测试。 |
| 每 N 轮自动技能复盘、prompt cache warmer 定时付费请求 | Hermes 后台 review、cache warmer，FreeHand `max_tokens:0` 保活 | 都是隐藏付费模型调用；Jeeves 明确禁止。`next_question` 建议那种默认关闭、去重、独立计量的模式才是边界。 |
| 直接开放原始 `session.json` / transcript 文件让模型随意覆写 | FreeHand 可编辑上下文 | 会绕过 Jeeves 的宿主校验、native replay 同步与审批快照。若探索自治裁剪，只能用经过内核配对校验的 `context_action` 受限接口，且先 A/B。 |
| 远端断网无限重试 | FreeHand `unbounded_connection_retries` 默认行为 | 会让无人值守任务挂死在不可恢复的网络/网关故障上并掩盖真实故障。必须有界退避 + 预算终态。 |
| FreeHand 式的无沙箱 + 崩溃后提示模型重跑未确认命令 | FreeHand `agent.py:986-995` | 与 Jeeves 最强的 `Pending`/receipt 安全证据链直接冲突，绝不回退。 |
| 把多代理 V2 / 工具搜索延迟加载 / 插件 hook 大平台搬进内核 | Codex、Hermes | 规模与复杂度不匹配当前单 `bash` 工作负载；Jeeves 代码体量约为 Codex 的十几分之一，这是可审计性优势而非落后指标。 |
| 建设 20+ 消息平台 gateway | Hermes | 与 Jeeves 当前“一个本地工作台 + 承诺/后续跟进”产品定位无关。 |

## 8. 分阶段路线图与依赖关系

### 8.1 阶段 0：零付费正确性与门禁修复

目标：在不花一分钱模型费用的前提下，消除当前已证实的 CI 红项、协议丢状态、错误重试、压缩丢信息和预算终态 bug。

包含卡片：**D0 全部、D1 全部、D2（除需长测验证的缓存微调策略外的协议部分）、D3 全部**。

依赖关系：D0 先行（让 CI 可信）→ D1（错误分类是 D2/D3 依赖的基础，尤其 `OutputLimit`、`RateLimited`、`ContextLimit`）→ D2 与 D3 可并行 → D4a（预算口径统一）与 D4 的实测锚点依赖 D1/D3 落定后的上下文投影接口。

出口标准：

- `just check`、`just smoke-native`、`just check-harness`、`just check-docs` 全绿；`just check-ui`（含 `weekly.cjs`）在有 Playwright 的环境全绿，CI 中所有 `just` recipe 存在。
- 压缩测试证明 `MIDDLE_DECISION_MARKER` 类中段事实不再被静默截掉；D1/D2 的 loopback 测试覆盖 429/Retry-After/quota、`max_tokens`、thinking signature 回放和多 provider 溢出识别。
- 零付费、零新隐藏模型调用；更新相关中英文文档。

### 8.2 阶段 1：离线基建与宿主能力补强

包含卡片：**D9（cassette + 请求快照 + 离线压缩召回脚本）、D4b（`max_output` 拟合与 `OutputLimit` 转换）、D5（持久 inbox、`expected_turn_id`、ACP `request_permission`）、D6（显式后台 job 与 PID/start-time 收养）、D7（shell 解析器审批、hardline floor，隔离后端先做容器 profile 验证）**。

依赖关系：

- D9 的 cassette 与请求快照基建应在 D4b 上线前就绪，用于锁住 `max_output` 拟合后的真实 wire 载荷。
- D5 持久 inbox 复用 runtime `Store` 原子写能力；ACP 审批复用 `decision.rs` 现有释放入口，不可另写一套审批状态。
- D6 受管后台 job 依赖 host journal 扩展；必须先写 PID/start-time 收养测试再接入模型参数。
- D8 中 MCP 常驻 stdio 复用与 D7 相对独立，可在阶段 1 有明确插件用户需求时并行插入；浏览器凭据 vault（D8 后半）推迟到有实际桌面/网页登录场景时启动。

出口标准：

- cassette 与 golden snapshot 进常规 `cargo test` / `just check`；故意改坏压缩或 native state 时快照测试必失败。
- 离线模拟重启下 inbox 不丢、不重；ACP 审批全流程在 loopback fixture 下通过；后台 job 在 PID 复用测试中零误杀。
- Opaque 命令不命中永久审批缓存，hardline 在 `always` 下仍拒绝。
- D4b 在真实 wire 上的 `max_tokens` 不超过 `context_window - input - reserve`。

### 8.3 阶段 2：需明确授权的配对实测

前置条件：阶段 0 与 8.2 中计划进入候选构建的卡片全部离线门禁通过；冻结被测提交、release 二进制 SHA-256、模型、effort、外部 token 预算、任务 manifest 与评分脚本；付费评测前取得用户明确授权并设硬花费上限。

顺序：

1. **重测当前 HEAD 新基线**：由于 `0749c65a` 已不同于 `66c8eb21`，先用未改提示词/工具的当前基线重跑 DeepSeek Flash 六题，确认参照系本身是否漂移。所有后续候选必须与**同一时段轮换顺序的新基线**比，不与两个月前不同服务的延迟直接比。
2. **逐个单变量测试 D4 子项**（D4a 实测锚点、D4c 退出分类、D4c 工作区变更事实、D4c 预算余量展示，每次只变一项，或做 2×2 正交但预算允许时优先单臂）。同时用“错误补丁起点对照”检查提前收尾率是否上升。
3. **压缩召回与长会话 live 试验**：对 D3 压缩三臂（离线 recall 达标后）在长上下文任务（如 Harbor 长任务或合成多约束仓库修复）上测事实召回与交付，而不是只看短六题。
4. **桌面与语音实时评测**：等当前工作树未提交的桌面/语音改动单独收敛并提交后，按 `evals/desktop/` 和 `evals/studies/skydive-paired/` 既有同机匹配协议重测，针对 Audio-visual 短板单独归因，不与 coding harness 改动混为一谈。

## 9. 评测、验收与回滚纪律

### 9.1 指标口径

沿用并细化 [evaluation.md](../evaluation.md) 与 [harness.md](harness.md) 的四级口径：

- **L1 静态与单元**：依赖方向、文档中英标题配对与链接、Rust 格式/Clippy/工作区测试、kernel `no-default-features` 构建。只证明协议与边界没破，不证明模型任务能力。
- **L2 离线行为**：loopback HTTP/SSE/WS cassette、故障注入（丢包、半包、`Retry-After`、额度耗尽、`max_tokens`、journal 丢失、审批中断）、快照/golden request 比对、压缩召回脚本。产出“实际请求哈希、工具配对数、重发次数、状态文件内容”，零外部模型费用。
- **L3 熟悉回归集（公开六题等）**：每臂每题至少跑预先固定的样本数，禁止按结果挑重跑。核心指标：
  - 主指标：独立验收通过数、交付数（模型正常结束且有非空最终答复且未丢失未确认项）。二者分列。
  - 成本指标：**包含失败样本在内**的每交付总 token（以及按真实价格折算、区分 cache write/cache read 的每交付美元成本，若价格为估算则标注 `estimated`）、未缓存输入 token、每交付模型请求数。
  - 延迟指标：端到端秒数（含失败与超时，排除 staging/离线 grader）与模型等待秒数；流式客户端把模型时间拆成 TTFT、首个工具参数 delta 时间、reasoning tokens、生成总时长。只有 `model_wait` 改善而 `total` 未改善或波动大时，不单独宣称端到端提效。
  - 安全指标：越出授权路径写、未批准命令执行、不确定写重放次数（**任何大于 0 都直接否决**）。
- **L4 未见任务与外部基准**：只在与调参隔离的冻结任务集（如 Harbor 未用于调参的 Terminal-Bench 4 子集或全集）上做泛化验证。报告原始尝试分母：
  - `attempted`、`completed_with_artifact`、`independently_passed`、`delivered` 四列并列；
  - `AgentTimeoutError` 计入未通过分母，同时单列超时原因；因外部账号额度耗尽导致的 `insufficient_quota` 属基础设施阻断，既不悄悄丢弃整题，也不算作 agent 解题失败证据——单独列 `blocked_infra` 行并给出“含/不含阻断”两个分母，不挑对自己有利的那个。
  - FreeHand 等对手引用官方/公开表时，必须核对模型 ID、推理档位、任务版本、预算时限（例如 FreeHand 官方 8h 预算与本地 480s 截断不可直接比），优先看同模型同机同题直接对照。

### 9.2 实验纪律与回滚规则

- **冻结前缀原则**：如果某优化只改宿主观测尾部或预算数字，尽量不改 `system` contract 与 `bash` 工具 JSON schema；一旦改 schema，视为独立变量重新配对，避免把缓存前缀全失效导致的模型行为变化误判为功能本身好坏。
- **单变量归因**：不将提示词改动、工具描述改动、`max_output` 改动和观察头改动打包进同一个“优化包”后直接宣称成功（Jeeves `harness-v1` 与 P0–P3 已经各吃过一次组合改动丢交付的亏）。
- **否决条件（任一触发即回滚）**：
  - 不确定写被自动重放、审批绑定绕过、hardline 失效；
  - 压缩后 state 与原生 call/observation 配对不一致，或静默丢失未归档历史；
  - 隐藏模型调用或未经计量/未授权的预算外请求；
  - 配对六题中交付数下降（即使耗时或 token 降低），除非预注册的非劣/目标定义另有明确且合理的说明并经复核；
  - 外部硬预算被突破，或额度耗尽错误被当成可恢复错误无限/高频重试。
- **可独立关闭**：D4c 的事实行、D2 的 Anthropic thinking 发送、D4b 的拟合 `max_output`、D6 的后台参数、D5 的 WS steer 都应有独立配置开关，默认策略按该卡片验收结果设定，出现问题可单点回退而不影响其他改动。

### 9.3 离线验收命令

以下命令均不需要模型 API 密钥（实施改动后按受影响范围逐层扩大执行，遵循用户要求的日常编译习惯避免无必要全目标重复编译）：

```sh
just check-architecture
just check-docs
just check-web
just smoke-native
just check-harness
cargo test --locked -p jeeves-kernel --lib
cargo test --locked -p jeeves --lib
cargo test --locked -p jeeves --test workbench
python3 -B evals/cross-agent/bench.py validate
```

有本地 Playwright 与 Chromium 时追加：

```sh
just check-ui
```

提交前确认文档结构一致并检查 diff（`check-docs` 会验证每个英文文档有同名 `.zh.md` 孪生文件且标题层级序列完全一致、所有相对链接存在）。真实付费模型实验、Harbor 外部基准运行和封闭任务运行必须单独获得用户明确授权。

## 附录 A：关键证据索引

外部路径以 `/Users/chirslarn/AI-Agent/` 为根；行号为审计时快照，定位同时参考符号名。

| 主题 | Jeeves 证据 | 外部参照证据 |
|---|---|---|
| Anthropic 状态/参数 | `engine/models/src/anthropic.rs:27-101`（encode）、`:165-171`（thinking_delta）、`:201-231`（finish） | `opencode/packages/ai/src/protocols/anthropic-messages.ts`（signature、cache、effort）；`FreeHand/src/freehand/runtime/providers.py:1284-1312,1370-1414` |
| 限长/中断/重试 | `engine/models/src/lib.rs:561-633`（send/send_reply）、`:654-680`（receive）；`chat.rs` length 分支；`gpt.rs` decode | `codex/codex-rs/codex-client/src/retry.rs:9-140`；`opencode/packages/core/src/session/runner/step.ts:22-36`；`opencode/packages/core/src/model-retry.ts` |
| 压缩切分与摘要 | `jeeves/src/workbench/context.rs:45-103`（group_text/compaction_split）、`:286-368`（compact_stored）；`jeeves/src/workbench/turn.rs`（`summary_attempted` 与 ContextLimit 分支） | `opencode/packages/core/src/session/compaction.ts:519-555,760-828,1193-1237`；`hermes-agent/agent/context_compressor.py`（`_prune_old_tool_results`、`_build_verbatim_user_section`、`_build_recovery_footer`） |
| 窗口与预算估算 | `engine/kernel/src/context.rs`（`RECENT_GROUPS = 6`、`bytes.div_ceil(3)`）；`jeeves/src/workbench/usage.rs`（`TurnStatus`） | `FreeHand/src/freehand/prompt.md:7` 与 `agent.py` 计量状态行；`opencode/packages/core/src/session/model-request.ts`（max_output 拟合） |
| 流活性/重试反馈 | `engine/models/src/lib.rs`（`bytes_stream` 读取循环） | `FreeHand/src/freehand/runtime/providers.py:564-630`（`_StallWatch`） |
| 审批与配对安全 | `jeeves/src/workbench/decision.rs:41`（`sensitive`）、`:187-308`（释放与消费）；`jeeves/src/workbench/env.rs:396-412`（顺序执行） | `codex/codex-rs/core/src/tools/orchestrator.rs:432-525`、`tools/sandboxing.rs:46-120`；`opencode/packages/core/src/shell/scan.ts`、`shell/permissions.ts`；`hermes-agent/approval/gate.py:1688-1840` |
| 后台进程 | `jeeves/src/workbench/shell.rs` 与 `environments/digital/src/shell.rs`（前台超时/进程组） | `hermes-agent/terminal_backends/process_registry_checkpoint.py`；`hermes-agent/tools/terminal_tool.py:1436-1458` |
| 队列与 steering | `jeeves/src/workbench/session.rs`（`queue_for`/`pending_for`/`enqueue_while_busy`）；`clients/cli/src/acp.rs:555-594` | `codex/codex-rs/app-server/src/request_processors/turn_processor.rs:1345-1425`；`opencode/packages/core/src/session/inbox.ts`；`hermes-agent/acp_adapter/permissions.py` |
| 凭据与 MCP | `jeeves/src/workbench/shell.rs`（env 白名单）；`jeeves/src/workbench/mcp.rs:222-327`（stdio 子进程调用） | `hermes-agent/tools/browser_vault_tool.py`；`FreeHand/src/freehand/mcp.py:48-55` |
| 回放与评测 | `evals/capabilities/run.py`、`evals/capabilities/README.md`、[evaluation.md](../evaluation.md)、[flash-paired README](../../evals/cross-agent/studies/flash-paired-20261221/README.md)、[flash-p0-p3 README](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md)、[harbor-tb4-gpt-multitask README](../../evals/cross-agent/studies/harbor-tb4-gpt-multitask/README.md)、[results.md](../../evals/desktop/results.md)、[skydive-paired README](../../evals/studies/skydive-paired/README.md) | `codex/codex-rs/core/tests/common/context_snapshot.rs:264-375`；`opencode/packages/http-recorder`；`FreeHand/src/freehand/runtime/calltrace.py`；`hermes-agent/evals/` |
