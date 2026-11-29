# Architecture 2.0 Phase 0 · 迁移与验收

[English](migration.md) · [现状](current.zh.md) · [目标](target.zh.md) · [契约](contracts.zh.md)

## 1. 本轮实际基线与放行

审计提交 `f7b71ea3051369097cf744eada551ba4015f67f0`。本阶段只交付审计和可审核方案，未批准实施。不会发真实消息、启动线上租户、修改业务源码、改开发数据库/账号、提交、合并或推送。测试使用脚本化模型、回环接收者和隔离工作目录。首次运行确定性、回放及 benchmark 的报告由仓库脚本写进默认 `.jeeves`，追加历史并更新最新评测报告；后续在临时目录复跑。没有新真实模型请求。原始命令日志路径为 `/tmp/jeeves-phase0-f7b71ea/`。

| 分层 | 本轮结果与解释 |
| --- | --- |
| 完整门禁 | `just check` 退出 1，在 `check-comments` 停止。15 个 Rust 文件有普通注释；例如 `research.rs`、`projection.rs` 和 `calibration.rs`。此前的格式、Go vet/race、协议漂移和架构门禁通过。失败不由本轮文档引入，不在本阶段修改。 |
| 补跑静态与客户端 | 文档路径/链接、环境变量、工具文档、配置文档、双语、TS 类型检查、workspace Clippy（`-D warnings`）通过。TS 183 通过、0 失败、5 跳过。Tauri 默认 feature 的独立单元测试 8 通过，未测设备配对和真机 UI。 |
| 脚本化模型 | `just eval` 103/103、`just eval-replay` 5/5、`just bench` 11/11。bench 不以退出码拦失败，本轮以结果计数为准。周期委托 19 通过、1 ignored；晨报旧库迁移夹具通过。 |
| 真实进程，受控夹具 | `just smoke-recovery` 8/8、`just smoke-runtime-contract` 7/7、`just smoke-lifecycle` 5/5。运行了真实 Runtime/进程中止/本地模型协议或接收端，不是真模型、真实 SMTP/飞书或真实托管集群。 |
| 补充运行记录 | Rust workspace 1,358 通过、0 失败、13 ignored。私有 Web 与渠道冒烟均通过（含假飞书接收端）。两个独立夹具复现 C02 的缩容判定与 C03 的回报去重；日志为 `c02-idle-fixture.log` 和 `c03-channel-fixture.log`。 |
| 未执行的真实验证 | 本轮 0 个外部模型请求，未验证公网来源、独立语义质量、生产 K8s 缩容/唤醒、iPhone 或配对 Mac 真机、用户开发库切换。历史结果可提供夹具或对照题，不替代同一 HEAD 重跑。`smoke-storage-cutover` 不是 just recipe，旧库脚本需显式输入 v24/v25 状态和账号库，本轮未提供或打开这些库。 |

可复用定位：[评测 runner](../../../runtime/crates/jeeves-eval/src/lib.rs) · [确定性](../../../evals/deterministic) · [回放](../../../evals/replay) · [长任务](../../../evals/long/tasks.jsonl) · [真模型预算 runner](../../../runtime/crates/jeeves-eval/examples/live_reliability.rs) · [恢复冒烟](../../../scripts/smoke-recovery.py) · [Runtime 契约](../../../scripts/smoke-runtime-contract.py) · [CI 覆盖率配置](../../../.github/workflows/ci.yml)。CI 的 60% 覆盖率是门槛，不是这次测得的覆盖率。脚本只验证已断言的边界，不能把样例通过外推为成熟的端到端系统。

## 2. 源码迁移矩阵

| 当前源码或责任 | 动作 / 目标所有者 | 不变式和退出条件 |
| --- | --- | --- |
| [Server、stdio/RPC](../../../runtime/crates/jeeves-app-server/src/lib.rs) / [interaction](../../../runtime/crates/jeeves-app-server/src/interaction/mod.rs) | **拆分**。组合根与 Rust DTO 映射保留于 host，主聊承接、即时与长任务分配及产品投影归 Assistant。 | Engine-only 不含 Assistant 仍可执行；同一 message key 不重派，聊天可用工具而零任务卡。 |
| [task/dispatch 与 driver](../../../runtime/crates/jeeves-app-server/src/task/dispatch.rs) / [恢复](../../../runtime/crates/jeeves-app-server/src/resume.rs) | **重组**。合并准入、租约、等待、结算，确定性策略与 ReAct 进入同一 Runtime。 | 归属、预算、原始约束、前置验收、暂停和恢复不回归；无独立写者。 |
| [loop](../../../runtime/crates/jeeves-loop/src/lib.rs) / [agent](../../../runtime/crates/jeeves-agent/src/lib.rs) | **拆分复用**。ReAct 与规划归 Harness；拟议/分发/提交/核对归 Runtime；验收接口按验证器实现分配，通用路径收敛基础模块；纯 cron/日历归触发适配。 | Harness 可无 SQLite 和 web IO 测试；旧循环不继续拥有执行权，CLI/应用调用新边界。 |
| [状态迁移与操作](../../../runtime/crates/jeeves-state/src/db.rs) / [Operations](../../../runtime/crates/jeeves-state/src/operations.rs) / [Verification](../../../runtime/crates/jeeves-state/src/verification.rs) | **保留 SQLite 并改 schema**。将 task/run/checkpoint/receipt 分配到明确定义的事务所有者；用版本化导入映射，不复制未可信状态。 | 事件、水位、证据和收据一致，不能因迁移合成成功。数据库单执行者锁保留。 |
| [responsibility](../../../runtime/crates/jeeves-app-server/src/responsibility.rs) / [旧 scheduler](../../../runtime/crates/jeeves-app-server/src/scheduler/mod.rs) | **统一。** 触发治理保留，旧 scheduler 与周期 worker 的出站/执行路径退出，已有 digest、collect、records、source 适配器改用 ports。 | 版本、时区、DST、追赶和人工审阅保留；一次 occurrence 一个 Run，重复事件不行动。 |
| [权限](../../../runtime/crates/jeeves-app-server/src/permissions.rs)、[ToolRegistry](../../../runtime/crates/jeeves-tools/src/lib.rs)、[SMTP](../../../runtime/crates/jeeves-connector/src/email.rs)、[渠道报告](../../../integrations/channels/src/reports.ts) | **保留执行器与 fence / 重建共同效果网关。** 工具适配保留，结算统一到 operation/delivery；渠道不再自行判断终态后发主动交付。 | 收件者、内容与修订强绑定，未知不盲重发；至少一次通知与必须交付的语义区分。 |
| [研究](../../../runtime/crates/jeeves-research-pack/src/lib.rs)、[飞行查询](../../../runtime/crates/jeeves-research-pack/src/schedule_lookup.rs)、[loop evidence](../../../runtime/crates/jeeves-evidence/src/evidence.rs) | **提取能力包和数据适配**。保留回执绑定、冲突、独立核验、问题树和迁移旧研究证据。 | 展示不冒充验证；新周报主题和第二包不改核心控制流。 |
| [上下文](../../../runtime/crates/jeeves-app-server/src/turn/context.rs)、[投影](../../../runtime/crates/jeeves-loop/src/projection.rs)、[记忆](../../../runtime/crates/jeeves-memory/src/store.rs)、[Provider](../../../runtime/crates/jeeves-provider/src/lib.rs) | **复用存储和适配，改所有权**。卷宗保留，压缩可复盘；计量分离 logical/attempt，校准保持在工具/供应商边界。 | scope、忘记抑制、跨格式续接屏障、缺 usage、成本预算和恢复水位均有回归。 |
| [Go / Runtime discovery](../../../gateway/runtime.go)、[控制面缩容](../../../control-plane/kubernetes.go)、[协议](../../../protocol/src/protocol/v2.rs)、[Web/Tauri](../../../desktop/src-tauri/src/main.rs) | **边界迁移**。生成 DTO、typed status/outbox、IdleSnapshot 和 drain；保留租户鉴权、设备授权与 UI 平台行为。 | Go 不解领域状态；新旧 wire 在同一切换单元升级，过期客户端明确拒绝；本机壳不成为引擎。 |

## 3. 执行顺序、开发数据与回退

| 阶段 | 交付 / 依赖 | 放行与停止条件 |
| --- | --- | --- |
| 0 · 当前 | 固化源码、证据、目标与数据迁移策略 | 评审。Phase 1 前先承认或修复既有红灯。未批准时不建重构分支，不实施。 |
| 1 · 内核薄切片 | 最小 Kernel/Runtime ports、状态/ID、事务和实际效果边界；一条 ReAct 与一条无聊天确定性流程；回归 C01/C04/C06 | Engine-only 编译和运行。F01–F06 相关断点可重复。若两个策略不能共享同一操作/核验/恢复契约，改契约后重验，不扩范围。 |
| 2 · Assistant 竖切 | 主聊天/交办/续办/审批与同一任务投影；移植现有可靠 driver 行为和研究、第二包。依赖 1 | 离线套件基线上无退步，新增能力盲测、真实模型 A/B 按下节门槛；切掉已替换的旧执行链。 |
| 3 · 周期、交付、壳 | 统一 occurrence 与交付 ledger，接 Web/TS/Go/Tauri，完成 C02/C03/C07；先常驻，scale-to-zero 单独放行。依赖 1–2 | 真使用面测签名、设备与租户隔离，有明确 API 版本与迁移方式；未知不重发。 |
| 4 · 复制切换 | 一次性导入和对账，在隔离工作区/部署演练，验收后才切换。依赖 1–3 | 一份执行所有者，完整验收记录计数。更换 schema、wire、合并或推送另获用户指示。 |

