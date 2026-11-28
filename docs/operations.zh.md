# 运行手册

[English](operations.md) | 简体中文

日常运行的每一种形态、推荐的环境变量与常见故障。

## 支持的平台

| 平台 | 状态 | 原因 |
|---|---|---|
| macOS（Apple Silicon / Intel） | ✅ 一等公民 | seatbelt 沙箱、钥匙串、`sh` hooks |
| Linux | ✅ 一等公民 | bubblewrap 沙箱、secret-service、`sh` hooks |
| Windows（原生） | ❌ 拒绝启动（exit 2） | 没有沙箱后端——按「无沙箱不执行」铁律 `run_command` 永远跑不了；hooks 要 `sh`；凭据库读不回密钥，只能落明文 `secrets.json` |
| Windows + WSL2 | ✅ 用 Linux 版即可 | 上面的一切都是真的 Linux 用户态 |

拒绝发生在 `jeeves` 二进制启动时（`cfg!(windows)`），原因直接打印——
「看起来健康但处处受限的半成品」不如一声清楚的不。CI 保留 Windows job
但只做 build + 单测（沙箱与 hooks 测试照旧跳过）；库在哪儿都能编译，
二进制只是不启动。

## 独立文档执行

本机账号可以在 `JEEVES_HOME` 中创建独立文档任务。下面把 UTF-8 库存表复制到本地收件箱的 `stockroom` 目的地。`start` 保存当时的源文档，`drive` 生成待审全文。核对收件箱、目的地和正文，用输出中的 `revision` 和 `approvalDigest` 替换 `REV`、`DIGEST`。最后一条命令从收件箱读回实际正文。

```sh
jeeves engine start inventory-01 copy inventory.txt stockroom
jeeves engine drive inventory-01
jeeves engine approve inventory-01 REV DIGEST
jeeves engine drive inventory-01
jeeves engine read inventory-01
```

若需要根据目标改写原文，第一条改用 `jeeves engine start inventory-01 react inventory.txt stockroom PROFILE '用一句话概括库存'`。`PROFILE` 是本机用户自有模型档案的 ID。模型通过工具读取源文档并提出结果，最多预留六次请求；模型线路在准入时固定。复制流程无需模型配置。两条路径接受最多 64 KiB 的 UTF-8 源文档，交付同样有 64 KiB 上限。直接构建独立命令用 `cargo build --locked -p jeeves-engine-local`，将示例中的 `jeeves engine` 替换为 `target/debug/jeeves-engine-local`。

仅部署确定性文档复制时，可用 `cargo build --locked -p jeeves-engine-local --no-default-features` 构建同一命令。两个构建可在同一 `JEEVES_HOME` 下接续复制任务，使用原审批和收件回执。最小构建允许查看模型任务和撤销待发送的许可；启动、批准或继续模型执行需要带默认功能的构建。

`status ID` 展示当前版本、操作、人工决定和按决策轮次记录的模型尝试。`deny ID REV DIGEST` 可在派发前拒绝或撤销许可。一次批准的有效期取自审批超时配置。若进程在接收端附近退出，重启后运行 `drive ID` 对账。已收件时直接结算，确认缺件后回到审批，证据冲突或接收端身份变化时保留待核对状态。模型请求中断会保留未知用量；操作人可用 `retry-model ID REV` 授权再次尝试，再运行 `drive ID`。

`engine/runs.sqlite` 保存执行检查点，`engine/inbox.sqlite` 保存接收端身份、交付正文与回执。两者都属于该本地账号。目的地是收件箱内的标签。回执证明指定正文已写入该处，实际人工阅读或外部渠道送达各需独立证据。

## 独立通用工具任务

本机账号可用自有模型档案执行通用 ReAct 任务。工作目录按任务隔离，文件写入受现有开关控制，外部工具来自该账号的 `mcp.json`。运行和操作记录在 `JEEVES_HOME/engine/general/state.db`。工作台使用自己的任务库和审批卡。在主聊天交办后打开工作台，核对工具参数并选择「允许一次」。中断后先查看收件端，再为停止的操作登记核对结果。确认未收到时需要重新审批，确认已收到后由原运行报告交付结果。运行 `just smoke-general-handoff` 可复验浏览器和重启流程。给测试进程设置 `DEEPSEEK_API_KEY` 后运行 `just smoke-general-handoff --live` 可用真实 DeepSeek 复验。测试使用独立账号和受控收件箱。

要限定证据来源，在工作台的 `task/create` 中传入 `evidenceReads`，或在独立命令的 `general start` 后附加 `--evidence-reads '{"register_approved":[{"page":"inventory"}]}'`。每项均需匹配已配置的只读工具及完整参数。空对象表示不允许工具读取。此模式可用工具记录或已确认回执进行机器验收。进行中可在工作台向任务发送修订，或执行 `jeeves engine general revise TASK RUN MESSAGE_ID "修订内容"`。从 `general status TASK` 读取 Run ID。重复同一修订可复用同一消息 ID。

