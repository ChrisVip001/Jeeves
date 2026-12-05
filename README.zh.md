[English](README.md) | 简体中文

# Jeeves — 你的超级个人助理

[![CI](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml/badge.svg)](https://github.com/ChrisVip001/Jeeves/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/github/license/ChrisVip001/Jeeves)](LICENSE)
[![Release](https://img.shields.io/github/v/release/ChrisVip001/Jeeves)](https://github.com/ChrisVip001/Jeeves/releases/latest)

像平常说话一样，把想办的事告诉 Jeeves。它可以回答问题、查价比较、改进程序，也能接手持续多天的复杂工作。你可以先说清情况，Jeeves 会提炼要达成的结果，再把带出处的比较、文件、经过测试的代码或已获授权操作的回执交回对话。[从对话到交付](docs/design/main-entry.zh.md)

云端用户经统一网关登录。新工作区启动期间可以先写下要交办的事。若工作台与 Runtime 协议版本不同，草稿会保留，修复版本后可重试。Rust Runtime 按租户隔离任务与数据。源码可通过 `just local-up` 在本机浏览器使用。[架构](docs/architecture.zh.md) · [统一网关](products/agent-server/gateway/README.zh.md) · [云端部署](products/agent-server/control-plane/README.zh.md)

在对话中选工作目录、交办或续办事项并处理审批。即使未配置模型，也能答复待处理的审批。重启后，可以在主聊天或工作台审批卡上答复同一份待审文档。发送结果无法确认时，事项会保留操作记录，供你向收件方核对。事项回执列出本次执行中获准和被拒绝的操作。账号、设备和连接管理可从菜单打开。[工作台指南](docs/design/main-entry.zh.md)

可以按公钥配对设备、撤销设备授权，见[设备协议](docs/protocol.zh.md#设备配对与撤销)。驾驶舱的[全局急停](docs/protocol.zh.md#全局急停)可冻结受管任务浏览器，重启后仍然生效。可从手机或桌面接管任务浏览器，并[将下载保存为该任务的产物](docs/protocol.zh.md#远程浏览器操作与下载)。

Mac 源码版可以[在已登录的 Chrome 中打开任务标签页](docs/configuration.zh.md#可选任务浏览器)。

配对后的 iPhone 可通过[任务审批通知](docs/protocol.zh.md#任务审批通知)打开原任务，核对操作范围并决定是否允许。

在 Mac 上，可为一个任务[选择一个窗口](docs/protocol.zh.md#macos-单窗口操作)，点击按钮、填写字段、滚动列表，或预览截图并决定是否发送给屏幕模型。

在记忆中心打开某一轮，可查看完整工具调用及结果，包括后续模型请求用版本摘要表示的写入正文。[记忆中心](docs/internals/05-memory.zh.md#510-记忆中心)

设置的「配置清单」显示 Runtime 当前的工具开关。技能定时计划和常驻职责的使用方式见[使用指南](docs/guide.zh.md)。

![Jeeves macOS 应用中的 Cowork 工作台](docs/assets/mac-cowork.png)

编码任务可在独立 Git 工作目录中运行已获授权的命令行工具。父任务可以合入已完成子任务的检查点，并运行自己的最终测试。[编码任务协议](docs/protocol.zh.md)

本地可通过 `jeeves engine` 交办文档处理或原文复制，核对拟交付的全文，再凭接收端回执读取成品。只部署确定性复制时，可选最小构建。[独立文档执行](docs/operations.zh.md#独立文档执行) 工作台也可上传一份文本并从主聊天交办 Markdown 或 JSON 文档。在「工作」中审阅全文、允许一次，再查看或下载已验收的文件。[工作台文档交付](docs/operations.zh.md#工作台文档交付) 定时文件任务能从已保存的正文恢复，并在本地收件目录核对回执。

可以从主聊天交办通用工具任务，在工作台核对发送参数并批准。独立 Engine 使用相同的任务流程。收件端回执丢失时，任务会等你核对收件箱；已确认的发送结果会进入最终回执。给任务指定文件验收条件后，检查失败会回到原运行补做，通过后只生成一份最终回执。目标验收无法读取会话记录，或原委托和本轮答复超出裁判可审阅的长度时，任务会停下来供你核对。人工暂停期间，匹配的输入会保存；继续后，原运行使用这份输入完成任务。进行中的任务可接收修订，重启后原运行仍遵守限定的证据读取范围。连接器升级后若无法核实原授权，任务会暂停等你核对。研究任务可选用已注册的专业能力包；升级后，在途任务继续按交办时的规则和来源取证。[独立通用工具任务](docs/operations.zh.md#独立通用工具任务)

「我的工作」按期保存研究周报。模型依据已核验的摘录写成草稿，你可以审阅全文再批准发往飞书。主聊天的定时文字提醒可在「我的工作」中查看消息回执。飞书提醒逐次审批。仅登记目的的排程会保留到期记录，供人查看。通过 `jeeves schedule history` 可查询 cron 和签名事件的触发结果及跳过原因。[周期委托](docs/operations.zh.md#周期委托升级)

事项重启后沿用本次运行原先选定的模型档案。

需要审核的文档交付会先冻结待批正文，审批后交付，最后回读收件箱并核验内容。[执行与恢复](docs/architecture.zh.md)

## 安装

从仓库根目录运行 `just build`、`just check` 和 `just release-package`。参见[仓库布局](docs/architecture.zh.md#模块职责)。

**托管版**使用服务公开的 HTTPS 地址注册或登录。浏览器和 iOS PWA 共用一个账号与任务工作台。Mac 客户端用同一账号配对，在任务需要时授权操作所选窗口。[云端部署](products/agent-server/control-plane/README.zh.md)

**单机自托管**可在仓库根目录运行 `just local-up`。首次在浏览器创建所有者账号，再连接模型。开发版 Mac App 和浏览器共用 `8743` 的 Go 网关。Runtime 的内部端口由系统分配。

```bash
just local-up          # 启动 Go 网关和私网 Runtime，并打开浏览器
just desktop-build     # 可选，打包 Mac 开发版
just desktop-open      # 已运行时回到原窗口
```

桌面应用提示连接失败时，可查看[本地网关恢复步骤](docs/operations.zh.md#mac-桌面应用)。

在主对话里发截图提问、比较带出处的价格，或预览并批准本次操作。比完价可以接着请 Jeeves 盯住其中一款，在手机上修改提醒阈值。从「工作」下载交付文件、查看验收结果、逐行审阅或继续任务。[上手指南](docs/guide.zh.md) · [Mac 桌面应用](docs/operations.zh.md#mac-桌面应用)

## Jeeves 能做什么

用你自己的话告诉 Jeeves 需要什么——哪怕请求还不清楚。它会把模糊的目标整理明确，再在对话里交付结果。交办的工作可以覆盖信息检索（互联网、内网和本地来源）、文档（幻灯片、表格、Markdown）、音视频内容、编写或改进程序、比价，以及通过已配置渠道下单。[对话如何变成工作](docs/design/main-entry.zh.md)

- **接续中断的任务**。即使在首次模型路由时重启，也会保留原始委托。如果上次模型请求的用量未知，Jeeves 会请你确认是否继续。[任务执行准入](docs/internals/06-app-server.zh.md#任务执行准入)
- **对话**：可通过终端、网页驾驶舱或聊天网关使用。[飞书对话和审批卡](docs/guide.zh.md#飞书--lark)
- **研究公开来源**时可限定允许读取的页面。长期研究恢复后沿用交办规则，报告中的引文可逐条核对。[公开研究](docs/guide.zh.md#13-公开研究) · [网页提取与公网 DNS](docs/configuration.zh.md#搜索与评测)
- **使用飞书业务能力**：官方 CLI 配合 `feishu-cli` 技能（`just install-feishu-cli`），复用现有命令执行权限和审批
- **记忆**：语义事实（FTS5、支持中文）、带日期的情景、过程 Skills，完整回合按用户消息在本地检索（[docs/architecture.zh.md](docs/architecture.zh.md)）
- **把记忆摊开给你看**：驾驶舱的记忆中心能翻账本、记忆库和上下文占用；`/compact [重点]` 可随时压缩（[docs/operations.zh.md](docs/operations.zh.md)）
- **行动**：26 个内置工具（15 个默认常驻，11 个在开关后面）外加 MCP 服务器（[docs/configuration.zh.md](docs/configuration.zh.md)）
- **接上日历和邮件**：CalDAV/ICS 只读；IMAP 用 `BODY.PEEK` 读信；SMTP 默认只写草稿，每个真实收件人与内容组合都要单独作用域授权并写回执，手机可查看 Mac Cowork 同一任务会话，并在主聊天答复带版本的发送审批。飞书入站事件先落盘再确认。主聊天可将排队中的任务邮件改为可恢复的草稿，普通聊天和任务发件的最终 SMTP 回执丢失均须核对（[docs/configuration.zh.md](docs/configuration.zh.md#日历与邮件)）
- **早上先看一份提议**：可开启 [08:00 晨报](docs/operations.zh.md#晨报cron-友好)，查看当日日程、未读邮件和回复草稿，以及未完成的任务。
- **在聊天里审阅周期委托**后再启用。筛选并汇总多个来源的记录时，可核对时间范围、筛选条件和输出字段，并在「工作」查看运行记录。[周期委托](docs/design/main-entry.zh.md#6-周期委托)
- **减少多余调用**：每次工具返回后，助手核对还有哪些要求待完成。见[回合执行](docs/internals/03-model-and-loop.zh.md)和[工具可见性策略](docs/configuration.zh.md)，了解提示缓存和工具发现的工作方式。
- **长本事，但你说了算**：技能、MCP 连接器和记忆在设置里，定时任务在**工作 → 长期**，[连接管理](docs/guide.zh.md#连接状态)显示需要你处理的连接，可配置本地邮件/日历及发起支持的 OAuth 授权。可浏览精选目录、接入自定义 MCP 并逐工具启停。常驻运行时自动续期已绑定的 MCP OAuth 登录。MCP 工具的权限可以在[连接器清单](docs/configuration.zh.md#连接器清单)中配置。自己的可以加可以删，内置项只读。
- **把自己的检查挂进回合**：`<home>/hooks.json` 里的命令或 HTTP 端点会在每次工具调用前后、收到新消息时以及模型想要结束时运行，可以拦截、改写工具输入或追加上下文，但不能放权。（[docs/configuration.zh.md](docs/configuration.zh.md#生命周期-hookshomehooksjson)）
- **核验交付文件。** 指定输出文件和行格式后，Jeeves 可以核对实际文件，并针对缺项修复一次。[文件交付验收](docs/internals/03-model-and-loop.zh.md#314-退出与收尾)
- **按项目规矩干活**：从工作目录往上找 `AGENTS.md` / `AGENTS.override.md` / `CLAUDE.md`，拼进每轮尾巴（[docs/internals/06-app-server.zh.md](docs/internals/06-app-server.zh.md)）
- **在原事项里接着做**：Jeeves 在原事项里持续执行，按目标与验收条件交付。新事项可以等前置事项通过验收后再启动。[长任务如何协作](docs/design/main-entry.zh.md#长任务如何协作)
- **被检验**：确定性 eval 与回放 eval 把守每次发布；judge 给回答质量打分（[docs/internals/08-quality.zh.md](docs/internals/08-quality.zh.md)）

### 内置工具

| 工具 | 用途 |
|---|---|
| `memory` | `action` = save / forget / search / list / update / delete / delete_episode / create_skill |
| `send_message` | 消息草稿进 outbox，从不真的发送 |
| `search_web` | 优先 Parallel MCP，有上限地内置兜底；保留来源与相关段落 |
| `read_page` | 直接读取当前目录中的记忆页面或所选技能的完整步骤 |
| `read_file` | 按页读取或重读文件正文，附行号 |
| `glob` | 列目录，或按文件名模式找文件；默认开 |
| `grep` | 搜文件内容，返回 `path:line: 文本`；默认开 |
| `find_symbol` / `repo_map` | 有界 FTS5 代码声明导航；默认开（[详情](docs/internals/04-tools.zh.md#文件读查找写补丁)） |
| `fetch_url` | 抓取网页：优先 Parallel MCP 提取，本地 HTTP 兜底并校验公开目标 |
| `job` | 本会话的后台作业持有工作区租约时仍可查看、等待、列出和停止（`action` = output / list / kill）；`runtime.exec_enabled=1` 才有 |
| `todo_write` | 维护一张每轮重新注入的待办清单 |
| `write_file` / `edit` | 写文本文件 / 一次唯一匹配替换（容忍行尾符、引号和行尾空格的差异）；`runtime.write_enabled=1` 才开，与命令工具共用工作区和临时文件的写入边界 |
| `apply_patch` | 按补丁跨文件修改，全中才落盘；与 `write_file` 同一范围与审批 |
| `run_command` | `runtime.exec_enabled=1` 时开放带沙箱、放行表和 `pipefail` 的 Bash 命令，可配置[前台时限](docs/configuration.zh.md)，也可作为[最终验证](docs/internals/04-tools.zh.md#run_command) |
| `delegate_task` | 把自成一体的活交给子代理；`runtime.delegate_enabled=1` 才开 |
| `browser_observe` / `browser_act` / `browser_batch` | 可选任务浏览器，单次确认、人工接管与有界多步动作；需要安装浏览器组件 |
| `computer_observe` / `computer_act` | 在人为此任务选定的桌面窗口里观察与操作（[Mac 窗口控制](docs/operations.zh.md#mac-桌面应用)） |
| `find_tools` | 按会话的[工具策略](docs/internals/04-tools.zh.md#延迟加载)发现已授权的工具 |
| `schedule_job` | 新建或覆盖一个定时任务：名字、五段 cron、一句话；默认开 |
| `list_schedules` | 列出已声明的任务及其 cron 与提示词；默认开 |
| `cancel_schedule` | 按名字删掉一个文件声明的任务；默认开 |

工具失败会以文本返回给模型，循环不会因此崩溃。

### 模型与密钥

Runtime 会按模型目录和上下文余量调整每次模型请求的输出额度。[内置默认模型](docs/configuration.zh.md#内置默认模型)

内置 12 家 LLM 厂商预适配（`jeeves-model`），含本地 Ollama。`<home>/models-catalog.json` 可补丁内置默认值或新增一家，`scripts/gen_catalog.py` 从 [models.dev](https://models.dev) 生成这些行（[docs/configuration.zh.md](docs/configuration.zh.md)）。终端里 `/model` 看已配好的套，`/model add ds deepseek deepseek-flash --env DEEPSEEK_API_KEY` 加一套，`/model use ds` 切过去，不用重启；Web 与桌面端偏好设置里有同样的模型菜单。每个模型 profile 显式指定凭据来源（[SECURITY.zh.md](SECURITY.zh.md)）。`JEEVES_OPS_HOST=0.0.0.0` 时启动强制要求 `JEEVES_OPS_TOKEN`（[docs/operations.zh.md](docs/operations.zh.md)）。

包含模型专属推理内容的工作会回到原模型端点续办。[备用模型与恢复](docs/configuration.zh.md#备用模型)

本地备份附带文件完整性清单。[备份与恢复](docs/operations.zh.md#数据与备份)

## 文档

| 文档 | 内容 |
|---|---|
| [docs/guide.zh.md](docs/guide.zh.md) | 上手指南：安装、向导、模型、权限、聊天网关、技能 |
| [docs/architecture.zh.md](docs/architecture.zh.md) | 原则、crate 依赖图、turn 数据流、设计决策 |
| [周期委托](docs/design/main-entry.zh.md#6-周期委托) | 聊天审阅、组合触发与动作、旧委托迁移 |
| [docs/protocol.zh.md](docs/protocol.zh.md) | JSON-RPC 方法、行标识、会话列表与详情响应、周期委托与投递审批、通知序列与错误码 |
| [docs/configuration.zh.md](docs/configuration.zh.md) | 运行设置、模型密钥轮换与故障恢复、全部 `JEEVES_*` 变量 |
| [docs/operations.zh.md](docs/operations.zh.md) | 运行手册：各种运行形态、备份、旧版数据库迁移演练、故障排查 |
| [docs/limitations.zh.md](docs/limitations.zh.md) | 已知边界，每条都指出下一步该打开哪个文件 |
| [docs/internals/](docs/internals/README.zh.md) | 实现原理教程，一层一章 |
| [CONTRIBUTING.zh.md](CONTRIBUTING.zh.md) | 贡献指南：工程纪律与提交规则 |
| [SECURITY.zh.md](SECURITY.zh.md) | 安全模型：凭证、能力边界、OAuth |

## 命名

| 用途 | 名字 |
|---|---|
| GitHub 仓库 | `ChrisVip001/Jeeves` |
| Rust CLI crate | `jeeves-cli` |
| Rust crate 前缀 | `jeeves-` |
| CLI 二进制 | `jeeves` |
| 助手人格 | Jeeves |
| 环境变量 | `JEEVES_*` |
| 状态目录 | `.jeeves/` |

[English](README.md) | 简体中文 · Code is MIT.