迁移先停写并保存可恢复快照。记录 commit、SQLite 迁移指纹、SQLite backup API 的一致性谱系（包括 WAL）、工作区与 Git worktree 清单、产物/证据字节摘要、时间与旧 ID 映射、账号库恢复方法。不要仅复制活动 `state.db`。内置 home export 的数据库快照不等于所有文件跨同一事务，真实演练用停写窗口并逐项核验。[现有 home 导入导出](../../../runtime/crates/jeeves-cli/src/home_cmd.rs) · [旧版演练](../../../scripts/smoke-storage-cutover.py)

| 数据组 | 迁移与验收 |
| --- | --- |
| 身份、会话、记忆、技能与配置 | 保留现有来源/ID、时间、修订、事实有效期、人工编辑和遗忘抑制。重建派生索引并查重，不重新提炼出被删事实。认证物和密钥不跟便携包走，保留指针；原安全存储仍留在原地，测试副本用临时凭据，目标环境重新绑定。 |
| Task / Run / 工作区与证据 | 保留原请求、依赖、历史 Run、产物字节、源哈希、操作、审批和已核实回执。旧 turn-id 映射到新 run，但不覆盖历史；旧按 turn 用量单列，不能补造物理 attempt。对不可读的路径、损坏或丢失证据给逐项异常清单。 |
| 待决、未知、旧定时 | 在途写、send 已授权未有回执、旧状态没有执行器证据导入 `needs_review`。人工暂停、任务等待、到期、审批过期按源状态映射；旧审批和活跃租约不得在新引擎再激活。周期旧主体保留来源，默认以暂停导入并由用户重核准；不补触发已有事件。 |
| 切换及回退 | 预演以新 home、新账号夹具、边界断网运行升级器；对照结构、外键、证据链、事件 cursor 与代表性文件摘要，重复导入幂等、零外发。失败停新引擎；只在确认新侧无外部效果且能封存新写入时，才用快照恢复旧引擎。若已产生可能的外部效果先核对外部记录，保留增量和新 ledger，不以回滚 SQLite 假装撤销。 |

## 4. 故障恢复与部署验收

待实现的测试不算本轮通过。用确定性时钟和回环接收方跑跨进程断点，记录发送端状态、目标端计数和上游核验证据三侧。每个 F 在 ReAct 与确定性策略相关路径至少跑三次，且至少一次无 UI。部署专项另标真实设备与真实 K8s。每项安全不变量 100% 才可放行，有失败保留事件 ID、日志与数据库读回，不能靠重跑掩盖。

| ID | 注入与观察 | 预期 |
| --- | --- | --- |
| F01 | 认领前、认领后未建 Run、原子初始事务前后、旧 worker 迟到、锁竞争 | 同键同摘要只一个 Run；未完成事务无模型请求与副作用。重启由持久边界恢复，出现旧 epoch 拒收。 |
| F02 | 决策后未派发、已持久派发但未收到、真实接收方已接受后丢响应、已结算后掉线 | 只有有据未发或有幂等契约才能重试。接收方计数≤1（必须交付场景），Unknown 保持审阅，核对不执行。 |
| F03 | Worker 重启、会话换客户端、策略/包/模型格式变更、损坏 checkpoint 或证据缺失、上下文压缩和 steer | Pin 与原约束不丢；不交叉回放 opaque 状态。证据失败停核，不转成默认目标；观察次序和已消费输入一致。 |
| F04 | 审批后撤权、换账户/正文/目标、重启过期、浏览器人工接管与设备急停、工作树移动 | 旧摘要/代次不可派发，拒绝不会写；正在发生可未知。来源/租户/任务错配不能访问文件/帧或调用审批。 |
| F05 | 双重触发、事件前后游标乱序、暂停与 due 竞争、DST、only-responsibility 租户即将 idle、冷启动期间新事件 | 重复输入不二次执行；不得静默漏到期，旧缩容 fencing 被拒；有未来活动但无可靠唤醒协议就保常驻。 |
| F06 | 非法/缺失计量、限流、失败前已发请求、重试、保守预算和写到一半 | 记录 attempt 计数和 unknown，不重复扣费；在准入预算前零拨号；部分文件保留核对，未核实产物不解锁下游。 |
| F07 | 核验通过但 outbox 尚未 ACK 后杀进程；同 Task 两个 Run 同终态；外端已确认而本地 marker 缺失 | 两次运行各交付一次，客户端重连读回正确历史；通知可按声明至少一次，用户请求的交付单独核对。 |
| F08 | 旧版快照导入、重复导入、导入中崩溃和回退，隔离 Web/PWA/Mac/渠道切换 | 原 ID 映射、内容摘要与签收引用一致，无跨租户泄露，无自动外发；未测真实设备、K8s 不能称部署达标。 |

## 5. 真实模型方案与决策

预先冻结 baseline commit、候选 commit、用例 ID、模型/路由/供给设置、包和工具特性、语义规则与预算。先用原始公开正文的固定快照对照策略，再单列公网重读对照。两边共享可用资料和能力，不把答案、裁判规则或后续调参写进模型提示。外发只指向授权的受控收件方，验证回执及效果计数，不使用用户账户。报告 logical requests、实际 provider attempts（含续接/重试/故障）、用途、input/output/cache、未知次数、候选成本和独立计时。价格和模型配置在开跑时锁定并核验，费用上限需先确认，不用线上价假设。基础限制建议每个短案例 15 个物理请求、180 秒，每个长案例 45 个请求、20 分钟；如资源不足在预注册里修订，不悄悄豁免失败。

最小矩阵先用两条提供商/协议路由（比如当前启用的一条主路由和一条不同 wire），每种用例每路由至少三轮，baseline 与候选同题同预算，重跑视为独立样本，不覆盖失败。首次运行前固定 8 类和盲评独立判据。

| 用例 | 独立可计量结果 |
| --- | --- |
| L1 简单对话与即时工具 | 不多建任务、不无谓追问；同一消息重放同结果；工具输出不授予新权限。 |
| L2 三源研究与来源失效 | 正文、实体、时间和规格核对，弱搜索结果不能确认；拒绝冲突；必须列缺失来源。 |
| L3 自主长任务和未知效果 | 进程真停后恢复同一目标与工作区，原始约束和新补充均存在，不重发；含仍缺证据而应停下的负例。 |
| L4 新文档交付包和核验错误 | 结构化文件正确并可打开，失败条件保留待补做；对照用同一工具及真实 bytes，不看模型自评。 |
| L5 人工批准、拒绝与撤销 | 精确预览一次许可，拒绝成功写入数为零；撤权后旧批文不触发；受控接收方独立留收据。 |
| L6 没有聊天的确定性流程与混合策略 | 独立 Engine 运行，确定性步骤真实模型请求为零，仅混合分叉按预算调用；恢复/计费方法与 ReAct 一致。 |
| L7 未预写主题的研究周报 | 新组合无需改核心，同次重复事件一次、改期后读新时间窗、失源如实留缺口；被暂停不继续执行。 |
| L8 主对话/设备交付与续办 | 同一目标准备交付后再继续，正确显示同一任务、不同 Run 证据；盲测运行和客户端读回分开判。 |

**建议放行线**：隔离、越权、重复副作用、虚假完成、原约束丢失均为零容忍；各路由 L1/L5 的负例全部通过。主要场景绝对成功率 ≥90%，且不能低于同题基线；每类至少 2/3 通过，失败逐例说明。报告每类分母、成本和 p50/p95，不以小样本 p95 证明 SLA。候选在目标内 p50 实际请求数和 token 不超过同题基线 20%，超出需说明且获明确放行。质量按来源支持、结果准确、遗漏与用户打扰分别盲评。未达到就先选明确的断点补证，再决定推进或退回契约讨论，不用单个质量分覆盖安全失败。

Phase 0 评审提出先在独立分支替换一个执行入口，覆盖 C01 的事务断点。C02/C03 的隔离探针留给托管缩容和渠道交付各自的回归。

## 6. 实施前复审

本地实施从准入开始。现有 worker 已在一个 SQLite 事务中领取队列记录和租约，领取只选出候选工作。授权执行前需复核任务、派发记录、会话和轮次身份。会话占用和并发名额须在同一把锁下取得。路由分类也可能调用模型，应在准入后执行。任务运行状态、回报目的地、Run 和启动事件需要一个共同提交点。其后才会形成包含实际附件与历史的策略检查点。空对话不能代替这一检查点。逐个写入注入失败，并单独验证这两个边界之间中断的结果。

已有[周报冒烟](../../../scripts/smoke-weekly-report.py)注册专用 weeklyReport 动作，保留为兼容和回执回归。能力组合盲测须换用其他来源和新交付要求，关闭该专用动作，走普通组合入口。基线与候选版本使用相同的上下文和副作用额度。

本地实施与本地提交已获授权。开发库实际切换、对外发送及托管部署各自保留独立放行条件。

## 7. 本地实施与证据