本地 MCP 连接器用作限定证据来源时，在 `mcp.json` 对应服务中填写绝对路径 `command`、显式环境对象 `env`（空环境用 `{}`）和绝对路径 `evidence_entrypoint`。入口必须是命令本身或作为首个参数传入的脚本。若要允许此任务使用未来版本，创建任务前在 `evidence_releases` 中填写准确的 MCP 服务版本及对应入口文件的小写 SHA-256 摘要，升级时保留这项信任配置。连接路径、启动程序、只读工具契约、资源和获准参数均须匹配。文件度量覆盖入口和启动程序，连接器所用依赖及声明资源的实际含义由运营者核实。

证据授权无法核实时，任务进入 `needs_attention` 并记录原因。恢复原先可信的配置和程序、核对来源后，在工作台继续任务或执行 `jeeves engine general resume TASK`。原授权凭据缺失时，需要重新交办并指定授权范围。旧任务不会从新安装的连接器自动补领授权。

注册研究能力包时，将 JSON 声明放入 `$JEEVES_HOME/capability-packs/<id>.json`。ID 可使用英文字母、数字、下划线和连字符。文件通过 `active` 在 `releases` 中选择新交办使用的版本。每个版本声明供模型执行的 `rules`，以及按名称映射的 `sources`；每个来源指定已配置的只读 `tool` 和完整的 `arguments`。[纺织品展柜示例](../capability-packs/textile-light.json) 将展柜记录仪和藏品凭证映射到读取工具，照度阈值是示例馆藏规则。

工作台在 `task/create` 指定 `capabilityPack`，独立命令在 `general start` 指定 `--capability-pack ID`。用 `evidenceReads` 或 `--evidence-reads` 显式授权全部映射调用，多给的授权不进入能力包的工具视图。升级时安装新版声明并切换 `active`，保留仍准许旧任务使用的版本；删除对应版本即撤回。恢复时核对交办版本的摘要、规则、映射及来源凭据。交付前再核对原版本仍注册、原 Run 的每个映射调用都有成功读取结果。缺少读取记录或原版本无法核实时，任务停下来等待核对。

