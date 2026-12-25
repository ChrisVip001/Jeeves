# 在本机运行 Jeeves

[English](local-execution.md) · **简体中文** · [文档](README.zh.md) · [安全说明](../SECURITY.zh.md)

想边对话边核对改动，可以用桌面端或浏览器。习惯键盘操作可以用终端界面。写脚本用 `-p`，接入编辑器用 `acp`。只要使用相同的 `JEEVES_HOME`，这些入口就能访问同一份 Jeeves 会话和设置。

> [!WARNING]
> 默认的原生 Shell 以你的账号权限运行 `/bin/bash -c`，可以访问网络及所选目录以外的文件。宿主可在整组命令执行前暂停并请求批准。macOS 还可限制会话命令。请在容器或虚拟机中处理不可信项目。模型服务商会收到你的请求、相关历史、附件和命令输出。

## 第一次运行

### 桌面端

1. 打开 **Jeeves**，在欢迎页的「工作于」中选择一个专供试用的目录。如果手头只有源码，先看[构建桌面端](#构建桌面端)。
2. 在欢迎页选择服务，或打开 **设置 → 模型 → 添加连接**。[完成登录](#选择模型连接)后，核对「新会话将使用」下方显示的连接。
3. 试着发送「请新建 `hello.txt`，写入 `Hello, Jeeves`，然后重新读取文件并告诉我内容」。这一步会请求所选模型，可能产生费用。
4. 展开执行记录，查看「改动」，再自行打开文件确认内容。想放弃本次改动时，先预览「撤销」清单并核对路径。

在 Mac 上选择能访问 GPT-6.1 Terra 的 ChatGPT 登录或 Responses 连接，或 DeepSeek 连接，点击侧栏底部的[操作电脑](desktop-control.zh.md)，或按 **⌘⇧空格**。在 Responses 连接上浮条单独使用 Terra；在 DeepSeek 连接上使用所选 DeepSeek 模型。聊天的模型和草稿都保持不变。在屏幕顶部打字或点麦克风，第一次提交时点「允许本次」。可以先问「在哪里」，再说「帮我改」。要同时使用其他应用，授权前选「后台操作」并核对窗口，锁定后按 **−** 收起浮条。操作目标窗口或按 Esc 即可接管。

### 构建命令行工具并打开浏览器

准备好 macOS 或 Linux、Rust 1.100 及以上版本、Cargo、Bash 和 Git。在仓库根目录运行以下命令。首次构建可能需要下载依赖。这里对 `PATH` 的修改仅在当前终端生效。

```sh
cargo build --locked --release -p jeeves-cli --bin jeeves
export PATH="$PWD/target/release:$PATH"
jeeves --version
jeeves doctor
```

第一次试用时，可以分开存放测试项目和 Jeeves 数据。浏览器打开本地界面后，发送前先确认工作目录。

```sh
trial=$(mktemp -d)
mkdir "$trial/project"
cd "$trial/project"
JEEVES_HOME="$trial/data" jeeves web
```

按 Ctrl+C 可停止这个前台服务。登录后请妥善保管临时目录。在当前终端内再次访问这份配置时，给命令加上相同的 `JEEVES_HOME="$trial/data"` 前缀。未指定时使用 `~/.jeeves`。单独的数据目录可以分开保存配置，但不会限制命令执行权限。

### 构建桌面端

除了命令行工具的构建环境，还需要 Node.js 22 和 npm。在有图形界面的系统中，从仓库根目录运行以下命令。

```sh
npm --prefix clients/desktop ci
npm --prefix clients/desktop run app
```

在 Mac 上，`run app` 和 `run app:mac` 都会用同一张 Apple Development 证书更新 Dock 中的开发版。首次构建沿用 `output/desktop-dev-app.path` 指定的路径，未配置时用 `output/desktop-dev/Jeeves.app`。成功安装后，路径和公开证书指纹保存在本机的 `output/desktop-dev-app.json`。请保留这个文件和应用包。会话和工作目录仍由原有配置管理。

若钥匙串里有多张开发证书，首次安装时运行 `security find-identity -v -p codesigning`，选定一行 Apple Development，将该行的 40 位指纹填入下面的变量。只有一张时可省略变量。

```sh
JEEVES_MAC_IDENTITY="<开发证书指纹>" npm --prefix clients/desktop run app:mac
```

以后直接运行 `npm --prefix clients/desktop run app:mac`。更新前请结束正在运行的任务和终端，关闭操作电脑浮条。脚本在临时目录签名并校验主程序、后台服务和录屏组件，检查新旧身份互相匹配，再原位替换。证书失效、路径改变或签名不匹配时会停止，保留旧应用。首次从临时签名迁移时请在系统中重新授权并[验证录屏](desktop-control.zh.md#构建和验证)。

Linux 的 `run app` 从源码启动 Electron。在 Mac 上要显式测试源码，可用 `npm --prefix clients/desktop run app:source`。需要独立打包检查时，运行 `npm --prefix clients/desktop run check:mac`。[CI](../.github/workflows/ci.yml) 也会检查临时的 `Jeeves Validation.app`，其标识为 `com.jeeves.validation`，检查后自动清理。开发签名仅用于本机，不包含发布或公证。

升级后，桌面应用会沿用旧版 Jeeves 的窗口和偏好目录。若工作台仍连接旧版服务，先等正在执行的任务结束，再从 **File → Restart Local Service** 重启本机服务。默认构建会显示[跟进入口](products.zh.md)。

## 选择模型连接

### 浏览器和桌面端

登录期间请保持 Jeeves 窗口打开。在服务商的页面核对账号、工作区和授权范围。

| 连接方式 | 操作 |
| --- | --- |
| ChatGPT | 选择「使用 ChatGPT 登录 → 打开登录页面」。请在运行 Jeeves 的同一台电脑上完成浏览器授权，确保回调能到达本机服务。 |
| GitHub Copilot | 选择「使用 GitHub 登录」，在 GitHub 设备授权页输入界面显示的设备码。该账号还需要 Copilot 访问权限。设备码过期时请取消并重新发起。 |
| Vertex AI | 先在本机配置 [Google 应用默认凭据](https://cloud.google.com/docs/authentication/set-up-adc-local-dev-environment)，按需填写项目 ID，再点击「验证 Google 凭据」。Jeeves 读取本机 ADC 文件。 |
| API 密钥 | 选择对应的服务和模型。保存密钥前先核对请求要发往的地址，使用自定义地址时尤其要注意。 |

ChatGPT 凭据临近过期时，Jeeves 会自动刷新。如果刷新失败，在「设置 → 模型」的原连接中选择「重新授权 ChatGPT」。原会话和草稿仍会保留。

**已登录**显示某个连接的认证状态。**默认**决定新会话使用哪个连接。添加连接时可以勾选「用于新会话」。如果连接已保存，选择「设为默认」，再新建会话。已打开的会话保留原有配置。

例如，ChatGPT 显示「已登录」，同时 OpenAI 提示需要 API 密钥，说明你有两个独立连接。要使用已登录的账号，就把 ChatGPT 设为默认。API 连接的「本机模型目录」包含内置和已缓存的模型；DeepSeek 连接还会在检查或打开模型选择器时从 `GET https://api.deepseek.com/models` 自动刷新。

点击输入框旁的模型名称，选中模型后焦点会停在该模型上。可直接在下方调整思考强度，也可继续切换模型。选择立即保存，点击面板外部或按 `Esc` 收起面板。

API 连接也可运行 `jeeves models --sync` 同步模型目录。不同服务地址的缓存相互独立。选择器按服务返回的顺序显示思考强度，长标签会自动换行。若 API 未提供档位字段，Jeeves 使用[内置默认值](../jeeves/src/workbench/catalog.json)。若明确返回空列表，Jeeves 交由服务选择，不发送强度参数。

### ChatGPT 订阅模型

登录后，Jeeves 自动读取[当前 ChatGPT 账号的模型目录](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)。选择器显示所有标记为可展示的模型。选中模型即可查看它支持的推理档位。切换模型时优先保留当前档位。如果新模型不支持该档位，Jeeves 会采用它返回的默认档位，缺少默认值时用首个可选档位。没有可选档位时，由模型自行决定。

目录按账号缓存。超过 15 分钟后再次打开选择器会检查更新。要立即更新，进入「设置 → 模型 → ChatGPT → 刷新」，或在 ChatGPT 为当前连接时运行 `jeeves models --sync`。刷新失败时保留该账号上次成功获取的目录，首次同步成功前使用内置列表。授权续期失败时，请在原连接上重新授权。同步不会发送聊天内容或发起模型推理。实际调用仍受账号额度和工作区权限限制。

### 终端

按实际需要选择一种登录方式。从命令行成功登录后，新会话将使用相应的服务。

| 命令 | 用途 |
| --- | --- |
| `jeeves login chatgpt` | 在浏览器登录。加上 `--new-account` 可将之前的账号保留在账号池中。 |
| `jeeves login copilot` | 通过 GitHub 设备码授权。 |
| `jeeves login vertex --project PROJECT_ID` | 用本机 ADC 配置访问指定项目。 |
| `jeeves login deepseek` | 从标准输入读取并保存密钥。其他预设包括 `openai`、`anthropic` 和 `openrouter`。 |

**命令行的密钥输入提示会回显输入内容。** 建议使用应用内密钥输入框，或通过密钥管理器提供环境变量。用 API 密钥连接时，非空的 `OPENAI_API_KEY`、`DEEPSEEK_API_KEY`、`ANTHROPIC_API_KEY` 等环境变量优先于保存的同名密钥。登录参数 `--key-env NAME` 指定保存时的名称，密钥值仍从标准输入读取。避免把密钥原文写入命令历史。使用自定义 `api_base` 或 `gateway` 的连接不会回退到服务商官方密钥变量：发送请求前必须用 `api_key_env`（或 `gateway.api_key_env`）指定用于该端点的密钥变量。为这类连接保存密钥时会使用独立的 `JEEVES_ENDPOINT_…_API_KEY` 变量，不会复用官方变量，因此环境中已有的 `OPENAI_API_KEY` 等官方密钥绝不会被发送到第三方端点。

- `jeeves status` 显示当前数据目录、模型、账号和密钥来源。`doctor` 检查安装环境及 Git，仅凭它的密钥检查无法判断账号权限。
- `jeeves models` 列出模型，`models --sync` 向配置的服务请求列表。**`jeeves check` 会发起真实模型请求**，可能产生费用。
- 可用 `--provider`、`--model`、`--api-base`、`--api-key-env` 和 `--effort low|medium|high` 指定会话参数。续接时传入的参数也会更新该会话。地区、资源、项目和部署选项见[命令行预设](../clients/cli/src/main.rs)。
- `--unattended` 让会话对关键动作直接给出拒绝回执而不等待人工；[绑定飞书](#用飞书联系你)后改为等你在手机上答复。`--max-cost USD` 设置每次发送模型请求前检查的单会话费用上限。用 `jeeves allow [PREFIX | --remove PREFIX]` 管理持久允许规则，用 `jeeves skills trust|untrust NAME` 管理全局技能信任。
- 高级设置中的 `gateway` 可按模型名称选择协议。Claude 使用 Anthropic Messages，Gemini 使用 Chat Completions，其余使用 Responses。启用前请核对 `api_base`、可选的 `anthropic_api_base` 和密钥来源。

## 执行任务

### 浏览器和桌面端

| 阶段 | 可以做什么 |
| --- | --- |
| 发送前 | 核对工作目录和模型。若尚未设置服务，关闭选择页会保留草稿。可拖入图片或从剪贴板粘贴。 |
| 执行中 | 按 Enter 补充本轮要求，模型在下一次决策时读取。选择「下一轮」或按 Cmd/Ctrl+Enter，可在本轮正常完成后单独执行下一条请求。消息被读取前可以撤回。 |
| 中断后 | 用「停止」结束本轮，先查命令记录和工作区。未读补充和未执行的后续请求会回到草稿。「修改后继续」经确认后回退对话。「重发原请求」可能重复执行命令。两者都会保留已发生的文件改动和外部操作。缺失的图片需重新附加。 |
| 核对结果 | 点击回复下方的增删行数查看差异。退出码 0 只说明命令正常退出。验收前请运行相关测试并查看交付文件。反馈会先加入草稿。 |

宽屏执行任务时，侧栏可以自动收起。鼠标移到左边缘可临时展开，也可固定侧栏。窄屏使用左上角的会话按钮。Cmd/Ctrl+K 可跨会话搜索；点击会话顶部的搜索按钮，可查找当前会话的文字，包括较早的记录。新建会话在桌面端用 Cmd/Ctrl+N，浏览器中用 Cmd/Ctrl+Shift+O。

工作台提供终端、Git 面板和逐目录文件浏览。可以预览 Markdown、图片、PDF、CSV/TSV 和 Office 文件。Office 内容提取依赖本机 ZIP 工具。HTML 预览使用独立的本机来源和短期路径授权。打开外部应用或另存文件时使用你的账号权限。

### 终端和脚本

将命令行工具加入 `PATH` 后，在目标项目目录执行。下表每条命令都可单独使用。

| 命令 | 效果 |
| --- | --- |
| `jeeves --cwd .` | 从当前目录启动全屏终端界面。用 `--help` 查看完整参数。 |
| `jeeves -p "说明如何运行测试"` | 执行一次任务。回答写入标准输出，命令活动写入标准错误。 |
| `jeeves -p - --json` | 从标准输入读取任务，每行输出一个 JSON 事件。 |
| `jeeves -c` | 继续当前目录最近的会话。 |
| `jeeves --resume ID --fork` | 用唯一的 ID 前缀选择并复制会话。复制后的会话仍可修改同一批工作文件。 |
| `jeeves acp` | 通过[ACP 适配器](../clients/cli/src/acp.rs)连接编辑器，使用标准输入输出通信。 |

在终端界面中，Enter 发送，Alt+Enter 换行，Tab 补全 `@path`，Ctrl+O 展开工具详情，Ctrl+C 或 Esc 停止当前轮，Ctrl+D 退出。用 `/help` 查看命令，常用的有 `/model`、`/provider`、`/effort`、`/sessions`、`/diff [all|PATH]`、`/copy code` 和 `/export review.md`。可用 `/attach PATH` 或 Ctrl+V 添加图片。每条消息最多附加八张 PNG、JPEG、GIF 或 WebP 图片，单张上限 20 MiB。

在已有模型历史的会话中，用 Jeeves 输入框或终端界面执行 `!command` 会将命令和输出加入下一次模型请求，`!!command` 会把它们排除在这次输入之外。**两种方式都会保存在会话记录和导出文件里。** 这些快捷方式请在 Jeeves 内使用，避免在系统 Shell 提示符后直接输入。

编写自动化脚本时，请同时检查退出码和末尾的 `result` 事件。`completed` 或 `no_text` 都可能以成功状态退出。初始化失败时可能没有结果事件。收到 `stream_reset` 后，应撤回当次请求尚未确认的临时输出。纯文本和 ACP 会等回复确认后再输出。

命令执行后，即使后续模型请求失败，已保存轮次的最终 JSON 事件仍会返回 `status: "error"`、错误信息、本轮 `evidence` 和已记录用量。请求次数包含尝试次数，Token 仅累计厂商已报告的值。命令成功、验证通过和收到最终答复是三件独立的事。可用 `jeeves evidence ID` 查看结果，无需重复执行原命令。

### 等待用户决定

工作台可以在执行前暂停。侧栏「需要我决定」汇总所有会话中的请求和待处理的跟进。打开原对话即可查看范围，关闭应用再打开仍可处理。等待本身不会请求模型。回复会继续原任务，可能产生新的模型用量。

- **提问**可选择一个选项，也能直接输入答案。
- **审批**只在关键动作出现：对外或不可逆的改动、工作区外操作、可能外发密钥，或宿主无法归类的动态脚本。卡片显示原因、检测目标、工作目录、Shell、编号命令和超时。**仅允许一次**只放行本组。**本会话内同类不再询问**只记住本会话的该类别与目标，保存在内存中；重启、工作目录、Shell、配置或钩子变化即失效，也不会复制到分支；动态脚本和每组确认模式下不提供。**要求修改**跳过本组并让模型调整方案，说明可留空。**拒绝并停止**无需模型服务。
- **审阅**可以接受方案或提出修改。接受方案不会自动授权下一组命令。

默认策略直接执行常规本地工作，包括编辑、构建、测试、安装依赖、本地 Git 操作、回环地址 HTTP 和 GET 下载。宿主只对上面四类关键动作暂停；脚本仍可能隐藏其他行为。可在**设置 → 通用 → 每组命令都需确认**打开每组确认；改动会同时作用于当前会话和新会话。审批不扩大隔离 Shell 的权限。详情见[安全说明](../SECURITY.zh.md)。

**设置 → 通用 → 审批允许规则**和 `jeeves allow [PREFIX | --remove PREFIX]` 维护 Jeeves 数据目录中的用户级 `approval-rules.json`。每条规则只保存纯命令词，只匹配解析后的词以该前缀开头的单条简单命令；拒绝规则、安全底线、每组确认模式和动态脚本始终优先于允许规则。规则是用户配置，不是沙箱：原生命令仍以你的账号运行并可修改本机文件。无人值守会话（`--unattended` 或会话配置 `unattended`）会直接拒绝关键命令组并返回回执，而不是暂停等待。会话费用上限（`--max-cost USD` 或会话配置 `max_cost_usd`）会在每次模型请求前检查，包括重试、压缩、建议和关联的后续跟进；达到上限或成本未知/缺失时停止新的请求，不会中断已经在运行的命令。

终端界面使用 `/decision` 查看，使用 `/decide answer 内容` 等命令回应。`jeeves -p ... --json` 遇到待决策会输出 `waiting_for_user` 和请求，退出码为 2。`jeeves decisions` 列出待处理会话（加 `--json` 输出结构化列表），使用 `jeeves decide SESSION REQUEST ACTION [TEXT]` 回应。可用动作是 `answer`、`approve`、`approve_session`、`accept`、`revise` 和 `decline`。ACP 把相同选项映射到权限应答，提问则提示在工作台或命令行处理。

本机所有者接口通过 `GET /api/decisions` 获取待决策列表。向 `POST /api/sessions/<id>/decision` 提交 `{"id":"请求编号","action":"answer","text":"CSV"}`。审批只接受已有请求编号和决定，不能替换命令。返回 `started` 表示已接收，执行与校验结果以会话事件和最终状态为准。

## 检查和恢复改动

任务执行期间，每个会话和每个解析后的实际工作目录都只允许一个写入者。Jeeves 在 `$JEEVES_HOME/general/snapshots/` 下用独立的 Git 仓库保存检查点。即使项目中没有 `.git` 目录也能保存。在 Git 项目中，快照可只读借用原仓库对象。你或模型明确执行的 Git 操作仍会影响原仓库。

启用文件快照时，首个模型请求可以和快照创建同时进行。此时可能已看到回复文字，首条命令和执行前钩子仍要等快照成功。快照创建失败会阻止执行。没有安装 Git 时仍可对话和运行命令，但无法撤销文件改动。

| 目标 | 操作 |
| --- | --- |
| 保留文件，尝试另一种回答 | 从对话创建分支，或只回退对话。两次尝试需要独立文件时，请使用单独的 Git 工作树。 |
| 恢复文件 | 检查「改动」及撤销或回退预览。Web 请求会携带计划标识。若文件已变，请重新查看预览。 |
| 保留自己做的编辑 | 互不重叠的修改可以通过 `git merge-file` 合并。行级冲突或一方删除另一方修改时，普通恢复会停止。强制覆盖前先检查双方内容。`put-back` 可恢复上一次被覆盖的快照。 |
| 处理结果未确认的命令 | 重发、重置上下文或开启另一会话前，先核对记录、日志和实际影响。回退文件无法撤销网络请求等外部操作。 |

工作区差异和文件撤销需要 Git。快照会跳过嵌套仓库、`node_modules`、`.venv` 等生成目录、部分缓存和超过 1 MiB 的文件。请另外保留独立备份。在终端界面，`/undo` 恢复文件，`/rewind` 回退最近一轮用户请求及对应的工作区快照。

应用只预览当前会话工作区内的本地文件。`guide.md#installation` 这类 Markdown 链接会打开文件并滚动到对应标题；找不到标题时，预览停在文档开头。

### 数据和清理

以下路径相对于 `$JEEVES_HOME/general/`。请将这个目录设为私有。备份持久化 JSON 文件前应停止写入，并一并保留同名的 `.lock` 文件。

| 位置 | 内容 |
| --- | --- |
| `auth.json` | 已保存的密钥和账号凭据，权限为 `0600`。不要放进问题报告或代码仓库。 |
| `config.json`、`hooks.json` | 默认配置、项目脚本和生命周期钩子。 |
| `sessions/<id>/` | 内核状态、显示记录、附件、`outputs/` 日志、排队消息、后台 `jobs/` 和压缩前的 `archive/` 归档。命令可通过 `$JEEVES_OUTPUTS` 定位日志目录，通过 `$JEEVES_JOBS` 定位作业目录。备份时请保留整个会话目录。 |
| `terminals/<id>.log` | 终端滚动记录。内存保留 2 MiB，日志超过 4 MiB 后会截短。 |
| `web-server.json` | 当前进程的临时登记，包含私密启动链接。请勿分享，也不要将它当成运行中的服务从备份恢复。 |
| `trash/`、`retired-workspaces/` | 界面中可恢复的删除项和停用的私有工作区。清理工作区前会核对登记、活动引用和回收站。 |

运行 `jeeves sessions list --all --limit 20` 列出会话。清理前用 `jeeves sessions export ID -o review.md` 导出，另加 `--html` 可选择 HTML 格式。分享前请检查导出内容是否含有敏感信息。**`jeeves sessions rm ID` 会跳过回收站并永久删除会话。** 先用 `jeeves gc --days 30 --dry-run` 预览清理范围。去掉 `--dry-run` 可能删除旧会话、孤立目录、旧回收站条目和失效的快照仓库。

### 上下文和用量

Jeeves 只向模型提供一个 `bash` 工具，用于列目录、搜索、读取、编辑和测试。一次回复可包含多条命令。提示词和工具说明会指出相互独立的只读调用可在同一条回复中批量发送，每个调用都在独立 shell 中运行，并按顺序执行。每条命令默认超时 60 秒。[宿主](../jeeves/src/workbench/env.rs)接受 1 到 86,400 秒的 `timeout_s` 供长测试或构建显式加时，保留日志并对大段输出返回预览。宿主复用已有的 Git 探测。只有 Git 明确报告没有仓库时，工具说明才会注明本轮开始时的目录状态。其他探测错误不会发送给模型。有退出码且用时至少一秒的调用会在模型回执末尾标出耗时。原始日志和钩子输出保持原样。

窗口充足时，[请求视图](../engine/kernel/src/context.rs)保留全部历史。接近上限时，较早且能读取完整日志的长成功回执可缩为首尾各 800 字符。优先保留最近六组工具结果，空间仍不足才从中较早的组继续缩短。始终保留最新一组、错误、缺失日志的预览和调用配对。向 DeepSeek 发送带工具的请求时，保留助手的原生推理状态。

仅接受 `command`、`timeout_s`、`background` 或独立的 `decision` 请求。模型不请求审批；宿主自行决定何时关键动作需要人确认。当一组调用的名称与标识符有效，但某条参数有误时，整组都不会执行。每个调用都会收到对应原因，模型可以自行修正并重新提交。已经启动的命令返回非零退出码时，后续命令仍按约定执行。

原生工作台的 Bash 可以运行 `"$JEEVES_EXECUTABLE" read-public URL` 读取公开 HTTP(S) 页面。JSON 回执包含最终 URL、可用的 HTTP 状态码、读取结果和有大小限制的正文。退出码 0 表示已生成回执。`content` 表示读取到内容。`empty`、`access_restricted` 和 `transient_failure` 分别表示空内容、访问受限和临时故障。HTML 框架的正文里仍可能有嵌入数据。读取器发起不带凭据的 GET，支持公开地址重定向，遇到站点限制时报告来源不可用。页面脚本保持静态。终端命令为 `jeeves read-public URL`。

Bash 可通过 `$JEEVES_TURN_STATUS` 按需查看到命令启动时为止的耗时、模型请求、已上报的用量、已启动/失败命令数、上一条命令的退出原因与退出码、启发式环境提示和输入窗口占用百分比。剩余输入空间按上一次请求估算，未知字段为 `null`。这些字段只陈述事实，不代表任务已经完成。工作台将这一快照独立于会话历史提供。

长任务可在原生 Shell 中使用可选参数 `background: true`。调用会立即返回作业 ID 与日志位置，命令在 `sessions/<id>/jobs/` 下的独立进程组中运行。之后仍通过同一个 `bash` 工具执行 `"$JEEVES_EXECUTABLE" job list`、`job status ID`、`job logs ID [--tail BYTES]`、`job wait ID [--timeout_s N]` 与 `job kill ID`，由命令环境中的 `$JEEVES_JOBS` 定位目录。存活判断同时核对 PID 与进程启动时间；拿不到启动时间时使用作业心跳。PID 不匹配或已被复用时标记为 orphaned，绝不发送信号。后台作业启动或退出本身都不能证明其副作用已经验证。

对于超过 24,000 字节的输出，[预览](../environments/digital/src/lib.rs)保留首尾边界、对齐 UTF-8 字符，并用 `$JEEVES_OUTPUTS/cmd-….log` 标明原始日志及省略的字节区间。当最后一段标准错误未被首尾覆盖时，省略区间内会保留最多 2,048 字节的片段。需要原文时可以读取回执中的日志，重跑原命令可能重复写入。

通过应用或 `/context` 查看、编辑当前上下文。`/compact` 会发起一次带必需标题的结构化摘要请求，保留近期的整组调用和回执。较早的对话按从新到旧的顺序进入摘要输入，超出预算时先省略最老的对话；原始用户请求保持原文。替换上下文前，Jeeves 会在 `sessions/<id>/archive/` 写入私有只读归档，并把路径放进摘要。缺少必需标题或未能缩小实质性历史的摘要会被拒绝，原有上下文保持不变。仅保存在展示记录里的 `!!` 命令和已删除的条目不会因此回到请求中。

Jeeves 在内部管理上下文窗口。仍可手动压缩，模型拒绝过长输入后也可以恢复。

“设置 → 通用 → 进度汇报”默认开启。修改后会同时作用于当前会话和新会话，并在下一轮生效。有重要发现、调整方向或遇到阻碍时，模型在普通回复里给出简短更新。

可以从侧栏或另一个标签页打开正在运行的会话，查看实时进展或停止当前轮。模型请求重试后仍失败时，对话会显示已知原因，例如请求超时、域名解析失败、连接被拒绝或回复中途中断。

“设置 → 通用 → 下一问建议”默认关闭。升级前自动保存的开关不会触发新请求。修改后会同时作用于当前会话和新会话；开启后从下一次完成的回复开始，在输入框空闲时可以用一条单独的模型请求生成建议。刷新和重启复用同一轮的结果。按 Tab 或 → 只填入草稿。取消可以隐藏建议，已产生的用量仍计入会话。

用 `jeeves usage` 查看 Jeeves 工作台用量。对话、压缩和建议分项计算，重试和用量缺失是其中的子集。新复制的会话和分支从零开始计量。费用和上下文占比均为估算，需要核算成本时请对照服务商账单。

### 选择命令权限

新建会话时，可在工作台选择隔离 Shell，或在 macOS 运行下面的命令。替换 `DIR` 为现有的独立项目目录。原生模式是默认选项。恢复和分叉沿用会话原有模式。在恢复命令中传入 `--isolated` 会拒绝打开原生会话。

```sh
jeeves --isolated --cwd DIR -p "列出项目的测试入口" --json
```

隔离模式使用系统工具和临时主目录。会话命令不能联网，不能写工作区顶层 `.git`，可读本会话的命令日志。受信工作区内的项目说明和技能仍可用。停用全局技能与 MCP 清单、上级指令、生命周期钩子、交互终端和新建链接工作树。缺少系统支持时拒绝启动，不回退到原生。模型连接和用户主动发起的宿主操作仍按原权限运行。详见[安全说明](../SECURITY.zh.md)。

关键动作分类和审批用于提醒，不是沙箱。可在 `config.json` 的 `deny_commands` 填入命令前缀，这些命令即使被批准也会直接拒绝：匹配的命令会收到拒绝回执且不会启动。宿主安全底线还会始终拒绝修改 Jeeves 账户数据、覆盖正在运行的可执行文件、写裸块设备或破坏文件系统的命令。

第三种显式容器模式可通过 `jeeves --container` 或在创建会话时传入 `"shell": "container"` 启用。它要求本机存在 `docker` 或 `podman`，并设置 `JEEVES_CONTAINER_IMAGE` 指定带 `bash` 的镜像；工作区必须是主目录和 Jeeves 数据目录之外的独立文件夹。命令只挂载该工作区为可写、会话日志为只读，使用私有临时主目录、无网络、不添加 Linux 能力、只读根文件系统，并以当前数字 uid/gid 运行。缺少运行时或镜像时 Jeeves 会拒绝创建或执行，绝不回退到原生模式。容器模式停用钩子、全局技能、MCP 清单、交互终端、工作树创建和受管后台作业。

stdio MCP 服务会保持在按用户隔离的套接字守护进程（`/tmp/jeeves-mcp-<uid>`）中，在多次 `jeeves mcp tools` / `jeeves mcp call` 调用间复用，空闲五分钟后退出。守护连接失败时只返回错误并退出，不会重放请求，因此带副作用的工具调用不会被静默重复执行。

### 核对一次交付

正常结束时，`-p --json` 的结果含 `evidence`。如果写入后模型请求失败，请使用错误结果中的 `sessionId` 运行 `jeeves evidence ID`，核对最近一轮已记录的结果。`completed` 表示模型给出回答，`no_text` 表示执行后没有文字回复。两者沿用原来的退出码。先看命令失败数、未确认数和改动文件数。`files_changed: null` 意味着无法确定文件范围。命令退出码 0 仅说明命令成功。

```sh
jeeves sessions list --all
jeeves evidence ID
```

将 `ID` 替换为会话编号。`evidence` 报告该轮已记录的回答状态、命令计数、未确认影响以及相对已保存快照的改动文件。最终回答、命令回执和工作区 diff 是彼此独立的事实。

工作台可预览当前文件，包括图片、Markdown、CSV 和 TSV。表格要求 UTF-8，最大 2 MB，最多显示 1,000 行和 100 列。查看历史差异时请区分当前文件与当时快照。队列依赖本机服务进程，重启前请保存待发内容。遇到中断提示，先核对已执行的命令和文件，再决定是否重置上下文或新建会话。请一起保留 `progress.json` 和 `progress.jsonl`。
## 管理本机服务

`jeeves web` 监听 `127.0.0.1`，并打印一个带本次启动令牌的私密地址。用 `--port N` 指定端口，`--no-open` 关闭自动打开浏览器，`--json` 输出便于程序读取的启动信息。请像保护密码一样保护这个地址。不要公开链接、通过隧道转发端口，或让启动 JSON 出现在共享 CI 日志中。

桌面端通过 `jeevesd --background` 复用同一数据目录中登记且有响应的服务，找不到时才启动新进程。关闭窗口后服务可能继续工作。窗口打开期间，桌面端会检查 `/api/ping`，连续两次检查失败后尝试恢复。

- **保持常驻**：运行 `jeeves service install`。服务会在登录时启动，崩溃后重启。macOS 使用 launchd，Linux 使用 systemd 用户单元。Linux 机器无人登录时，还需运行 `loginctl enable-linger`。机器不能休眠。这样启动的服务读不到 Shell 配置里导出的 API 密钥，请用 `jeeves login` 保存。可执行文件移动后需重新运行安装命令。`jeeves service status` 查看状态，`jeeves service uninstall` 关闭自启。
- **重新构建后**，打开「设置 → 关于 → 本机服务」。等状态变为空闲并保存终端工作后，再点「重启服务…」。重启会关闭本地终端，会话和已保存的草稿仍保留。确认进程 ID 已变化。
- **启动了错误的程序时**，检查 `JEEVES_GENERAL_BIN` 和 `JEEVES_BIN`。[桌面启动器](../clients/desktop/main.js)先检查这两个变量，再检查应用内置程序，之后是源码目录中的 debug 和 release 版本。前台运行的 Web 服务在构建后也要停止再启动。
- **配置无效时**，宿主会停止请求模型。「备份并重置…」会先保存无效文件再重置。如果原本已有的文件丢失，请从备份恢复。擅自删除锁文件可能掩盖数据丢失。
- **找不到命令时**，检查服务进程的环境。命令会继承部分环境变量和缓存在内存中的登录 `PATH`。修改环境后重新启动服务。已经运行的命令仍使用原有环境。

### 用飞书联系你

Jeeves 主动连接飞书，需要能访问外网，但不需要公网地址。飞书只对组织内的企业自建应用开放这种长连接，个人可以免费建一个组织。

1. 在[飞书开放平台](https://open.feishu.cn/app)创建企业自建应用，开启机器人能力，并开通 `im:message:send_as_bot` 和 `im:message.p2p_msg:readonly` 权限。
2. 运行 `jeeves feishu bind`，输入 App ID 和 App Secret。命令会显示一个配对码并保持连接。
3. 在它等待期间，打开后台的**事件与回调**，两项都选择长连接。添加事件 `im.message.receive_v1` 和回调 `card.action.trigger`，然后发布应用版本。
4. 在飞书里把配对码私聊发给机器人。只有这个账号会收到消息，也只有它能答复。

本机服务需要保持运行。提醒以消息送达。挂起的审批、提问和验收以卡片送达：`--unattended` 会话立即发送，其他会话约一分钟后发送。免打扰时段和休假会推迟所有消息。答复会恢复原会话，检查与网页相同，结果再以消息发回。如果工作区在请求之后有改动，批准不会生效。内容过长、无法完整显示的请求不能在手机上批准；“本会话内同类不再询问”只能在电脑上选择。

消息内容（包括命令和回答）会经过飞书的服务器。App Secret 和其他凭据一起保存在 `auth.json`。`jeeves feishu status` 查看未发送的消息，`jeeves feishu unbind` 删除凭据。

## 扩展 Jeeves

### 项目上下文和自动化

默认不加载未经信任的项目上下文。用 `jeeves trust DIR` 启用项目说明、技能和自定义命令，或用 `jeeves trust --deny DIR` 关闭。信任决定会记录当时文件夹内每个指令文件、项目技能和自定义命令的内容摘要；只有字节仍与记录一致的摘要文件才会加载。文件被修改或新增后会留在模型上下文之外，文件夹显示为已变更，直到再次运行 `jeeves trust DIR` 或在网页对话框中确认当前文件。系统沿实际路径向上查找，最近的一项明确决定生效。目录信任只控制上下文加载。受信项目同名技能优先级为 `.jeeves/skills`、`.agents/skills`、`$JEEVES_HOME/skills`，最后一项仅在原生模式可用。`$JEEVES_HOME/skills` 下的全局技能只有在**设置 → 技能**或 `jeeves skills trust NAME` 批准当前 `SKILL.md` 摘要后才会进入模型指令；修改已信任技能或在 Jeeves 之外改动都会让它重新变为未信任，需要再次确认（`jeeves skills untrust NAME` 撤销信任）。读取各自 `<name>/SKILL.md` 的开头 8 KiB，提取最多 200 字符的单行 `description` 或一级标题，正文按需读取。

以下操作适用于原生模式。启用自动化前请检查每条命令。`on_session_start`、`pre_bash`、`post_bash` 和 `post_turn` 钩子都在本机执行。`pre_bash` 失败会阻止工具命令运行。每个项目可以在 `project_scripts` 中保存最多 30 条单行命令。链接工作树共用这批脚本，创建时会自动执行标为 `setup` 的条目。请按本机可执行程序的权限要求审查 MCP 服务。用 `jeeves mcp list`、`jeeves mcp tools NAME` 和 `jeeves mcp call NAME TOOL JSON` 可以从命令行查看或调用它们。

### 本机接口速查

[本机 HTTP 服务](../jeeves/src/service/mod.rs)为内置客户端提供下列接口。请求使用 `Authorization: Bearer` 头携带启动令牌。服务会校验 `Host` 和 `Origin`。只读资源和事件可以使用有范围限制的短期票据。桌面端通过上下文隔离的桥接层访问原生功能。

| 功能 | 相关接口和行为 |
| --- | --- |
| 会话 | `POST /api/sessions` 可指定 `cwd` 或 `workspace: true`。`shell` 可为 `native`（默认）或 `isolated`。原生模式还可传入项目 `cwd` 和 `worktree: {branch, base}`，在 `$JEEVES_HOME/worktrees/` 下创建链接工作树。 |
| 发送与事件流 | `POST /api/sessions/<id>/message` 接收 `text`、可选的 `images` 和 `mode`（`steer` 或 `queue`）。`started` 表示服务已占用本轮。`GET /api/sessions/<id>/events` 返回 `hello`、实时输出和 `turn_end`。用 `Last-Event-ID` 或会话快照的 `event_after`（作为 `?after=…`）接续。通过 `queue_changed.queued_messages` 读取队列，向 `unqueue` 提交 `text` 和 `mode` 撤回消息。 |
| 上下文和审查 | 在 `/api/sessions/<id>/` 下使用 `context`（`?raw=1` 和 `replace_state` 处理原始状态）、`changes`、`rewind-preview`、`rewind`、`undo`、`put-back`、`revert-files`、`branch` 和 `fork`。 |
| 文件和终端 | `GET /api/workbench/files?session=ID&path=DIR` 最多列出 2,000 项。会话接口包括 `csv`、`file-preview` 和 `terminal/history`。`/api/workbench/terminal` 管理交互式终端。 |
| Git | `/api/workbench/git`、`git-summary`、`git-diff` 和 `git-commit` 涵盖状态、历史、差异、暂存、提交、远程仓库、储藏和工作树。[Git 处理逻辑](../jeeves/src/service/git.rs)会校验分支名和预期推送目标。 |
| 扩展 | `GET /api/mcp/<name>/tools` 列出工具。`POST /api/mcp/<name>/call` 接受 `tool` 和 `arguments`。 |
| 设置 | `/api/workbench/` 下包括 `health`、`repair-config`、`state`、`connections`、`connection`、`accounts`、`account`、`endpoint-key`、`advanced`、`model-metadata`、`scripts`、`usage` 和 `workspaces`。`limits` 可通过 Codex CLI 读取套餐限额，`limits-install` 需明确确认后才会通过 npm 全局安装。 |

## 本地验证

| 在仓库根目录运行 | 检查范围 |
| --- | --- |
| `just check` | 工作区测试、格式、Clippy、架构、链接和桌面静态检查。 |
| `just smoke-native` | 本机 Shell 输出预览、超时、取消、凭据过滤和日志故障。 |
| `just check-harness` | 检查上下文、回放、五类文件交付、技能、MCP 和记忆，使用本机模拟服务。 |
| `just check-ui` | 使用临时配置、本地模拟模型和身份服务进行浏览器及登录回归。先运行一次 `npm ci --prefix clients/web` 和 `npx --prefix clients/web playwright install chromium`。 |

浏览器测试覆盖 320 到 1440 像素宽的中英文布局、长模型 ID、公式、改动抽屉和排队草稿，还会检查任务中断、撤销及模拟的 ChatGPT、Copilot、Vertex 登录流程。真实账号授权和费用需要单独验证。详见[本地演练](rehearsal.zh.md)与[六题回归报告](../evals/cross-agent/studies/reliability/README.zh.md)中的测试范围。
