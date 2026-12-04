# Jeeves 架构验收记录

[English](architecture-acceptance.md) | 简体中文

## 基线与复现

2026-12-04 在 macOS 上验收。起点为 `codex/jeeves-core-architecture` 的 `9fd564dc2a7cfdc614c14c2bcee8ab98c2828e4e`。用锁定的依赖分别构建 CLI 与独立对账程序。基线二进制 SHA-256 如下。

| 程序 | 基线 SHA-256 |
|---|---|
| jeeves | a753a3c242eb484fcf3b64eae9783c0c5b23b982244f0fc716086c00c88850a0 |
| jeeves-reconciliation-agent | ed168f69cc04b9e006c695cbc2086efeaa973731a6226df36a6b93acdca03092 |

从提交归档重建 M0 源码清单的命令为 `python3 scripts/architecture_baseline.py 9fd564d`。清单有 35 个 crate、189 条依赖、106 个表名、107 个环境变量名、6 个宿主入口和 28 份评测输入。表名和变量名统计含测试夹具。改造前确定性评测 72/72、回放 5/5，对账在不同进程里提交、审批、执行、重开均成功。测试在临时目录完成。

## 里程碑与实现

| 阶段 | 实际入口与验收 |
|---|---|
| M0 | CI 按锁定 Cargo 元数据检查生产、构建和测试边，六个违规用例覆盖 Core 逆向引用、执行模式互引、包间引用及独立产品引用个人宿主，另有两个合法对照。 |
| M1 | 从 Harness 抽出 Context 和 Planner，提供者层负责路由、重试和计量。记忆与个人日程从通用工具移到各自所属模块，由宿主注册。权限决策分允许、拒绝、需审批，写入当前 scope 的审计表。各 scope 使用自身状态库并约束执行所有者，独立收件箱提交接收证据。 |
| M2 | 工作台对话和独立对账通过同一 Runtime 类型执行，前者注入完整 Turn，后者绑定 Profile、包、执行模式与验证器。原事项追问由个人入口测试覆盖。独立进程可单独构建并运行。RPC 帧和 stdio 传输归 Runtime，个人方法和后台服务由宿主装配。 |
| M3 | 个人默认 Autonomous；可选 Planner 至多保存两版计划。Workflow 实现动作、批准、等待、分支和终态；Hybrid 的 agent 节点调用 Harness，限制工具、时间、token 和调用次数。个人文档、邮件与飞书根据 Profile 选择 Hybrid 图。调度端固定内容与目的地，执行前提交检查点，从接收端取得证据后确认。审批拒绝或过期、预算用尽、按时点或事件唤醒、重复恢复均有用例。 |

## M0–M3 验收用例

| 对账输入 | Workflow 模型请求 | Hybrid 模型请求 | Autonomous 模型请求 | 每个用例的接收端写入 |
|---|---:|---:|---:|---:|
| A = 100，两份一致 | 0 | 0 | 0 | 1 |
| A = 100 和 101 | 0 | 1 | 1 | 1 |

六个用例均在每次推进后退出进程，重启后从同一运行继续。在批准前检查目标文件尚未生成，终态再次启动后核对文件内容、inode 和修改时间。表中请求数来自运行账本。另用单独的真实模型请求验证差异分支。

```sh
just check
just smoke-recovery
just smoke-web
cargo build --locked -p jeeves-cli -p jeeves-reconciliation-agent
python3 examples/reconciliation-agent/tests/restart.py target/debug/jeeves-reconciliation-agent
JEEVES_TEST_MODEL_HOME="$profile_home" cargo test --locked -p jeeves-reconciliation-agent live_hybrid_investigation_uses_one_model_request_and_one_local_receiver -- --ignored --nocapture
```

`profile_home` 指向获准的模型配置。真实模型用例在独立临时目录保存运行与对账产物。邮件使用本地 SMTP/IMAP，飞书使用本地 HTTP 服务。下文另列 M4–M7 的部署和设备证据。

`just check` 退出码为 0。确定性评测 72/72，回放 5/5；Rust workspace 汇总通过 1560，失败 0，按配置跳过 9。Go race、TypeScript、协议生成物、依赖边界和 Clippy 警告检查均通过。