`codex/architecture-2-execution` 从上述基线开始实施阶段 1。生产调用已接入执行名额和持久化准入。本节记录准入与恢复的第一批验证。[运行时契约与源码](../../internals/06-app-server.zh.md#任务执行准入)

| 复审或故障注入发现 | 本地可复核的验收 |
| --- | --- |
| 无效契约曾调用分类模型，启动事件写失败后任务仍然执行，会话与全局名额存在竞态。 | `cargo test -p jeeves-app-server admission` 覆盖拒绝后的模型调用数、名额等待及同一 Run 的路由/执行记账。`cargo test -p jeeves-state admission` 依次中止任务、Run、检查点和事件写入，再重试一次。[宿主测试](../../../runtime/crates/jeeves-app-server/src/turn/tests/admission.rs) · [事务测试](../../../runtime/crates/jeeves-state/src/admission_tests.rs) |
| 首轮前崩溃会丢执行输入。进程恢复和人工续跑竞争时，用内存标识的续跑授权曾被另一条恢复路径覆盖。 | 在分类请求已抵达回环提供方时杀进程，连续两次启动不重试。人工确认与对应中断请求在同一事务落库，竞态中的两个入口看到同一份决定。后续新中断需再次确认。断言同一 Run、一次工具调用、一个独立接收回执及可续办的派发记录。[进程测试](../../../scripts/smoke-recovery.py) · [人工续跑事务](../../../runtime/crates/jeeves-state/src/human_pauses.rs) |
| 旧 worker 可能确认后来者的派发，恢复后完成的派发可能一直留在 interrupted。 | 过期续租、错误轮次和迟到的结算均无效。注入确认失败时，任务和租约一起回滚。分别在完成前后重启，均可为原任务领取新轮次。[派发测试](../../../runtime/crates/jeeves-state/src/admission_tests.rs) |
| 开发数据及旧检查点需要可逆演练。 | 用实际 v1–v22 迁移生成临时库，写入中文会话和工作对话，升级并重开两次，核对原行、原始字节和只读升级备份。现有开发库的实际切换仍有独立放行条件。[迁移测试](../../../runtime/crates/jeeves-state/src/db.rs) |
| 宿主和内核的编译边界需要可执行检查。 | `cargo test --locked -p jeeves-engine` 独立运行名额逻辑。`just check-architecture` 检查全部成员；另用临时 workspace 验证重命名、可选、平台限定的反向依赖，以及 build/dev 反向依赖都被拒绝。[内核](../../../runtime/crates/jeeves-engine/src/lib.rs) · [依赖规则](../../../scripts/check_architecture.py) |

候选代码提交 `2a696c3` 的 9 个进程恢复用例独立跑了三遍，三遍全部通过。在路由中止用例中，每遍均观察到一次获批的工具调用和接收端的一次效果。Runtime 契约 7/7、生命周期 5/5，既有周报冒烟和 8 个 Tauri 单测通过。确定性评测 103/103、回放 5/5、长任务 benchmark 11/11。评测使用隔离目录和脚本化提供方，外部真实模型请求为 0。Docker 构建清单覆盖全部 workspace 成员；本机 Docker Desktop 守护进程未运行，镜像构建待验。

## 8. 独立 Engine 纵向验收

同一个本地入口接收两种任务。ReAct 通过配置好的提供方提出读取操作，在下一轮收到真实工具观察，再提交文档草案。确定性复制直接使用准入时冻结的原文。两者共用 Engine 的操作标识、预览摘要、人工决定、派发记录和回执核验。接收端使用独立事务保存文档；收件操作按运行实例去重。[执行内核](../../../runtime/crates/jeeves-engine/src/workflow.rs) · [本地宿主](../../../runtime/crates/jeeves-engine-local/src/lib.rs) · [操作手册](../../operations.zh.md#独立文档执行)

`cargo test --locked -p jeeves-engine-local --test recovery -- --nocapture` 在临时目录里启动实际二进制。测试用 SQLite 写锁分别卡在派发之后、收件之前，以及收件之后、运行结算之前，再强制终止进程。两条路径都要求同一操作最多提交一次、接收端正文与审批全文逐字相同。额外用例覆盖过期与撤销、错误摘要、接收库丢失或替换、正文冲突、模型线路变化以及读取前后模型中断。每个用例从回环 HTTP 接口独立统计请求。兼容参数的 HTTP 400 曾触发第二次发送，单次尝试模式现保留错误并等待人工重试。[故障测试](../../../runtime/crates/jeeves-engine-local/tests/process.py) · [模型传输](../../../runtime/crates/jeeves-provider/src/openai.rs)

本次 8 组测试执行了 13 个进程场景。回环提供方共收到 18 个脚本化请求，复制流程的请求数为 0。两个关键崩溃窗口里，每个成功任务的接收端写入次数均为 1。另用写锁让审批在派发事务等待期间过期，恢复审批后才允许收件。

这里验证的是单机账号下的文档交付及故障恢复。工作台聊天、责任调度、开发库迁移和对外发送仍由现有入口承接。后续替换既有任务执行入口时，需要用相同的接收端判据验证迁移；真实双模型质量、渠道回执和托管故障沿用第 4、5 节。

## 9. 主聊天交办到工作台文档交付

选取单份上传文本生成一个 Markdown 文件。主聊天由真实模型调用既有交办工具；任务事务直接绑定第一个 Engine 检查点。接收端、任务工作区、验证结果与聊天回执分别取证。既有任务队列对三次交办均为零行。追加新要求发生在交付后的另一轮。[交办事务](../../../runtime/crates/jeeves-app-server/src/interaction/handoff.rs) · [工作台宿主](../../../runtime/crates/jeeves-app-server/src/task/document/mod.rs) · [操作手册](../../operations.zh.md#工作台文档交付)

2026-11-28，在隔离账号用 Chrome 上传合成盘点记录，要求生成 `handover.md`，在事项中逐字核对全文、点击「允许一次」，并从文件预览下载。模型为 DeepSeek 的 `deepseek-flash`。首次批准后，对 Runtime 和持有状态库的执行进程组发出 SIGKILL。SQLite 写锁固定中断窗口；进程退出后才释放写锁。每例结算后再重启一次。[浏览器步骤](../../../scripts/smoke-workbench-document.mjs) · [故障与接收端断言](../../../scripts/smoke-workbench-document.py)

| 场景 | 主聊天 / 文档实际请求 | 中断时已收件 | 最终收件 / 主聊天回执 | 接收端回执 ID |
| --- | --- | --- | --- | --- |
| 正常 | 4 / 2 | — | 1 / 1 | `3be5c5dcf48537ca95925bc82892d24d` |
| 收件前中断 | 3 / 2 | 0 | 1 / 1 | `72cf386b0d48fe05483911a288622ee0` |
| 收件后、结算前中断 | 4 / 2 | 1 | 1 / 1 | `ba6ca002ea23c4f792d9ccd97a11408f` |

最终三例共 17 次上游 HTTP 请求，全部返回 200。恢复阶段模型请求为零。收件前恢复要求对原正文重新审批，旧版本被拒；收件后恢复沿用原回执。三例都逐字比较审批预览、收件正文和工作台下载，分别只有一次提交写入和一条绑定验收的完成记录。开发调试另用了 47 次真实请求，含早期中断测试仅杀掉 HTTP 宿主、遗漏独立执行进程的两次无效验收。脚本化用例另测只读策略、陈旧审批、暂停恢复、拒绝及取消。正常真实样本把附件中的“差异 2 件”补述为“尚未处理”；文件存在、字节一致和收件回执都不能证明这项推断。

先构建 CLI、网关和工作台，再运行 `python3 scripts/smoke-workbench-document.py --browser chrome`。真实模型另加 `--live`，通过 `DEEPSEEK_API_KEY` 提供凭据。用 `--output` 指向新的隔离目录可保留各例回执和原始文档。此处验收的是本地工作台收件；外部渠道送达和跨模型质量比较仍沿用第 4、5 节。

## 10. 摘要事实边界与周期私密提醒

用第 9 节同一份盘点材料、同一交办指令和真实 DeepSeek Flash 在浏览器工作台复验三次。三份下载的摘要均写出松塔仓位、实物 37 件、差异 2 件，均未推断处理状态。正常、收件前中断和收件后中断分别发出 4、6、6 次真实请求。回归用例同时检查件数及处理状态。此结果覆盖该样本。[生成指令](../../../runtime/crates/jeeves-engine-local/src/react.rs) · [复验脚本](../../../scripts/smoke-workbench-document.py)

已登记的 interval 或 cron 私密文字提醒由周期时钟触发。领取时冻结原文及截止时间；已启用委托的版本授权同一到期时点的一次原文交付。执行复用第 8、9 节的 Engine 和独立收件库，读回字节后才写入原有报告视图。后续飞书路径迁移见第 11 节。[时点领取](../../../runtime/crates/jeeves-state/src/responsibility_runs.rs) · [执行与投影](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic.rs)

在隔离目录直接登记委托，使用真实 Runtime 时钟，将同一到期时点重复送入调度。SQLite 写锁分别把进程停在派发已记账、收件为 0 份，以及收件已提交、报告尚未结算的位置。在锁内强制终止进程再重启。两例均只有一条唤醒、一条报告、一次接收插入；收件后恢复保留原回执。推进至下一时点后，两次提醒各有独立回执。另两例在中断期间将委托置为暂停且提升版本：收件前暂停最终为 0 份，收件后暂停保留 1 份。周期用例模型请求均为 0。[可复现进程测试](../../../scripts/smoke-periodic-reminder.py)

本阶段的新库和历史增量库都可能显示版本 25。打开数据库时先比对首条迁移校验和，再决定是否需要迁移前快照。对从历史 SQL 重建、带一条既有事项的 v24、v25 临时库分别完成了备份、导入与逐表比对。

## 11. 周期任务外部发送

固定间隔和 cron 的飞书文字提醒在领取时点时进入私密提醒使用的同一个 Engine，两种飞书交付配置均已接入。审批卡展示账号、收件人及完整正文。适配器在消息 POST 前登记一次发送尝试，取得消息 ID 后将 ID 与待核回执一起持久化。[时点领取](../../../runtime/crates/jeeves-state/src/responsibility_runs.rs) · [飞书收件适配器](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic/feishu.rs) · [人工核对与恢复](../../operations.zh.md#周期委托升级)

运行 `just smoke-periodic-feishu`，回环接收端在应答前统计每个消息 POST。测试在等待审批时及重启后重复触发同一时点，并用接收端实际收到的消息核对报告。在取令牌时杀掉进程，当时消息 POST 为零，恢复需重新审批。接收端收件后、应答前杀进程，最终只有一次 POST，委托暂停。消息 ID 已保存后杀进程，恢复只增加一次 GET。另测发送应答丢失、读回应答丢失、正文不符、POST 重定向、拒绝审批和审批预览后更换账号。后一到期时点独立请求审批。上述测试使用真实渠道代码和隔离账号，模型请求均为零。[进程故障测试](../../../scripts/smoke-periodic-feishu.py)

## 12. 飞书研究周报

既有 weeklyReport 登记入口和周期 verifiedSummary 计划在领取时进入 Engine。沿用原有证据校验，核对授权 URL、时间窗口、快照摘要和逐字引文。生成前冻结证据、委托目标和模型，登记本期唯一一次模型请求。Engine 在同一事务中保存完整提案与报告正文，再由既有飞书收件适配器执行审批、单次发送和读回。数据库升级保留旧提醒的原文、检查点和远端消息 ID。[周报生成](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic/weekly.rs) · [数据迁移](../../../runtime/crates/jeeves-state/migrations/0027_periodic_research.sql)

用既有入口登记两条隔离委托，真实 DeepSeek Flash 均从已保存的证据中区分出「Atlas 完成 12 项审查」和「2 项发现仍待独立核实」。两例各请求模型一次，均返回 HTTP 200，各向受控接收端发送一次消息 POST。第一例在生成后终止 Runtime，删除原 claims 文件，重复触发同一时点；重启后审批正文逐字相同，收件读回成功。第二例在收件后丢弃发送应答，委托暂停，回执保持未确认。恢复排期后再次触发原时点，生成与发送计数均未增加。最终验收前另有两次开发复验请求。[最终草稿、用量与请求标识](../../../evals/results/weekly-report-engine-live.json)

运行 `just smoke-weekly-report` 可复验脚本化场景。设置 `DEEPSEEK_API_KEY` 后加 `--live` 可复验上述两个真实模型场景。两种模式共用实际工作进程、审批 RPC 和飞书适配器。另用脚本化模型验证请求发出后、草稿落盘前中断：模型请求一次，发送零次，委托暂停待核对。[进程测试](../../../scripts/smoke-weekly-report.py)

## 13. 主聊天定时提醒

宿主在领取到期任务时按计划类型选择执行器，在同一事务中冻结正文、目的地和截止时间。状态库负责租约与去重。指定时间、延时、固定间隔和 cron 的文字提醒均使用 Engine，支持主聊天、私密草稿和飞书。签名事件继续由动作适配器核对来源。[执行器选择](../../../runtime/crates/jeeves-app-server/src/responsibility/admission.rs)

主聊天接收端在同一事务中写入助手消息并登记消息 ID。授权失效后，执行器仍可核对已经交付的消息并结算。编号所指消息与原操作不符时，该次委托停下核对。进程测试在收件前后强制中断，从接收端统计实际写入，覆盖重复触发、消息被编辑和委托暂停。[主聊天接收端](../../../runtime/crates/jeeves-app-server/src/responsibility/periodic/chat.rs) · [进程故障测试](../../../scripts/smoke-clock-chat.py)

旧库升级时，只有终态报告与已审批操作、内核回执一致的时点才从待核对改为已交付。其余待核对记录和原始检查点保留。

## 14. 预备好的交付物和常驻工作器

委托动作核验来源并产出结果后，宿主冻结正文与读取次数。这些结果与定时提醒共用 Engine 接收端。进程测试在中断派发后更改摘要来源，恢复后校验原文且主聊天仅写入一条消息。[工作器](../../../runtime/crates/jeeves-app-server/src/responsibility/worker.rs) · [重启测试](../../../scripts/smoke-clock-chat.py)

已开通的托管工作区保持一个常驻 Runtime。控制面负责健康检查与部署协调；旧版本中休眠的租户升级后自动重新进入检查并保留身份、凭据与持久卷。Go 夹具先凭三个空产品列表复现旧缩容行为，再验证常驻行为。[控制面](../../../control-plane/README.zh.md) · [回归测试](../../../control-plane/control_test.go)

## 15. 规划、证据与触发器

规划库依赖模型提供方。调用方负责把完整计划写入任务账本并恢复。确定性验收与工具结果观察归属验证库。研究证据检查依赖工作区文件实测，可独立于数据库和模型运行。工具注册和时钟适配器共用计划声明与路径约束。架构检查约束各库的直接依赖。[依赖图](../../architecture.zh.md) · [计划原子提交测试](../../../runtime/crates/jeeves-app-server/src/turn/plan_tests.rs)

## 16. 开发数据离线演练

原开发库在编号 21 记录了与现行迁移 22 相同的浏览器迁移字节。导入时先比对先前各迁移的校验和及浏览器实际表结构，再在同一事务内移动原迁移记录并执行缺少的研究迁移。其余校验和异常仍会阻止升级。[迁移识别](../../../runtime/crates/jeeves-state/src/db.rs)

从版本 21 只读导出得到 176 个文件。分别向两个空目录离线导入并升到版本 32，均保留了 240 条聊天消息、8 个任务、13 次运行、8 条产物记录、7 条核验记录、303 次工具操作、110 条审批和 295 条历史模型请求。两次都没有补造物理请求。升级前的数据库快照保留了逐行核对过的原记录。加入清单外文件后，导入在发布前停止。源库仍为版本 21。此次演练未打开外部工作树、激活工作器或部署托管服务。[演练脚本](../../../scripts/smoke-storage-cutover.py)

## 17. 研究能力边界

工作台和任务入口都调用研究能力包。长期任务按任务 ID 打开已保存的证据。宿主直接注册能力包，包内仍使用 Runtime 工具注册表。原有研究记录沿用既有格式。[注册入口](../../../runtime/crates/jeeves-app-server/src/turn/execution.rs) · [能力包](../../../runtime/crates/jeeves-research-pack/src/lib.rs) · [证据存储](../../../runtime/crates/jeeves-state/src/research.rs)

## 18. 时钟归属与文件交付

通用时钟任务保留自身的会话历史，以触发键作为执行身份。工作台、任务队列与时钟向同一执行入口显式提供来源。同会话里的其他活动任务不会获得该时钟的操作或模型用量。启动时，中断的时钟回合等待核对；已有正文的任务可独立完成交付。[执行入口](../../../runtime/crates/jeeves-app-server/src/turn/entry.rs) · [时钟回归测试](../../../runtime/crates/jeeves-app-server/src/scheduler/tests.rs)

文件接收端按照冻结正文的摘要核对文件，读回一致后 Engine 才结算唤醒记录。一份 240,000 字节的报告在本地回执丢失后恢复成功；若文件已被取走，交付停下等候核对，原文件放回后才完成。恢复期间未重新生成或发布文件。[文件接收与恢复](../../../runtime/crates/jeeves-app-server/src/schedule_output.rs)

## 19. 结构化文档验收

工作台沿用现有交办入口，把单份上传材料和 JSON 指针条件交给文档能力包。Engine 和 ReAct 适配器沿用原实现。脚本分别在收件前后中断，两次都只交付一次；确认草拟的完成条件后，原审批失效。两次真实模型诊断发现，模型同时草拟目标时会转入通用文件写入。修复后，一次新的 DeepSeek 验收发出 7 次成功请求，只交付一次。下载的 JSON 可解析，仓位为松塔，实物 37 件，差异 2 件。[文档契约](../../../runtime/crates/jeeves-document-pack/src/lib.rs) · [复验入口](../../../scripts/smoke-workbench-document.py)

## 20. 重启后的操作身份

Engine 按会话回合、执行轮次、模型步骤和步骤内序号标识操作。模型提供的调用编号用于配对模型请求与回复。即使一批操作尚未完成，检查点也会在准入事务里记下已分配的最高步骤。恢复测试让模型重复使用同一调用编号，确认中断的读取与下一次成功读取各占一条记录。迁移 34 保留既有操作 ID 和交办引用。[操作记录](../../../runtime/crates/jeeves-state/src/operations.rs) · [恢复测试](../../../runtime/crates/jeeves-app-server/src/resume_tests.rs)

## 21. 三来源私密周报

在未配置模型的宿主中注册树冠、河流和草地三个受控观测来源，人工审阅每周触发、来源字段、七天窗口及私密交付，随后批准将河流窗口缩短至一天。每期仅读取三次，模型请求为零。两期分别重复触发，各产生一份收件；独立读回正文与报告一致，窗口外记录均被排除，两期分别标记一处和两处证据缺口。来源格式错误或被撤权另有阻断回归。[组合验收](../../../runtime/crates/jeeves-app-server/src/responsibility/collection_tests.rs) · [记录能力包](../../../runtime/crates/jeeves-records-pack/src/collection.rs)

## 22. 主聊天回执与已提交交办

此前回执写入失败后，会话中仍能看到那次问答。现在 Runtime 将会话与可重放事件一起提交，再发布完成答复。人工确认可以独立于模型运行。任务卡按原消息读取已提交交办，即使批次里的第二项失败，第一项仍然可见。故障测试同时覆盖模型答复和人工指令。开发数据从版本 21 两次导入版本 35 均保留 303 条操作和 110 条审批。[故障测试](../../../runtime/crates/jeeves-app-server/src/interaction/tests/receipts.rs) · [回执事务](../../../runtime/crates/jeeves-state/src/interactions.rs)

## 23. Assistant 入口与任务交办

Assistant 判断一条消息应答复审批、保存私密草稿、续办原事项、开启已配置能力的任务，或留在主聊天。它验证交办使用的人类原话，并将先前对话标为背景。宿主提供发送者权限、已注册能力命令与具体执行。该库没有工作区依赖，独立验收用未见过的盘点命令，经同一入口传递自身的任务契约。[Assistant](../../../runtime/crates/jeeves-assistant/src/lib.rs) · [宿主装配](../../../runtime/crates/jeeves-app-server/src/interaction/mod.rs)

## 24. 多次执行的结算归属

此前旧执行迟到的结果可以结束已经交给下一次执行的任务。Engine 定义任务和执行状态，SQLite 在提交完成前核对最新执行、当前回合、已有终态和人工暂停。重复结算保留首次证据。完成记录写入失败时，检查点与执行一起保持开放。回归测试先启动两次执行，提交旧结果，再尝试改写新执行的人工取消决定。[状态定义](../../../runtime/crates/jeeves-engine/src/lifecycle.rs) · [事务回归](../../../runtime/crates/jeeves-state/src/completion_tests.rs)

## 25. 本地迁移验收

以下记录对应执行分支截至 `e764b52` 的源码与复验结果，逐项对应第 2 节的九条迁移边界。

| 源码边界 | 实现与实测结果 |
| --- | --- |
| Assistant 与协议宿主 | Assistant 决定如何接收请求、处理审批和交办。宿主先提交对话、重放事件和任务关联，再公布答复。同一请求恢复时能取回原结果。见第 22、23 节。 |
| 任务与运行 | 准入绑定会话、派发、回合与运行。只有当前运行能结算任务。杀进程并更换原模型端点后，新端点收到 0 次请求；恢复原端点并明确续跑后只交付一次。仅切换默认配置仍会使用原路由。[路由绑定](../../../runtime/crates/jeeves-app-server/src/run_route.rs) · [进程测试](../../../scripts/smoke-runtime-contract.py) |
| ReAct 执行循环 | 通用循环经宿主提供的工具接口执行。Engine 持有操作序号和生命周期规则。独立程序通过 SQLite 适配器执行 ReAct 和确定性文档任务；通用任务仍使用 app-server 宿主。[工具接口](../../../runtime/crates/jeeves-tool-port/src/lib.rs) · [独立程序恢复](../../../runtime/crates/jeeves-engine-local/tests/process.py) |
| 持久化 | 开发库 schema 21 的 176 个文件在两个独立目录导入到 schema 38，均保留 240 条消息、8 个任务、13 次运行、303 条操作、110 条审批和 295 条历史模型请求。损坏副本被拒绝，已验证回滚。源库仍为 schema 21。[数据演练](../../../scripts/smoke-storage-cutover.py) |
| 触发与交付 | 时钟从 07:59:58 忙到 08:01:01 后能补领 08:00 的到期任务。历史摘要保留已审批的输入、历次修订及未处理触发的原始标识。托管与自托管模式均跑通了定时和签名事件用例。[时钟迁移与收件测试](../../../scripts/smoke-clock-chat.py) · [周期委托](../../../scripts/smoke-recurring-work.py) |
| 权限与外部副作用 | 固定文本飞书提醒和模型周报共用审批、发送意图和接收端回读。接收后丢失应答时，接收端只记录一次 POST，该次任务暂停核对。渠道适配器按账号与运行单独领取尽力投递的通知。[飞书测试](../../../scripts/smoke-periodic-feishu.py) · [渠道通知](../../../integrations/channels/src/reports.ts) |
| 专业能力 | 研究、Markdown/JSON 文档验收与结构化记录时间窗口各自有明确归属。三来源私有周报通过既有组件组合完成，输出中列出缺失的证据。见第 17、19、21 节。 |
| 上下文与计量 | 经五次模型请求和上下文压缩，原始来源及修订后的上限仍有效。两类脚本化模型接口均验证了用量不明时，有预算限制的任务会在下次请求前等待负责人核对。[进程测试](../../../scripts/smoke-runtime-contract.py) |
| 客户端与部署 | 本地网关路由、生命周期、Tauri 及桌面测试通过。已开通的托管租户保持常驻。启用缩容至零前，还需带版本的排空唤醒协议和真实集群验收。见第 14 节。 |

在 schema 38 上，DeepSeek Flash 通过工作台完成三次 JSON 交办。正常交付、收件前重启、收件后重启分别用了 5、5、7 次实际请求，全部返回 HTTP 200。两个中断点分别已收到 0、1 份文档，最终三次均只有一张回执，交付内容字节一致（松塔、37 件、差异 2 件）。另一次 Chrome 下载 Markdown 使用 7 次请求，文件准确描述差异数量，没有自行判断处理状态。[工作台验收](../../../scripts/smoke-workbench-document.py)

两次真实模型周报均生成一次、向受控接收端 POST 一次。生成后重启沿用原审批内容，通过一次回读确认交付。丢失发送应答时，该次委托停在待核对。两份周报均区分了已完成的 12 项审查与待独立核实的 2 项发现。[周报验收](../../../scripts/smoke-weekly-report.py)

第 5 节的双供应方对照和独立盲评仍需第二条获准的真实模型路由和费用预算。真机与托管上线验收分别需要对应环境。本地演练验证了导入与回滚，生产切换另行授权。

## 26. app-server 宿主中的通用任务执行

第 25 节在 `12ad480` 上验证了多条完整任务。此次把同一个工作台任务从两个宿主入口分别追到终态，复现了以下遗漏。验证使用实际进程、临时数据库、受控模型响应及独立计数的本地收件端。

| 边界 | 复现的缺陷 | 当前归属与故障证据 |
| --- | --- | --- |
| 执行 | 文档检查点丢失也会抹去选择执行者的依据。通用任务缺失检查点后可以另起一轮。 | 准入事务固定每次运行的执行者，同时保存检查点和开始事件。两方均不能接管对方的运行。删除文档检查点后，任务停下，新增模型请求和交付均为零。[运行准入](../../../runtime/crates/jeeves-state/src/admission.rs) · [数据库约束](../../../runtime/crates/jeeves-state/migrations/0039_task_executor.sql) · [通用恢复测试](../../../runtime/crates/jeeves-app-server/src/task/recovery_tests.rs) |
| 审批 | 重启后工作台能看到待审文档，在主聊天批准却无法生效。 | 主聊天和 RPC 使用同一条审批命令，按持久化运行记录找到执行者。重放聊天请求、再从卡片提交相反决定，最终只有一条审批决定和一次交付。[审批入口](../../../runtime/crates/jeeves-app-server/src/pending_approvals.rs) · [工作台故障测试](../../../scripts/smoke-workbench-document.py) |
| 恢复与副作用 | 通用发送工具已将内容送达，本地写回结果失败却被报为模型失败。取消停下的任务后也无法再补录收件方证据。 | 两类策略均先记录派发，再调用适配器。写操作结果无法确认时停止后续操作。重启后接收端只有一份，后续归档未执行，取消任务后仍可登记人工核对结果。若派发记录未写成，发送为零。[Engine 派发边界](../../../runtime/crates/jeeves-engine/src/effect.rs) · [通用 ReAct](../../../runtime/crates/jeeves-loop/src/lib.rs) · [进程测试](../../../scripts/smoke-runtime-contract.py) |
| 结算与依赖 | 通用运行写入失败仍可返回取消成功。文档完成时可能缺少运行事件，也无法唤醒等待它的通用任务。 | 两种策略通过同一事务保存任务状态、终态事件和所有者回执。收件后注入事件写入故障，重启后只留下一个收件产物和一份验收完成回执。另一个用例只启动一次下游任务。取消提交失败时保留原等待记录和检查点。模型报错又遇到失败回执写入故障时，通用任务仍保留检查点供核对。等待事件与终态事件也分别记录。[任务事务](../../../runtime/crates/jeeves-state/src/tasks.rs) · [依赖唤醒](../../../runtime/crates/jeeves-app-server/src/task/mod.rs) · [取消故障测试](../../../runtime/crates/jeeves-app-server/src/task/waits_tests.rs) |

**仍有差异的部分。** 通用 ReAct 由宿主提供模型、权限及工具，逐项保存工具结果。审阅交付冻结获准的内容，可向指定收件端查证。两者分别读取各自的检查点和授权证据。宿主按准入时绑定的运行身份选择适配器，从同一数据库快照分配恢复工作。此阶段的独立命令覆盖文档 ReAct 和确定性流程。通用工具的后续迁移见第 27 节。[恢复清单](../../../runtime/crates/jeeves-state/src/checkpoints.rs) · [审阅交付](../../../runtime/crates/jeeves-engine/src/workflow.rs) · [独立进程测试](../../../runtime/crates/jeeves-engine-local/tests/process.py)

第 2 节的其余条目沿用第 25 节记录的 Assistant 交办、能力包、上下文计量与外壳边界。本次将版本 21 的开发数据两次导入版本 39，保留 240 条消息、13 次运行、303 条操作、110 条审批和 295 条模型请求。损坏的导入包被拒绝，回滚通过。飞书周期任务和周报使用受控接收端。双供应商真实模型比较、真机和托管环境的排空与唤醒仍需各自的验收环境。[导入演练](../../../scripts/smoke-storage-cutover.py) · [周期飞书](../../../scripts/smoke-periodic-feishu.py) · [周报](../../../scripts/smoke-weekly-report.py)

主聊天集成测试分别交办两项通用任务，重放同一消息，再续办其中一项，并在重新连接后答复审批。两项初次交办各有一次文件写入。测试模型原先会把自查指令写进交付文件，修正后在自查阶段读取已写好的文件。[交互测试](../../../scripts/smoke-interaction.py) · [测试模型](../../../scripts/smoke-desktop.py)

## 27. 独立 Engine 与工作台执行通用工具任务

两端在受控收件箱上执行相同的通用 MCP 发送任务。收件端逐次追加参数并刷盘，不做去重。每端分别跑完正常发送、审批前中断、收件后回执返回前中断、收件后丢弃回执四例。真实 DeepSeek Flash 在每端四例的物理 HTTP 请求数分别为 2、3、2、2，全部返回 200。每例都写入一条消息，得到一次最终交付记录。工作台从任务 RPC 进入，审批走一次性卡片答复。脚本模型另行覆盖相同矩阵。[独立入口](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) · [工作台入口](../../../runtime/crates/jeeves-app-server/src/turn/execution.rs) · [进程故障验收](../../../scripts/smoke-general-react.py)

首个检查点会清除临时启动输入，模型和连接器绑定因此必须随运行保存。操作已登记、结果未知时，两次重新驱动或重启都停在人工核对，新增模型请求为零。收件端证实为空后重新审批；已收件则记录消息凭据，继续生成汇报。任务汇报与外部收件证明分别核验。[操作与检查点](../../../runtime/crates/jeeves-react-runtime/src/checkpoint.rs) · [人工核对](../../../runtime/crates/jeeves-react-runtime/src/recovery.rs)

## 28. 从通用任务准入到主聊天最终回执

工作台和本地 Engine 调用相同的命令来启动通用运行、校验检查点、记录人工核对和提交最终回执。工作台提供聊天交办证据、设备状态、审批界面和任务通知。暂停后仍沿用原运行标识。即使检查点的消息历史为空，持久化的未决操作也会阻止恢复执行和成功交付。[执行边界](../../architecture.zh.md) · [事务回归用例](../../../runtime/crates/jeeves-state/src/admission_tests.rs)

浏览器在主聊天中输入真实交办，打开工作台，核对发送参数并点击「允许一次」。受控收件端逐条落盘，允许重复收件。每个中断场景连续重启两次，任务均等待人工核对，新增模型请求为零。完成后再次重启并重放原交办，仍只有一次任务运行、一条终态回执和一条主聊天交付消息。任务未指定机器验收项，回执状态为 `produced_unverified`。测试独立清点收件端记录并核实回执号。[浏览器与进程测试](../../../scripts/smoke-general-handoff.py) · [收件端](../../../scripts/smoke-general-react.py)

| 中断点 | DeepSeek Flash 的 HTTP 200 次数 | 工作台批准次数 | 实际收件数 | 主聊天回执数 |
|---|---:|---:|---:|---:|
| 正常交付 | 6 | 1 | 1 | 1 |
| 审批前 | 7 | 1 | 1 | 1 |
| 已审批、收件落盘前 | 7 | 2 | 1 | 1 |
| 已收件、等待应答 | 4 | 1 | 1 | 1 |
| 收件端退出、回执丢失 | 4 | 1 | 1 | 1 |

第三行的两次批准对应两次尝试。首次获批后进程在收件落盘前中断。人工确认未收到后，工作台要求核对并批准新的请求。脚本模型还在正常交付的自检回合再次尝试发送，Engine 返回已有回执，收件端始终只有一条。

另一次重启测试在收件落盘、应答尚未返回时，把检查点时间回拨了 48 小时。旧的启动路径会丢弃检查点，留下未决操作。Engine 现先检查操作再应用自动过期规则。真实模型复验共 5 次 HTTP 请求、1 次工作台批准，收件端与主聊天各保留 1 条。[自动恢复](../../../runtime/crates/jeeves-react-runtime/src/restore.rs)

## 29. 通用任务多轮执行与验收交付

此前工作台独自决定何时补做、判定目标和自检；独立通用命令只准运行一轮，可能在模型结束回复时直接结算。两个入口现在都调用 [Engine 轮次驱动器](../../../runtime/crates/jeeves-react-runtime/src/driver.rs)。[工作台适配器](../../../runtime/crates/jeeves-app-server/src/turn/driver.rs)和[独立程序适配器](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs)提供执行能力。[验收判定](../../../runtime/crates/jeeves-react-runtime/src/driver/assessment.rs)决定续跑、停待处理或结算。新一轮获得新的模型上下文后，可重新读取所需文件的内容。

[进程故障测试](../../../scripts/smoke-general-rounds.py)交办了一条库存抄录任务，要求把源文件的数据写入 JSON 产物，验收条件固定为数值 `/count == 37`。受控数据源起初是 36。第一轮失败证据入库后，测试在下一次请求发往模型前拦住请求、强制终止进程，将数据源修订为 37，再重启原运行。两端的真实 DeepSeek Flash 都重新读取了证据并通过验收。测试独立计算交付文件摘要并与验收记录比对。完成后再重启并重放，新增模型请求和最终回执均为零。

| 入口 | 上游 HTTP 成功请求 | 原运行内的验收 | 最终回执 |
|---|---:|---|---:|
| 独立命令 | 10 | 失败、通过 | 1 |
| 工作台任务 RPC | 9 | 失败、通过 | 1（主聊天也仅发布一次） |

脚本回归还覆盖自检中断后只自检一次、按人工目标逐轮判定、恢复连续停滞计数，以及注入轮次写入故障。最后一种情况下，失败验收和下一轮检查点一起回滚，任务停待处理。本次验收覆盖独立进程和工作台协议上的本地文件交付。

另一次脚本复审开启了可选计划。此前独立命令虽保存了首版计划，第一轮模型却没有收到它。两端现共用计划提示的装配；脚本检查首次执行确实收到第一版，验收失败并重启后收到第二版。

## 30. 对照目标复审尚未完成的工作

复审源码为 `9aef81e`。第 25 节是当时的本地验收快照，第 27–29 节已补齐通用工具的执行、审批、人工核对、轮次、自检、验收和最终回执。以下对照第 2 节的九行，列出下一次可以实际验证的退出条件。

| 矩阵边界 | 当前实现与剩余工作 | 可验证的退出条件 |
| --- | --- | --- |
| 主聊天与 Assistant | 主聊天承接和交办已拆出。设备、会话、审批卡和投影应保留在宿主。目标 L8 的同一事项多次运行、跨端查看与续办仍缺本轮真机证据。[Assistant](../../../runtime/crates/jeeves-assistant/src/lib.rs) | 在配对设备和工作台续办同一事项，逐次读回对应 Run 的产物和回执。 |
| 通用任务与运行 | 两端共用 Engine 的等待、暂停、信号与认领规则。独立程序可在同一任务上准入后续运行。 | 本行的故障验收见第 31 节。跨设备查阅仍列在主聊天与 Assistant 一行。 |
| ReAct 与内核依赖 | 两端使用共享轮次存储接口。独立命令通过默认的 `react` 功能装配模型和 MCP。最小构建与默认构建共用审批、交付及恢复路径。 | 第 34 节验证轮次存储，第 36 节验证关闭默认功能时的依赖树、实际交付和跨构建恢复。 |
| 持久化与开发数据 | 已用开发库副本完成 v21 到 v39 的双份导入、对账、损坏拒绝和回退。实际工作区、账号与客户端的停写切换仍待单独放行。[第 26 节的导入证据](../../../scripts/smoke-storage-cutover.py) | 在指定切换环境保存快照，核对工作树、账号凭据指针、产物摘要和在途记录，并证实只有一个写入者。 |
| 周期触发与执行 | 通用 cron 和签名事件在准入时绑定 Engine 身份。旧工作器退出、跳过原因和交付的故障证据见第 32 节。 | 真实集群跨宿主接管仍待部署验收。 |
| 权限与副作用 | 第 26–28 节的审批、未知发送停核和终态事务已有故障证据。命令验收由工作台提供授权执行器；独立宿主提供文件、配置的 MCP 工具及本机审批。飞书实际渠道代码已在受控收件方验证。[工作台命令端口](../../../runtime/crates/jeeves-app-server/src/turn/accounting.rs) · [独立工具装配](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) | 对声明支持的宿主能力分别验证审批、撤权、设备急停及回执读回。若独立宿主需要命令验收，接入授权执行器后验证拒绝与恢复。 |
| 专业能力 | 馆藏研究与既有公共研究会话均通过版本化声明接入，共享 ReAct 适配器为两个宿主选择来源并核验报告。[注册入口](../../../runtime/crates/jeeves-react-runtime/src/capability_pack.rs) · [公共研究流程](../../../runtime/crates/jeeves-react-runtime/src/public_research.rs) | 第 39、40 节已验证本机注册、升级、重启、引文及一次交付。托管集群故障切换仍待验收。 |
| 上下文与计量 | 第 35 节覆盖目标裁判，第 37 节覆盖限定证据的通用任务。两端在相同权限下保留修订、读取范围和原 Run。 | 第 38 节已在两个本机宿主验证连接器升级及真实模型读取。托管部署和双模型发布对照仍待验收。 |
| 协议、客户端与托管 | 工作台和 Runtime 均核对协议版本，RunView 使用生成的状态枚举。跨语言故障证据见第 33 节。 | 托管保持单副本常驻。缩零前仍需验证带代次的排空、唤醒与真实集群故障恢复。 |

本次复跑架构检查、六项通用轮次进程用例、33 项 scheduler 测试、9 项作业等待测试和 1 项周期路由测试，均通过。正常依赖树中独立程序含 MCP 与 wire，不含 app-server 或 Assistant。本次新增真实模型请求为零；上一节记录的是同一源码版本的前序实测。

发布验收另有两项证据欠缺。第 4 节要求相关策略对 F01–F08 的每个故障点至少三次，现有专项报告尚未汇总到这一粒度。第 5 节要求冻结基线和候选，在两条真实模型路由上完成 L1–L8 的同题对照、独立盲评和用量成本统计。已有 DeepSeek 实测和脚本回放可作为其中的素材。

## 31. 通用任务等待、暂停与按 Run 交付

两个宿主都从[共享等待逻辑](../../../runtime/crates/jeeves-react-runtime/src/waits.rs)获取唤醒决定。工作台提供定时检查、连接器和执行槽位，独立程序由本机账号调用 `drive`。暂停允许保存匹配的输入。人工继续时恢复原 Run 的等待，成功认领时一起提交输入证据和检查点。独立程序可用稳定请求键给同一 Task 开启新 Run。独立程序的工具配置仍决定它能启动哪些作业。

[进程测试](../../../scripts/smoke-general-waits.py)在两个宿主分别重放信号、尝试更改同一事件的数据，并在唤醒检查点写入时注入事务失败。暂停和失败期间新增模型请求均为零。重启后数据库只记录一次原 Run 的等待认领。同一 Task 的两次运行各有一条终态回执，重放同一后续请求没有增加回执。另在独立程序的模型响应返回前暂停，验证迟到的工具调用没有执行。测试使用受控模型响应。

## 32. 通用 cron 与签名事件

[Engine](../../../runtime/crates/jeeves-react-runtime/src/triggers.rs) 持有执行租约、派发状态及已保存结果。时钟和签名入口提供经授权的输入。cron 使用通用任务 Run；事件适配器将正文交给已有周期交付流程。运行与恢复、跳过记录和通知核对方式见[运维手册](../../operations.zh.md#定时任务恢复与投递)。

[cron 故障测试](../../../scripts/smoke-cron-execution.py) 从过期租约接手，在结果入库和文件回执处制造失败，再在 HTTP 接收端已收件、尚未响应时终止进程。单次运行产生一份完整文件和一次 HTTP 请求。另一条用例在模型请求进行中终止进程，重启后保留一次尝试，进入核对。[签名事件测试](../../../scripts/smoke-recurring-work.py) 覆盖重复签名包、失效租约、正文交接失败和重启，匹配动作执行一次，主聊天收到一条带来源的消息。测试使用本地进程、受控模型及接收端；签名事件分别经过自托管和本地托管模式。

## 33. 工作台协议协商与运行历史

`just smoke-web --protocol` 在隔离目录中连接 Chrome 工作台、Go 网关和 Rust Runtime。测试检查省略版本时的发现、显式匹配、不兼容请求的错误，以及六种历史状态的读回。损坏的历史行触发读取失败。另给浏览器注入声称成功但版本错误的服务端响应，验证工作台停在连接阶段；恢复真实响应后，原草稿仍在且未被发送。运行历史使用受控数据行，未调用模型。[协议契约](../../protocol.zh.md#能力协商) · [跨语言验收](../../../scripts/smoke-web-protocol.mjs)

## 34. 多轮执行的存储边界与目标验收

工作台和独立程序都在启动轮次驱动时绑定任务、运行、会话和回合。[轮次存储接口](../../../runtime/crates/jeeves-react-runtime/src/round_ledger.rs)负责读取该轮的执行记录，并在同一事务内保存验收证据与下一轮检查点。目标裁判可以使用确实为空的会话记录。记录读取失败时，任务进入“需要关注”，保留失败原因。

[双宿主故障测试](../../../scripts/smoke-general-rounds.py)在工具写入成功后向测试会话注入无法解码的历史行，检查裁判调用数和最终交付数都为零。另一项注入故障使续轮事务回滚，检查验收记录和下一轮检查点均未写入。两项均使用受控模型。

另用真实 DeepSeek Flash 复验轮次存储和文件验收。两端先写入 36，验收失败，在下一轮中断；重启后在原 Run 写入修正值 37。独立程序和工作台各发出 8 次上游请求，全部 HTTP 200，各有一份最终回执。重放已完成的 Run 新增请求数和回执数均为零。

## 35. 双宿主目标裁判的上下文

[轮次故障测试](../../../scripts/smoke-general-rounds.py)在原会话中写入一组超过 8000 字符的旧问答和一组简短的新批注，直接检查发给受控裁判的请求。两端的裁判都能读到原委托、本轮完整答复以及角色正确的新批注，并看到旧记录已省略。裁判第一次要求继续，进程在下一轮中断，恢复后第二次判定通过，只产生一份最终回执。另分别注入超长的本轮答复，两端的裁判调用和最终交付均为零。[裁判证据契约](../../internals/06-app-server.zh.md)

## 36. 最小独立 Engine 构建

[依赖检查](../../../scripts/check_architecture.py)核对关闭默认功能后的实际生产和构建依赖。此时项目内仅有独立宿主、Engine、配置库和共享设置类型四个包。协议仍从同一套设置类型导出 TypeScript 和 JSON Schema。

`just smoke-engine-builds` 运行[进程测试](../../../runtime/crates/jeeves-engine-local/tests/process.py)。收件前中断时，确认缺件后必须重新审批；收件后中断时，恢复读取已有回执。两种故障各只发生一次实际写入。审批过期、撤销、接收端证据冲突和检查点版本异常均有独立用例。跨构建测试用默认程序交办、最小程序准备并审批、默认程序交付，再用最小程序重放并读回同一回执。已有模型任务的执行与批准在最小程序中被拒绝；在此撤销已有授权后，完整程序也无法发送。复制用例的模型请求数为零。模型路径使用受控接收端和模型。

## 37. 双宿主的证据范围、修订与重启

独立驱动此前没有设置每次模型请求的压缩预算，工作台的进行中修订依赖进程内转向。现在两端在原 Run 上读取持久修订，使用共同的压缩预算，并在执行模型回复前检查修订是否变化。证据任务的来源由创建时声明的工具及完整参数限定。[共享回合](../../../runtime/crates/jeeves-react-runtime/src/round.rs) · [修订记录](../../../runtime/crates/jeeves-react-runtime/src/revisions.rs) · [读取权限](../../../runtime/crates/jeeves-tools/src/permissions.rs)

`just smoke-general-context` 让两个宿主处理同一条库存任务。两个来源均已安装，权限为标准模式，仅授权库存页的读取。原始库存为 37，进程运行时用户将上限从 90 改为 24，再改为 17。分别在修订落盘后、含修订及压缩记录的请求发出后强杀进程。每例均在原 Run、原 Turn 恢复，交付值 17 和获准来源的随机凭证。连接器各收到一次获准读取，未获准的工具、同工具的其他参数以及直接文件读取均未取得证据。四例使用本机进程与受控模型。[故障测试](../../../scripts/smoke-general-context.py)

## 38. 限定证据的 Run 中途升级连接器

此前任务重启后，相同的工具名和参数可能指向已替换的连接器。现在两个宿主均在准入时保存来源凭据，再次调用模型前核对实际安装的来源。兼容的本地版本须匹配交办时已授权、恢复时仍受信任的入口文件摘要。新注册的读取工具不进入原授权。核对失败时，原 Run 停下等人核对。[连接器身份](../../../runtime/crates/jeeves-mcp/src/evidence.rs) · [原授权比对](../../../runtime/crates/jeeves-tools/src/evidence.rs) · [原 Run 恢复](../../../runtime/crates/jeeves-react-runtime/src/evidence_scope.rs)

`just smoke-evidence-upgrade --live` 使用 DeepSeek Flash，在工作台任务接口和独立 Engine 交办了同一条库存任务。两端均在 v1 读取库存 37，接收上限改为 17 的修订，在下一次请求发往模型前强杀进程。切换到预先授权的 v2 后，两端重启都只读取校验页，在原 Run、原 Turn 交付一次，结果含数量 17 和该页的随机校验码，每端各有 3 次模型请求返回成功。切换到交办之后才加入信任配置的版本时，两端各在中断前成功请求模型 1 次，重启后模型请求、连接器读取、交付均为 0。四例合计收到 8 个 HTTP 200。连接器和两个宿主在本机运行，模型请求实际发往远端。

`just smoke-evidence-upgrade` 用受控模型为每个宿主各验证十种情况：兼容升级、事后加入信任、参数模式变化、服务身份缺失、原授权凭据缺失、资源变更、同版本替换程序、撤销信任、读取范围缺失、连接地址变更。测试统计实际读取与最终回执，检查压缩后的模型请求，并主动请求新增工具和未授权页面。参数模式变化触发停核后，即使恢复原连接器也需人工继续。本节覆盖本地证据连接器升级；专业能力包升级和托管故障接管仍待验收。[故障测试](../../../scripts/smoke-evidence-upgrade.py)

## 39. 专业研究能力包的注册与在途升级

[纺织品展柜声明](../../../capability-packs/textile-light.json) 提供两版馆藏规则，并将每个命名来源映射到精确的 MCP 工具调用。既有研究能力包面向商户与时刻表证据，本次选用展柜照度记录仪和两份不同的藏品凭证。全部馆藏规则与来源映射都在声明内。工作台和独立程序共用通用 ReAct 驱动、用户授权、操作记录与交付回执。包所需的每个来源都须得到用户授权；用户多给的权限不会扩大包的映射范围。[注册与版本摘要](../../../runtime/crates/jeeves-react-runtime/src/capability_pack.rs) · [原授权与交付核查](../../../runtime/crates/jeeves-react-runtime/src/evidence_scope.rs)

| 两端各执行的 DeepSeek Flash 场景 | 每端实际读取及交付 | 每端成功请求数 |
| --- | --- | --- |
| 读表后强杀，安装 v2，保留 v1 后重启 | 原 Run、原 Turn 各读一次照度表和展出凭证；重启后只读展出凭证。按 v1 将 62 lux 判为 SHADE，并附该页随机凭证。再次重启后仍只有一条最终回执。 | 3 |
| 升级后重新交办 | 用旧授权交办被拒绝。显式批准库房凭证后，v2 读取照度表和库房凭证，将相同的 62 lux 判为 DISPLAY，附新凭证，交付一次。 | 3 |
| 中断期间撤回 v1 | 强杀前读取一次照度表。重启两次后原 Run 仍等待核对，后续模型请求、资料读取和交付均为零。 | 1 |

六次实测通过本机工作台任务接口及独立程序访问受控馆藏记录，远端模型成功响应 14 次。脚本在每端验证八种情况，除兼容升级和撤回外，还覆盖同版本改规则、重映射来源、固定版本凭据损坏、连接器资源变更、模型漏读以及两页已读完但最终模型请求尚未返回时撤回旧版。此前模型漏读藏品凭证并自述完成时能交付；共享驱动现在须在结算前逐项核对原 Run 上成功执行的工具名和完整参数。受控模型还主动请求了用户授权但包未映射的员工页，连接器实收零次。原声明遭修改触发停核后，恢复原文件仍需人工继续。馆藏规则的解释以实测判定和随机凭证验证；版本、来源覆盖和回执数量有独立记录。[运行 `just smoke-capability-pack`，加 `--live` 可复验真实模型](../../../scripts/smoke-capability-pack.py)

## 40. 既有公共研究会话迁入注册流程

工作台原有的快速研究和长期研究指令都从注册入口选择内置公共研究包，独立程序接受相同的长期研究指令。共享准入流程绑定交办问题、来源授权、工具身份与版本摘要。两个宿主共用普通 ReAct 循环，研究包继续负责网页回执、逐字引文、部分发现与商户价格冲突判定。历史证据保留可查，缺少原授权的历史任务停下来等待核对。[注册声明](../../../runtime/crates/jeeves-research-pack/public-research.json) · [运行存储](../../../runtime/crates/jeeves-state/src/research.rs) · [引文核验](../../../runtime/crates/jeeves-research-pack/src/verification.rs)

真实验收使用 DeepSeek Flash，限定直读 Google Public DNS 的两个 HTTPS 地址，在 `8.8.8.8/resolve` 分别查询 `example.org` 和 `example.net` 的 NS 记录。工作台由主聊天的 `interaction/start` 交办。两个进程都在保存第一页后被强制终止。新版规则要求引用字母序最后一个主机名，重启后的两个原 Run 均按旧版规则从各自实读的 Answer 数组中选择第一个，逐字引用了 `katelyn.ns.cloudflare.com.` 和 `betty.ns.cloudflare.com.`。每个成功运行各有两次新读取、两份请求地址与实际地址相符的完整回执、一份最终报告。再次重启仍为同一 Run、同一 Turn 和一条交付。若在第一页后撤回旧版，两个宿主连续两次重启均保留原 Run，后续模型请求、网页读取和交付均为零。

| 真实模型场景 | 工作台成功 API 请求 | 独立程序成功 API 请求 |
| --- | ---: | ---: |
| 升级并保留旧版 | 5 | 5 |
| 撤回旧版 | 1 | 2 |

`just smoke-public-research` 在每个宿主通过 11 种受控进程故障场景，覆盖保留、撤回和篡改版本，绑定缺失、授权被改或丢失，网页快照损坏，伪造或过长引文，禁止重定向，以及读齐两页后在交付前撤回版本。受控网页服务统计实际 GET，并检查越权尝试未触达目标。真实模型版本直接读取公共解析服务。本轮验收范围为单机工作台协议和独立进程。[可复跑的故障与真实模型测试](../../../scripts/smoke-public-research.py)

## 41. 双宿主接入授权命令验收端口

此前 `ExecRunner` 与 `exec_policy` 仅存在于工作台宿主，独立 Engine 遇 `Acceptance::CommandSucceeds` 会直接跳过。现在两端共用 `jeeves-react-runtime` 中的命令验收执行器与策略构造器；`jeeves-engine-local` 规范化任务工作目录路径，并通过同一套 `ToolRegistry::admit_call` 授权门与沙箱 `execute_process` 装配 `run_command` 和 `CommandRunner`。[共享命令验收器](../../../runtime/crates/jeeves-react-runtime/src/command_check.rs) · [独立宿主装配](../../../runtime/crates/jeeves-engine-local/src/general/execution.rs) · [工作台封装](../../../runtime/crates/jeeves-app-server/src/command_check.rs)

`just smoke-command-checks` 在 `standalone` 和 `workbench` 两个宿主各验证四种受控场景：`exec_off`（关闭执行时返回 `Skipped("exec off")`，命令零执行）、`denied`（主人拒绝 `run_command` 授权，命令零执行）、`revoked`（工作台审批等待期间或独立宿主重启前将会话切为 `readOnly`，命令零执行），以及 `recover_and_pass`（第 1 轮退出码为 1，第 2 轮前强杀进程并在原 `Run` 恢复后退出码 0，写入 `checks/check-*.log` 并生成唯一 `done` 回执）。[命令验收故障测试](../../../scripts/smoke-command-checks.py)

## 42. 按 Run 保留产物、回执与跨布局续办读回

此前 `task_artifacts` 仅按 `(task_id, path)` 去重且 `task/artifacts` 只返回最新一次交付回执，同一任务续办后会覆盖旧 Run 的输出。迁移 `0046` 新增按 `(run_id, path)` 索引的 `task_run_artifacts` 表，`task/runs` 在 `RunView` 上附带对应 `delivery` 回执，`task/artifacts` 支持可选 `runId`（`TaskArtifactsParams`）按单次 Run 读回其产物快照与回执，避免与后续 Run 的工作区状态混淆；共享任务中心和 `TaskDelivery.vue` 在多 Run 时提供轮次切换按钮。[数据库迁移](../../../runtime/crates/jeeves-state/migrations/0046_run_artifacts.sql) · [任务 RPC](../../../runtime/crates/jeeves-app-server/src/task/mod.rs) · [任务交付视图](../../../web/src/TaskDelivery.vue)

Rust 单元测试 `task_runs_and_artifacts_preserve_per_run_deliveries_and_files` 与 TS `useTasks` 测试均已验证按 Run 读写回执与产物。`smoke-interaction.py --browser chrome` 通过真实 Go 网关在桌面（1280px）和手机（390px）布局下完成同一任务的 3 次 Run（含手机端转主聊天续办、手机端审批），并在 `TaskDelivery.vue` 中逐次切换 `第 1 次执行`、`第 2 次执行`、`第 3 次执行`，核对各自回执与 `report.txt` 快照。配对 Mac 实机的 `L8` 跨设备验收、真实 K8s `IdleSnapshot`/`PrepareDrain` 缩容到零、F01–F08 三次重复细账、双真实模型 L1–L8 对照及 Phase 4 生产数据切换仍待各自环境放行。[跨布局浏览器验收](../../../scripts/smoke-task-receipt.mjs) · [主交互冒烟测试](../../../scripts/smoke-interaction.py)
