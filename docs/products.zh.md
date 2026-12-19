# 如何选择 Jeeves Agent

[English](products.md) · **简体中文** · [文档总览](README.zh.md) · [架构](architecture.zh.md) · [评测](evaluation.zh.md)

修复一段代码、记住一项交办、完成一次设备交接，判断“做完了”的依据各不相同。先想清楚你要检查什么结果，再选入口。

| 我想做什么 | 选择 | 当前可用入口 | 怎样核实结果 |
|---|---|---|---|
| 修改仓库、检查文件、运行测试 | [General](../agents/general/) | 交互式终端、非交互式 CLI、编辑器 ACP、本地 Web 和 Electron 桌面端 | 查看文件差异、命令结果和独立验证 |
| 记住交办，到时再跟进 | [Personal](../agents/personal/) | 单用户本地 CLI 和 Rust 库 | 检查交办版本、下次唤醒时间与本地收件箱回执 |
| 研究现场情况变化时如何交接 | [Robot-use](../agents/robot/) | 仅提供 Rust 库和设备模拟器 | 核对设备报告和回执是否对应原操作 |

需要模型时，三者都使用同一个[内核](architecture.zh.md)。Personal 可以单独处理提醒，无需调用模型。只有 General 向模型开放本地工作区的 Shell。Robot-use 没有硬件操作入口。

下文的测试命令均在仓库根目录运行，使用本地测试数据，无需厂商凭据。首次构建可能需要下载 Rust 依赖。

## General · 在真实工作区审阅成果

试着交办“修复导出错误，运行失败的测试，告诉我改了什么”。检查结果时，先看哪些文件改变了、哪些测试覆盖了这一版代码，以及哪些检查没有执行。缺少依赖时，可以先审阅补丁，测试结论留待后续验证。

1. 从可信的工作副本开始，选择连接和模型。修改新会话的默认连接时，既有会话保留自己的配置。
2. 查看流式回复和命令输出。模型只看到 `bash` 一个动作，一次可以请求多条命令，General 会按顺序执行。
3. 在 Web 或桌面端工作台审阅改动，也可以在同一目录用 Git 检查。若有可用的 Git 快照，可以单独回退对话、文件，或同时回退两者。还原前先检查回合结束后有没有新改动。
4. 使用同一本地数据目录，接续已保存的会话。若 General 提示命令中断，先核对命令记录和当前文件。直接重跑可能会把相同的修改执行两遍。

**原生模式按本机用户权限执行命令，无需逐条审批。** 所选目录是命令启动的位置。macOS 另支持在新会话中选择隔离 Shell。处理不可信输入时请隔离整个进程。安装、信任、快照和检查方式见[本地运行](local-execution.zh.md)。

可以先运行 [CLI 与 Web 集成测试](../clients/cli/tests/general.rs)。本地模拟模型让 General 创建 `made.txt`。测试会检查文件内容、接续会话，并通过本机回环地址验证 Web API 的身份校验。

```sh
cargo test --locked -p agent-cli --test general general_headless_tools_sessions_and_web
```

## Personal · 让交办跨时间延续

[本地 CLI](../clients/cli/src/personal.rs) 使用固定所有者 `local-owner`，账号存放在你指定的文件中，请使用私有目录。调用方以 UTC 分钟数推进时间，通过 `tick` 处理到期事项。本地回执只证明消息已写入该账号的收件箱。外部推送、后台自动唤醒和多用户身份验证需要另行接入。

### 体验一次提醒改期

创建一个临时账号，把提醒安排在第 6 分钟，再在第 4 分钟把它改到第 8 分钟。示例使用 Cargo 默认的构建路径。

```sh
cargo build --locked -p agent-cli --bin agent-personal
account="$(mktemp -d)/account.json"
./target/debug/agent-personal init "$account"
./target/debug/agent-personal remind "$account" returns "Check the return" note 6 3
./target/debug/agent-personal reschedule "$account" returns 1 8 4
./target/debug/agent-personal next "$account"
./target/debug/agent-personal tick "$account" 8
```