最终锁定构建的 SHA-256 为 `fbc20a839445c1a01ef244be01ea6729a6e6f2f0680159e9c1c08ff02b0a33c4`（个人 CLI）和 `952133c6fa9dc33f7552f2b6b7a6c81e215338cf84cf8a680aa5468bf6e536d0`（独立对账）。真实模型选用已配置的 DeepSeek `ds-flash`。最终用例通过，1 次请求、80 个输入 token、164 个输出 token、3 个操作、1 份本地可核验报告，用例耗时 2.02 秒。

恢复烟测通过 9 个场景，含副作用落地后的中断、内存记录、周期职责及 coding 工作区的失败、取消与崩溃。Web 烟测通过本地网关、私有 Runtime、设备配对协议、工具发现、审批和会话交互。

## 工程取舍

- TOML 声明 Profile、能力包及效果到图的绑定；JSON 声明图。批准前固定运行版本，使恢复能够发现配置或审批内容变化。
- Scope 内保留一份 Runtime 状态库，独立收件箱持有自己的接收事实。崩溃发生在接收后、Runtime 落账前时，恢复按原操作查证。确认缺失的邮件或飞书消息保留待核对状态。
- 移除了绕过 Runtime 直接向飞书 POST 的终端发送快捷方式。配置、登录和状态仍可通过 CLI 管理；发送走会话审批，普通对话和任务均保留接收端证据。
- 物理目录按职责切换逐批迁移。完整 Profile、四包、跨产品打包、托管与设备验收分别落在 M4–M7。

## M4–M7 验收

验收基于 `62fb6c5` 之上的工作树。两个程序均用 `cargo build --locked -p jeeves-cli -p jeeves-reconciliation-agent` 构建。运行数据与模型凭据分开，测试使用临时 home。

| 验收对象 | 观察结果 |
|---|---|
| M4 Profile | 同一个 Runtime 可按个人和独立 Profile 启动。权限上限约束已保存配置，能力、人格、权限、图和验证器均参与运行绑定。独立进程在准入后更改 Profile，下一步在写接收端前失败。 |
| M5 能力 | 四个实现包通过 Core 的 Capability 接口注册。对账三种模式、两组输入逐步重启，六条路径均只写入一次。浏览器覆盖双任务撤权与重启，macOS 窗口测试覆盖观察、滚动、切换和过期操作拒绝。邮件与飞书验证使用受控接收端。 |
| M6 产品 | 两个账户通过真实 Go 网关访问独立 Rust Runtime。两次本 scope 配置读取均正确，两次跨账户请求均返回 403。此测试使用临时路由服务。iPhone 17 Pro 模拟器的 WKWebView 经网关显示 4 条任务回执和 4 个追问入口，其中 2 条有明确审批决定。 |
| M7 门禁 | 73 个确定性用例、5 个回放、9 个恢复场景；架构门禁执行单一 SQLite 初始结构并核查 92 张逻辑表及包归属。真实模型 `ds-flash` 的独立对账差异任务发出 1 次请求，使用 80 个输入和 232 个输出 token，记录 3 个操作，产生 1 份本地交付。 |

可用 `just smoke-gateway` 重现双账户测试，`just smoke-mac-window` 与 `just smoke-browser` 重现执行器测试。已有镜像的独立测试集群可运行 `python3 scripts/smoke-hosted-scopes.py --kubeconfig FILE --image IMAGE`，创建专用 namespace、检查两租户及替换 Pod 后的状态，然后清理。

完整 `just check` 退出码为 0。Rust 工作区 1565 项通过、9 项忽略，TypeScript 77 项通过、5 项跳过。ARM64 Linux 镜像 `jeeves:m7-release` 的配置摘要为 `sha256:c740759ca9c4db45937a005e6b4c9b84fc71a2854023539ba9a33199a7765548`。默认 UID 1000 从空卷启动，通过健康检查和带凭据的配置读取。K3s v1.34.3+k3s1 中，控制面创建了两个租户的 Secret、PVC、Deployment 和 Service；两个租户均拒绝对方的凭据。删除其中一个 Pod 后，两份配置标记均从各自原卷读回。

macOS Tauri 安装包内含 Runtime 和原生窗口执行器。用临时 home 启动的实际应用打开了 Go 网关，macOS 辅助功能树可读到页面控件。桌面 RPC 烟测通过流式回复、审批、只读模式、中断与重启。安装包尚未做 Apple 公证。

物理 iPhone、真实 SMTP/飞书收件人及生产云的网络策略、计量和高可用接管需要在对应环境验收。