内置的 `public-research` 从交办者取得网页授权。需要定制时，把[随程序发布的注册文件](../runtime/crates/jeeves-research-pack/public-research.json)复制到能力包目录，保持 `sources` 为空。每个版本可用 `maxQuoteChars` 将引文长度上限设为 4 至 1000 个字符，默认 1000。新引文与恢复的引文均受此限制。长期任务保留原始问题、授权、工具身份和版本摘要。交付前适配器从完整读取回执重新生成报告，并对照保存的正文核对引文。缺少原授权的历史任务保留供查阅，继续取证需要重新交办。[研究指令](guide.zh.md#13-公开研究)

```sh
jeeves engine general start note-01 PROFILE '用已配置的投递工具向测试收件箱提交一条库存通知'
jeeves engine general drive note-01
jeeves engine general status note-01
```

`drive` 显示审批请求时，核对工具、目的地和参数，输入一行 `{"requestId":"显示的 ID","approved":true}`。拒绝时填 `false`。重复提交相同 ID 和交办内容会返回已有任务。若进程在工具调用途中退出，再次运行 `drive`。返回 `needs_attention` 且操作仍为 `intent` 时，先从收件端独立查证。确认已收件后执行下面的命令，再运行 `drive` 完成汇报。仅在能证实未执行时使用 `not_executed`，下一次发送需重新审批。无法查证时让任务保持暂停。

```sh
jeeves engine general reconcile note-01 OPERATION CHECKPOINT_DIGEST reconciled_success '收件端记录的消息 ID 和内容'
```

新建任务时可用 `--acceptance` 指定机器可验收的条件，也可用 `--goal-condition` 提供供模型评判的文字条件。例子中的 `/count` 必须是数字 37。可用轮数由 `goalMaxRounds` 指定，默认五轮。独立命令可验证工作区文件，命令类验收需要宿主提供获准的执行器。

```sh
jeeves engine general start inventory-01 PROFILE 'Copy the count from inventory-source.json into inventory.json' --acceptance '[{"kind":"jsonEquals","path":"inventory.json","pointer":"/count","expectedJson":"37"}]'
```

运行 `just smoke-general-rounds` 可复验两端的补做与恢复。设置 `DEEPSEEK_API_KEY` 后加 `--live` 可用真实模型复验，加 `--output 目录` 可保留 SQLite 回执和工作区产物。

用以下独立命令声明等待、保存带来源的输入并继续。每一行都启动一个新进程。工作台对应操作是声明等待、暂停、提交输入和继续。

```sh
jeeves-engine-local general start inventory my-profile "Report the reviewed count" --wait-input '{"source":"reviewer","eventKey":"inventory","description":"Reviewed count"}'
jeeves-engine-local general drive inventory
jeeves-engine-local general pause inventory
jeeves-engine-local general signal inventory reviewer inventory count-001 '{"count":37}'
jeeves-engine-local general resume inventory
jeeves-engine-local general rerun inventory follow-up-1
jeeves-engine-local general drive inventory
jeeves-engine-local general status inventory
```

相同来源和事件 ID 重放时，内容必须一致。继续时若输入尚未到达，原 Run 仍等待；输入到达后工作台自动检查，独立程序再次执行 `drive` 即可。已完成任务可用新的请求键重跑原交办，`runReceipts` 按 Run 列出回执。用 `just smoke-general-waits --output 目录` 保留重启和事务故障测试的数据库。

## 工作台文档交付

在主聊天选择自动工作区，上传一份 UTF-8 文本（`.txt` 或 `.md`，最多 64 KiB）。说明只使用这份材料，并指定一个 Markdown 或 JSON 输出文件。两种格式均支持文件存在和包含指定文字的验收条件。JSON 正文必须能解析，还可用 JSON 指针校验字段值与类型。确认草拟的完成条件会更新审批请求，审批时可同时核对该条件与文件全文。此路径使用已配置的自有模型和允许写文件的会话。在「工作」打开事项，核对文件名与完整正文后选择「允许一次」或「拒绝」。交付后可在同一事项预览并下载文件。需要额外材料、其他操作或指定项目目录的任务走相应的任务入口。

工作台在 `state.db` 中将交办、执行身份和首个 Engine 检查点一起提交。收件箱提交审批过的字节后，工作区文件通过内容核验，再产生任务完成记录和主聊天回执。收件前中断且接收端确认无记录时，工作台重新显示相同正文，需要重新审批。收件后中断则按已有回执恢复文件与完成记录。模型请求中断时，人工「继续」才授权再次请求。

## 终端对话

```bash
cargo build
JEEVES_PROVIDER=deepseek DEEPSEEK_API_KEY=… ./target/debug/jeeves
```

终端打开 Runtime 的主对话。`/memory [词]` 查记忆，
`/quit` 退出。中断：`Ctrl-C` 在终端里是退出进程——网页端才用
`turn/interrupt` 打断。

显式查询记忆或会话时，终端会报告存储错误。若一个记忆索引可用，终端仍会显示其结果。

## 网页驾驶舱

在部署提供的 HTTPS 地址注册或登录。有可用会话时，首页直接进入自己的工作台。在同一账号里使用主对话、查看「工作」和复验文件交付。首次启用工作区时可以提前写草稿。

### 放到一台服务器上（自托管）

按[云端部署手册](../control-plane/README.zh.md)安装 Go 网关、Go 控制面和 Rust Runtime。只在公网发布网关的 HTTPS 入口。

在一台电脑上从源码使用时，运行 `just local-up`。它会启动回环网关、创建独立的个人账号库和 Runtime 数据目录，并打开所有者设置页面。重启时使用原目录，浏览器继续访问命令打印的地址。[个人部署配置](../gateway/README.zh.md#个人部署)

## MCP 外挂

写 `<home>/mcp.json`（stdio 或 HTTP 服务器），工具自动并入工具表。
远程服务器用 `"oauth": true` 时先 `jeeves mcp login <名>`；token 过期自动
刷新，没有 refresh_token 时重跑 login。

驾驶舱的**设置 → MCP 连接器**是同一个文件的图形门：加 / 替换 / 删一个连接器，
传输与鉴权规则和服务端同一套（`url` 与 `command` 二选一；`auth_env` 是
变量名，不是密钥）。改动重启 Jeeves 后生效。要发整机共用的服务器，设
`JEEVES_MCP_CONFIG`——那些行在设置里带「内置」标签置灰，所有写操作
一律拒绝。

运维侧的已知边界（没有日志轮转等）见
[limitations.zh.md](limitations.zh.md)。

### 把 Jeeves 的记忆给别的 agent 用

反方向也有：`jeeves mcp serve` 让 Jeeves 自己成为一台 stdio 的 MCP 服务器，暴露
五个记忆工具（`memory_search`、`memory_remember`、`memory_forget`、
`memory_list`、`memory_episodes`），这台机器上的其他 agent 因此读写同一份
事实。**只暴露记忆**——不暴露任何「替别人动手」的能力。

```json
{"mcpServers": {"jeeves-memory": {
  "command": "jeeves",
  "args": ["mcp", "serve"],
  "env": {"JEEVES_HOME": "/Users/you/.jeeves"}
}}}
```

任何 MCP 客户端（Claude Code、codex……）配上这一段就与 Jeeves 共享长期记忆。
服务器用同一个 `open()` 开同一个 `state.db`（WAL + busy_timeout，多进程本来
就能共存）；别的 agent 写进来的事实标着 `source: mcp`，来源始终可查。

## 周期委托升级

只登记了目的的委托由共用时钟记录原定分钟，唤醒记录保留用户确认的目的。执行工具或交付内容需要已批准的动作。旧版摘要沿用已确认的来源、时区和主聊天收件位置。

定时文字提醒支持指定时间、启用后延时、固定间隔和 cron。向主聊天或私密草稿交付时，已启用的委托按每个到期时点授权一次操作，收件回执显示在该次报告中。主聊天恢复时核对消息 ID、会话、来源和正文；已登记的消息缺失或被编辑时，该次报告进入 **review**。相同时点被再次触发时复用同一记录；下一时点生成新回执。若重启时已暂停、修订或过期，只有此前已收件的提醒可以完成结算。

对读取资料或生成草稿的动作，工作器在交付前持久化完整正文与读取次数。此后恢复使用已保存的原文，即使来源已改变。动作中断且尚未保存结果时，本次执行转入待核对。

定时飞书文字提醒启用实际发送后，要在「我的工作」逐次确认账号、收件人和正文。下一时点会重新申请审批。若重启时还没有登记发送尝试，系统可以重新询问。尝试已登记后，恢复仅能凭已有消息 ID 读回。消息 ID、正文及群聊目标的会话 ID 吻合才确认交付。若发送应答丢失或读回失败，该次报告显示 **review**，原来仍有效的委托版本会暂停。请按报告中的正文、收件人及已知的消息 ID 核对飞书会话，再恢复之后的排期。本次记录保留在历史中，恢复排期也不会重发。

飞书研究周报从已保存的研究工作区逐项核对授权 URL、快照摘要、引文及采集时间，将核验通过的摘录和委托目标交给配置的模型。审批预览包含模型草稿和原文证据附录。即使证据文件在重启时已变化，仍会打开原来那份周报。若已登记模型请求但没有已保存的草稿，委托暂停；可先核对本期报告和模型用量，再恢复未来排期。每期最多请求一次模型，输出最多 2,048 个 token。既有委托未指定 token 预算时按 16,384 计算，较小的显式预算也会限制输入。

曾通过启动环境开启的晨报已迁入「我的工作」，可查看旧草稿。请在对话中确认新的来源、时间和接收位置。见[周期委托](design/main-entry.zh.md#6-周期委托)。

## 用脚本驱动它

没有要安装的客户端库：`jeeves app-server` 说的是 stdio 上的 JSON-RPC，一行一个
JSON 对象，任何语言几行就能驱动。

```python
import json, subprocess

proc = subprocess.Popen(["jeeves", "app-server"], stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE, text=True, bufsize=1)
proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "turn/start",
                             "params": {"message": "hi", "stream": True}}) + "\n")
proc.stdin.flush()
for line in proc.stdout:               # 通知与响应共用同一个流
    print(json.loads(line))
```

环境变量由调用方决定（子进程继承）；`JEEVES_BIN` 可以指向二进制。

## 打包

从仓库根目录运行 `docker build -t jeeves .` 构建 Rust Runtime 镜像。租户状态挂载到 `/home/jeeves/.jeeves`，Runtime 在私网上监听，提供 `/healthz` 和鉴权 API。镜像带有 `bubblewrap`、CA 证书和可选的飞书渠道适配器。构建 Go 网关和控制面镜像见[部署手册](../control-plane/README.zh.md#构建与安装)。

Ctrl-C 和 SIGTERM 会结束 SSE 并让正在执行的回合收尾。超过 25 秒仍未完成的工作可恢复。引擎子进程异常退出时 Runtime 也退出。`just smoke-lifecycle` 验证两个停止信号、重复数据目录和引擎崩溃边界。

### CLI 发布

在 `Cargo.toml` 更新 Rust workspace 版本，并添加 `.github/release-notes/v<版本>.md`。在发布提交上运行 `just check` 和 `just release-package`。可在分支上手动运行[发布流水线](../.github/workflows/release.yml)，构建并验证四个平台的 CLI 压缩包。推送对应的 `v<版本>` 标签后，流水线会发布 macOS 和 Linux 的 arm64、x86-64 CLI 压缩包与 `SHA256SUMS`。云端镜像和 Mac 应用分别按各自的构建说明打包。

## 保持常驻

`jeeves service` 会写一份守护单元，让 Runtime（`jeeves runtime`）在关掉所有客户端、重启电脑后仍然在跑。守护者是操作系统自己的，Jeeves 不再另造一个。

```bash
jeeves service print            # 只显示将要写入的单元
jeeves service install          # 写入单元，不启动任何东西
jeeves service install --start  # 写入并加载（立刻启动，之后每次登录自启）
jeeves service status           # 单元是否已安装、端口是否有响应
jeeves service uninstall        # 卸载并删除单元；JEEVES_HOME 里的状态不动
```

* macOS：`~/Library/LaunchAgents/ai.jeeves.runtime.plist`，失败后重启，间隔 10 秒。
* Linux：`~/.config/systemd/user/jeeves.service`（`Restart=on-failure`，5 秒）。想不登录也开机启动，运行一次 `loginctl enable-linger $USER`。
* Windows 没有模板（Runtime 在那里本来就起不来）。


单元固定安装时的 `JEEVES_HOME` 和 `JEEVES_PORT`，并把日志写到 `<home>/jeeves.log`。启动前，在数据目录创建仅所有者可读的 `runtime-token` 文件，填入与 Go 网关 `GW_RUNTIME_TOKEN` 一致的私网凭据。容器由 Kubernetes 管理。

## Mac 桌面应用

托管版 Mac 应用将电脑连接到云端账号。用安装服务的公网地址运行 `just desktop-device-build https://jeeves.example.com` 打包。打开应用，点击**连接**并在浏览器确认配对。任务需要操作电脑时，Jeeves 会在 Mac 上请求窗口访问权限。在账号的设备列表管理访问。通过浏览器或 iOS PWA 打开工作区，与助理对话并跟进事项。

下节命令适用于源码仓库中的 Runtime 开发应用。

开发版 Mac App 打开 Go 网关。`just local-up` 的默认地址是 `http://127.0.0.1:8743`，开发者也可以设置 `JEEVES_WEB_GATEWAY_URL`。`just desktop-build` 打包 Runtime，`just desktop-build-browser` 附加可选的任务浏览器运行时。

日常使用和共同测试时，运行 `just desktop-open`，或在 Finder 双击本仓库的 `desktop/src-tauri/target/release/bundle/macos/Jeeves.app`。两个入口打开同一份应用。应用已运行时，macOS 会把原窗口带到前台，沿用当前 Runtime、登录状态和会话。首次缺少应用包时命令会构建它。修改代码后需要重新打包时，运行 `just desktop-build`。

关闭开发版 App 的窗口只会隐藏它，Runtime 继续执行定时任务，点 Dock 图标即可恢复窗口。在任何应用里按 ⌥Space 会把 Jeeves 调到最前，光标落在输入框；再按一次隐藏 Jeeves，回到原来的应用。如果 ⌥Space 已被别的应用占用，Jeeves 照常启动，只是没有这个快捷键。Dock 图标上的数字是等你决定的事项数，浏览器标签页标题也会显示为 `(N) Jeeves`。Jeeves 不在最前时这个数字一旦增加，App 会按系统语言发一条 Mac 通知；第一次会由 macOS 询问是否允许。App 里 ⌘1 打开对话，⌘2 打开工作，⌘L 跳到输入框，⌘, 打开设置（浏览器把 ⌘1、⌘2、⌘L 留给自己的标签页和地址栏）。用 ⌘Q 退出。App 会在上次的窗口大小和位置打开，位置保存在应用配置目录下的 `window-frame`。如果这个位置已经不在任何已连接的显示器内，窗口改为居中。

共同测试前运行 `just desktop-status`，核对已有 App 与 Runtime 的 PID、监听地址、数据和追踪路径。命令显示的提交号是源码版本，正在运行的应用可能来自较早的构建。共同验收沿用同一窗口和账号，完成后把窗口留在对应的事项或报错处。复现问题时记下操作步骤和本机时间，有任务 ID 或回合 ID 就一并记下。可到命令显示的追踪目录查找对应回合。App 将 Runtime 诊断日志写到 `<home>/jeeves.log`。自动冒烟使用测试数据，结果单独记录。

Mac 和 Web 共用开发工作区时，在 `<home>/desktop-gateway` 写一行 Go 网关地址，例如 `https://localhost:8743`。启动网关时把 `GW_RUNTIME_HOME` 设为同一个 `JEEVES_HOME` 的绝对路径。网关使用 `GW_RUNTIME_TOKEN`，Runtime 使用仅所有者可读的 `<home>/runtime-token`，两者使用同一服务凭据。App 启动 Runtime 时由系统分配端口，网关每次重启后都会发现它。浏览器和 App 使用同一个网关地址。Finder 启动仓库构建的 App 时可沿用仓库中的 `.jeeves`，安装到系统的副本默认使用 `~/.jeeves`。

如果桌面应用提示无法连接本地网关，请启动该账号原来配置的网关，再退出并重新打开 Jeeves。网关未运行时，私网 Runtime 仍可能正常运行。

在仓库根目录运行 `just dashboard-build` 后，重新载入网关页面即可更新前端。Runtime 代码在替换二进制并重启后生效。

应用打开后进入「对话」。从「工作」或回执打开交付页面并补充要求。在当前事项中展开「任务浏览器」，即可启动浏览器并选择允许访问的网站。[对话、事项与交付](design/main-entry.zh.md)

Mac 窗口控制默认使用系统辅助功能。缺少录屏权限时，点击「截取所选窗口」会发起 macOS 的录屏授权请求。弹窗的控件无法通过系统辅助功能读取时，可将官方签名的 [Cua Driver](https://cua.ai/docs/cua-driver) 安装到 `/Applications`，在授权应用窗口时选择「按画面选窗」，再按标题选中弹窗。驱动使用 Jeeves 已获授的辅助功能和屏幕录制权限。画面模式可以点击所选窗口里可见的文字。窗口位于另一个桌面空间时，Jeeves 会将其应用切到前台，并重新截取所选窗口。浮动弹窗使用前台点击。点击前画面变化时，Jeeves 会要求重新观察。点击后若弹窗关闭且结果不明确，请先在原应用核对结果再重试。运行 `just smoke-mac-window --cua` 可用测试窗口复验画面模式。

在 Mac 的仓库目录运行 `just smoke-mac-cockpit` 可复验桌面端。命令会构建 Jeeves.app，在自己的前台窗口中操作主聊天和 Cowork；运行时使用临时目录，模型和发布服务均由本机模拟。测试随后退出并重新打开应用，用同一份临时数据核对任务 ID、完整会话和唯一的完成摘要。运行终端需已有辅助功能权限。若已有屏幕录制权限，测试会将 Jeeves 单窗口截图和 JSON 报告一起保存在 `target/acceptance/mac-cockpit/<运行时间>/`。

## 定时任务

常驻的 Runtime（`jeeves app-server`、`jeeves runtime`）按五字段 cron（`*`、`*/步长`、`a-b`、`a,b`）触发
定时任务，不再有单独的调度进程。两种声明方式：

* 技能的 frontmatter 里带一行 schedule：

  ```markdown
  ---
  name: weekly-review
  description: 汇总这一周并起草周一简报
  schedule: 0 8 * * 1
  ---
  ```

* 存储的任务：在**工作 → 长期**添加，或直接让 Jeeves 建（`schedule_job`）。任务存在 `state.db` 里；
  旧的 `<home>/schedules.json` 在启动时一次性导入，并改名为 `schedules.json.migrated`。

通用任务每次触发都在自己的会话里跑完整一轮（`schedule:<任务名>`），所以每条任务带着
自己的历史与滚动摘要；结果写进 `<home>/outbox/schedule-<名>-<时刻>.md`，
而不是往聊天里塞。同一分钟最多触发一次，任务串行执行，技能改动不用重启就
生效。用 [`jeeves service`](#保持常驻) 让 Runtime 常驻；停机期间错过的触发，下次启动补跑一次（只补最近错过的那一分钟，最多回看七天；`catch_up` 关闭则放弃）。

定时任务先保存完整正文。Engine 在收件目录读回一致的内容后才记录交付，重启可直接核对已有文件。若文件在登记回执前已被取走，将原文件放回记录的路径即可完成核对；通知会等到核对成功后发出。

两种声明都会出现在驾驶舱的**工作 → 长期**分组，排在长期职责下面：一行一个
任务，带 cron、提示词、下次触发、上次触发和投递方式。来自技能的那些行是灰的、只读 ——
那条任务**就是**那个技能，要删就去改 `SKILL.md` 或删技能。新增/删除存储的任务只改
`state.db` 里的那一行：

```
name      morning-news        小写字母、数字、连字符（它同时是日程的键）
cron      0 8 * * 1-5         五段：分 时 日 月 周
prompt    给我一份今天的科技简报   一句话 —— 它会变成一轮对话
delivery  outbox | notify | quiet
catch_up  错过了补跑一次（默认），还是放弃
run_at    2026-11-25 15:00    代替 cron：在这个本地时间只跑一次，跑完任务自动删除
```

`run_at` 任务是提醒而不是周期：只触发一次，随后删除那一行。如果到点时 Runtime 没在运行，
`catch_up` 开着且错过不到一周，就补跑一次（提示里会说明晚了）；否则报告出来，在
`schedule-runs.jsonl` 记一条 `missed`，然后删除。保存时，已经过去或超过一年后的时间会被拒绝。

这块面板是**任务的编辑器**，不是调度器：触发的是 Runtime，面板底部就写着这句话 —— 一个悄悄依赖运行中进程的表单，比没有表单更糟。

面板不是唯一的门：直接在对话里说「每天八点给我一份科技简报」也行 —— 模型会调
`schedule_job`，走同一个校验存同一行，回答里带上「下次触发」的时间，并提醒
Runtime 得在运行。「明天下午三点提醒我」也一样，会存成一个 `run_at` 任务。删是 `cancel_schedule`，列是 `list_schedules`。

为什么要做成工具、而不是「让它自己去写文件」：任务声明是 Jeeves 自己的状态，不是项目内容，
所以存在 `state.db` 里，由管它的工具来写，不再有人问你要目录。

## 数据与备份

`<home>/` 下值得备份的只有几样：`state.db`（记忆与对话，事实来源）、
`SOUL.md`（人格）、`skills/`（过程记忆）、`mcp-auth/`（OAuth token，
0600）。`traces/`、`outbox/` 是可再生成的
派生物。

`jeeves home export <目录>` 按源库现有版本制作快照，一并复制项目锁文件等普通文件。格式 2 清单记录每个收录文件的 SHA-256。导出跳过 Runtime 锁、符号链接、`secrets.json`、`mcp-auth/` 和 `connector-auth/`，凭据应单独保管。在线导出可获得一致的 SQLite 快照。正式切换前应停写，让工作区文件及其他存储保持在同一时点。

`jeeves home import <目录>` 向空的 `JEEVES_HOME` 恢复，先核对文件清单，再迁移数据库、检查完整性和外键、合并 WAL，最后发布暂存目录。旧格式 1 备份保留版本校验。迁移后需重新登录。运行 `python3 scripts/smoke-storage-cutover.py --home <源目录>` 可离线演练两次导入、损坏备份拒绝及升级前数据库恢复。外部工作树和设备凭据需另外保全。

## 表结构变更：expand / migrate / contract

每次改 `state.db` 都按三步走，降级不会破坏在途工作：

1. **expand**：只加可空列或新表，新旧版本都能在结果上运行。不就地改列名。
2. **migrate**：在代码里回填，且可重复执行。
3. **contract**：旧结构在没有任何读取之后，至少再晚一个版本才删除。

在预发布版本切换时，Runtime 校验旧增量 v24 或 v25 的完整迁移历史，归档该历史后应用当前基线及后续迁移。版本号相同但校验和不符时拒绝迁移。升级已有存储前用 SQLite 快照保留一次 `state.db.pre-<目标版本>`。从旧版打开 v24 时还会归档已有的会话来源。

在仓库根目录运行 `cargo build -p jeeves-cli`，再运行 `python3 scripts/smoke-storage-cutover.py <旧版state.db> <网关accounts.sqlite>`。脚本以只读方式复制两个库，导入并重新导出临时 Runtime，在原列上比对事项、产物、回执和用量，并核对独立网关账号记录。正式升级前先在副本上演练。

## 故障排查

| 症状 | 处置 |
|---|---|
| `PROVIDER_ERROR (-32000)` 缺 key | 用 `/model add` 补 key（或 export 该配置指向的变量）后重启进程 |
| 401 / 403 | key 失效或地区不可达；`/model add <名字> <厂商> --key 新的` 换掉它 |
| MCP 工具不见了 | 看 stderr 警告：连不上 / 未登录（`jeeves mcp login`）/ mcp.json 坏 |
| 回答里 `[tools used: …]` 重复 | 属预期折叠标记，说明工具活动已入历史 |
| 想知道"它当时为什么这么答" | 打开 `traces/<日期>.jsonl` 对应 turnId 那一行 |
| 私网 Runtime 的 7777 端口被占用 | 单独启动的 Runtime 会尝试下一端口，并在日志中显示实际地址。Mac 开发版和个人部署由系统分配空闲内部端口。 |

## 压缩与看记忆

* REPL 里的 `/compact [重点]` —— 或驾驶舱「记忆」页的**现在压缩** —— 现在就把较早的轮次
  折进滚动摘要，最近两轮留在上下文里。重点是给摘要材料加一句话（「盯着迁移方案」），
  不是换一套提示：摘要必须逐轮可比。
* 记忆中心（设置 → 记忆）三个只读视图。**账本**：一轮一行，点开看这一轮的条目流；
  `折叠` 标的是回填来的轮次，那几轮的工具输出只以摘要形式存在。**记忆库**：上面目录、
  下面正文，`ledger:…` 的 chip 能跳回这页是从哪几轮提炼出来的。**上下文**：六段分层条
  （灵魂 / 记忆 / 技能 / 工具 / 历史 / 摘要），下面是已用、预算，以及到
  `JEEVES_CONTEXT_WARN_RATIO` 时那句提示。
* 那条带子量的是**会随会话增长的部分**。有四样东西每轮都在提示里、但故意不计入：时钟、
  待办板、能力缺口说明（`JEEVES_EXEC` / `JEEVES_WRITE` 没开时那两三行），以及从工作目录到 `.git`
  之间读到的**项目约定**（`AGENTS.md` / `AGENTS.override.md` / `CLAUDE.md`）。前三样各几十个
  token；约定封顶 32 KB —— 所以仓库里有一份很厚的 `AGENTS.md` 时，带子会**低估**真实占用一个
  文件。这是取舍：带子回答的是「一个会话里什么在长」，而按目录恒定的文件不长。
* 执行中，Runtime 按上下文窗口整理模型请求。配置 token 预算可约束单个 turn 的用量。
  [Runtime 配置](configuration.zh.md#行为旋钮)
* `jeeves memory rebuild` 把 `<home>/memory` 下手改过的库页折回事实并重新生成整个库；
  `jeeves memory backfill` 从旧聊天记录重建账本行。

## 崩溃恢复有年龄上限

事项开始规划前会保存所选模型档案、服务地址指纹和可用的备用路由。重启后，即使当前档案已切换，原事项仍使用原档案。原路由被修改或移除时，事项会停下待核对。恢复原档案后可继续。导入的旧事项若有未完成的模型轮次且缺少路由记录，需要用户明确继续，方可使用当前路由。

checkpoint 停在 `open` 意味着上一个进程死在回合中途。启动时 Jeeves 会接着跑 —— 那份活是人
交代的，续上它不算「模型给自己派活」。`JEEVES_RESUME_MAX_AGE`
（分钟，默认 `60`，最大 `10080`）限定这一行最多能有多旧；设成 `0` 就关掉上限。有预算且预算未用完的未结束任务，其检查点不受此限，任何时候都恢复。
被人打断的回合、以及在自己进程里失败的回合同样标成 `abandoned`，不续跑。

为什么是一小时而不是「永远」：checkpoint 是崩溃恢复，真实跨度是秒到分钟。续跑一个两天前
的回合已经不是「同一个回合接着跑」—— 两天前问「今天有什么科技新闻」，两天后给出的答案
回答的是一个已经没人在问的问题，而且为此真的花掉一次模型调用和一次抓取。超龄的行会标成
`abandoned`，启动日志里说清楚：

```
(jeeves) reconcile: turn t… stopped before 2 days (limit 1 hour), not resuming on its own — to carry on, say that sentence again
```

账本里那行照样留着：`abandoned` 是一个状态，不是删除。

## 任务 worker 与租约

`JEEVES_TASK_WORKERS`（1–8，默认 1）决定同时跑几个用户发起的任务；为 1 时行为不变。每个在跑的任务持有一份租约，worker 每 10 秒续一次，30 秒不续即失效。失效的租约只会被清扫一次：任务从未结束的检查点恢复；没有检查点则进入 `needs_attention`。两种情况都会有一条 `lease_expired` 任务事件和一行 stderr。重启会清空所有租约，由已有的启动恢复决定哪些继续。

重启后的任务恢复仍然等 0 号 worker 槽，所以多 worker 时恢复在那里串行。

## 定时任务恢复与投递

通用 cron 使用原定分钟标识每次触发，补跑和重启都沿用它。领取时，唤醒记录、Task、Run、检查点以及匹配的单次计划移除会一同提交。签名事件的游标、事件身份和各项已授权委托也一同提交。重复提交同一事件可读到重复回执；用同一身份提交不同内容或游标会被拒绝。

执行开始前，Engine 可以替换租约过期的工作器。开始后若已保存结果，就从该结果继续交付；若工作器消失且结果未知，这次触发会停下来等人核对。cron 的这一时点会保留。核对实际效果后，先停止 Runtime，再用确认命令释放该时点。其他定时任务仍可运行。

```sh
jeeves schedule history morning-news
jeeves schedule history expense-inbox
jeeves schedule history expense-alert
jeeves schedule acknowledge morning-news
```

Runtime 运行时也能查询历史。按 cron 名称可查每个时点的结果，按签名来源名可查事件 ID 和重复次数，按委托 ID 可查各动作的结果与跳过原因。时钟最多回看七天，可补跑最近一个符合条件的时点；其余因补跑策略或前次占用而跳过的匹配分钟会留下记录。启用原因记录前的历史事件可查到原有身份，详情有限。

重启后，Engine 会用已保存的正文核对发件目录中的文件，内容冲突则保留现场待核对。cron 选择 `notify` 时，已生成的报告先写入发件目录，再为原配置的 webhook 登记一次发送。若发送中断或响应丢失，历史中会保留待核对记录，可到接收端确认。普通任务通知和先前已入队的 webhook 通知沿用原有重试策略。

## 浏览器接管跨重启

任务浏览器是子进程，随 Runtime 一起结束。重启那一刻若有人工接管，会被记成一条 hold（`browser_holds`）：浏览器会话标为 `needsAttention`，提示里只写站点（仅 origin，绝不写页面 URL），崩溃恢复拒绝在你背后恢复该任务，并有一行 stderr 和一条任务提示。多次重启 hold 都在。只有你为该任务重新打开浏览器才会结束它：Jeeves 启动新浏览器、做一次全新观察，然后才清除 hold，旧页面状态不被信任。只有 `human` 控制算 hold；由代理控制或被策略暂停的浏览器仍按原样直接结束。

## 等待任务输入

在**开始任务**前，选择**等待输入**并说明所需数据，可选设置最晚到达时间。**提供输入**会保存数据；收到数据本身不满足验收条件。任务保留草稿等待，输入到达后恢复，原会话仍可继续聊天。**暂停**阻止自动唤醒，数据仍会保存，只有**继续**才明确授权恢复。继续请求最多等待旧执行收尾十秒；被拒绝时保留暂停状态。

SDK 宿主使用鉴权的 `task/wait` 和 `task/signal` 方法，详见[协议](protocol.zh.md#持久化外部输入)。重试提交时保持事件 ID 和数据不变。输入期限仅限制到达时间；按时收到的数据可以在期限后使用。正常重启运行时即可恢复已提交的事件和草稿；未知工具副作用仍须先核对。

## 核对未知操作

对于已暂停或需要确认的任务，选择**核对操作**。检查真实外部服务或文件，选择已观察到的结果，填写支持证据或外部回执。传输错误本身不能证明没有执行。服务端拒绝保存时表单保留证据。记录结果后任务仍停止；全部未决操作结算后，另行选择**继续**。

SDK 宿主通过[操作协议](protocol.zh.md#操作日志与人工核对)检查和结算。每结算一个操作后重新读取检查点摘要。核对不可伪造 `toolsOk` 成功测量，也不构成服务端幂等保证。

## 给多个用户运行 Jeeves

Web 和 iOS PWA 用户在公网 HTTPS 地址登录，Mac 设备端与同一账号配对。部署 [Go 统一网关](../gateway/README.zh.md)、私网 [Go 控制面](../control-plane/README.zh.md)，以及供租户 Pod 使用的 Rust Runtime 镜像。控制面、PostgreSQL 和 Runtime 均使用私网端点。

个人源码部署运行 `just local-up`，在这台电脑的浏览器中创建所有者。网关和单实例 Runtime 均监听回环接口。