`next` 输出 `8`。连续执行两次最后一条命令，再查看 `inbox`，应当只有一条回执，对应交办的第 2 版。`query` 可以查看账号状态，`revoke` 可以停止某项交办的后续安排。[CLI 测试](../clients/cli/tests/personal.rs)也覆盖了偏好的版本变动和遗忘。

### 分清偏好、长期职责与只读咨询

- [偏好](../agents/personal/src/memory.rs)记录内容、来源和版本。读取共享偏好时需要核对接收方、版本和有效期。更正或遗忘偏好后，旧授权不能再取回之前的内容。已另行确认的交办仍会保留。
- [每周计划](../agents/personal/src/schedule.rs)通过 Rust 库使用。`Pinned` 保留已批准的技能版本。`Live` 在已批准的权限范围内跟随更新。如果新版需要更多权限，交办进入 `NeedsApproval`，等待重新批准。
- [只读咨询](../agents/personal/src/conversation.rs)只在主动请求时使用模型。`ask` 默认仅附带问题。要提供交办或偏好，需要指定准确的版本。CLI 会请你核对即将发出的付费请求。模型没有可调用的动作，无法直接确认事件、发送消息或改写账号。

## Robot-use · 核实模拟交接

[设备宿主](../hosts/device/src/lib.rs)分别返回模型执行结果和独立判定的任务进展。[模拟器](../environments/physical/src/)只提供 `act` 一个动作，用于观察、提交、取消和查询结果。即使模型已经给出最终回复，现场操作仍可能没有结论。

| 设备观察结果 | 下一步 |
|---|---|
| 观察过期、包裹已经移动，或接收人身份存疑 | 重新观察或等待接收人确认后再提交 |
| 设备已确认收到取消请求 | 继续等待实际停止的证据，包括停止时间和包裹是否仍在暂存区 |
| 提交后断开连接 | 保留最后观察时间，重连后按原操作编号查询 |
| 设备报告成功 | 核对回执时间、来源、设备、请求方、目标版本、操作、包裹和目的地 |

```sh
cargo test --locked -p agent-robot --test receipt
cargo test --locked -p agent-physical --test lockout
```

[回执测试](../agents/robot/tests/receipt.rs)会拒绝信息不符的回执和不完整的停止记录。[硬件锁定测试](../environments/physical/tests/lockout.rs)验证即使评审记录齐全，硬件仍保持禁用。

## 设计案例 · 三个 Agent 怎样处理同一笔退件

> 跟进我的退件，快递员取走包裹后通知我。

这是给贡献者的设计案例。仓库已经提供[带版本的委托协议](../protocol/src/delegation.rs)和[授权检查](../runtime/src/delegation.rs)。真实承运方接入、实物交接和端到端通知仍待验证。

**Personal 负责跟进。** 它需要记录所有者、目标版本、下次检查时间和仍需用户决定的事项。若更改通知接收人，应重新确认授权。若用户还想每周检查所有退件，就另立一项长期职责。

**General 负责整理依据。** 如果获准读取指定版本的退货说明和两张运单，它应核对订单号、标明截止日期的出处，并指出运单之间的冲突。核对单被修改后，需要重新验证。设备只需知道包裹、获准的目的地和交接范围。

**Robot-use 报告操作结果。** 假设设备接收了 `R-17`，重启后应先查询 `R-17`。重新提交可能造成重复交接。若操作被接收后撤回授权，需要分别跟踪取消请求和现场实际结果。

| 发生了什么 | 用户应该得到的说明 |
|---|---|
| 设备记录与承运方凭证一致 | “快递员已收件。退款尚未确认。” |
| 凭证对应另一张运单 | “两份记录不一致，需要核对是否已收件。” |
| 交接已核实，但通知结果丢失 | “交接已确认，正在核对通知状态。” 再次发送前先查询原发送记录 |

仿真回执只能证明模拟环境中的交接。当前公开结论的依据见[评测说明](evaluation.zh.md)。
