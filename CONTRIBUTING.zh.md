# 参与 Jeeves 开发

[English](CONTRIBUTING.md) · **简体中文** · [技术架构](docs/architecture.zh.md) · [安全说明](SECURITY.zh.md)

没有模型账号也能参与。你可以复现一个问题、改进一段说明，或补一个回归测试。Issue 和 PR 都可以用中文或英文撰写。

## 选一个小改动

| 感兴趣的方向 | 从哪里入手 | 适合第一次提交的改动 |
| --- | --- | --- |
| 新手体验 | [本地演练](docs/rehearsal.zh.md) | 在刚克隆的仓库中试一条命令，把遇到的第一个疑问写进中英文指南。 |
| General 网页端与桌面端 | [网页客户端](clients/web/) 和[浏览器测试](clients/desktop/tests/general-ui.cjs) | 用较长的模型名称复现设置项截断，补上窄窗口测试。 |
| 会话恢复 | [本地宿主测试](hosts/local/tests/general.rs) | 检查从检查点恢复时，用户后来编辑的内容会怎样处理。 |
| Personal 或 Robot-use | [个人助理命令行测试](clients/cli/tests/personal.rs) 和[模拟回执](agents/robot/tests/receipt.rs) | 构造一条虚拟提醒或一份信息不符的回执，检查处理结果。 |

改动较大时，建议先写一份[功能提议](https://github.com/ChrisVip001/Jeeves/issues/new?template=feature_request.yml)，说明要完成的任务、当前的限制，以及如何判断改动生效。小修复可以直接提 PR。

## 在本地跑起来

先在 GitHub 上 Fork 仓库。macOS 或 Linux 开发环境需要 Git、Bash、Rust 1.100 及以上版本（含 rustfmt 和 Clippy）、Python 3.11 及以上版本、Node.js 与 npm，以及 [just](https://github.com/casey/just)。CI 使用 Node.js 22。请把下面的 `YOUR-GITHUB-NAME` 换成你的 GitHub 用户名。

```sh
git clone https://github.com/YOUR-GITHUB-NAME/Jeeves.git
cd Jeeves
git switch -c fix/model-list-layout
just rehearse
```

首次构建可能需要下载依赖。[最小示例](examples/minimal.rs)用脚本模拟模型，读取两个库存字段，预期输出 `84 units`。如果默认的 `python3` 版本较低，后面的检查可以用 `just python=python3.11 check` 运行。

**General 会以你的账号权限执行真实命令。** 选定工作目录并不会限制命令的访问范围。运行陌生代码前请先审查，不受信任的项目请放在临时虚拟机或容器中。详见[本地运行指南](docs/local-execution.zh.md)。

## 控制改动范围

按[依赖规则](scripts/layout.py)选择修改位置。内核维护执行循环，Agent 决定产品行为，模型适配器转换厂商消息，环境实现动作，宿主组装这些模块。General 向模型提供一个 `bash` 动作，扩展功能时请保持这个接口。

回归测试放在改动的模块旁，或所属 crate 的 `tests/` 目录中。保持入门示例简短。基准题放在 [evals/](evals/)，使用合成数据，并提供独立验证结果的方法。付费运行前先取得授权。大多数改动无需调用真实模型。

## 验证改动

在仓库根目录运行命令，先选和本次改动最相关的一项。

| 改动范围 | 命令 | 检查内容 |
| --- | --- | --- |
| 文档 | `just check-docs` | 相对链接和中英文配套指南的标题层级 |
| 单个 Rust 包 | `cargo test --locked -p agent-kernel` | 指定包的测试。把包名换成你修改的包。 |
| 请求历史与交付 | `just check-harness` | 本机模拟请求、回执回放、独立文件核对、技能、MCP 和记忆 |
| 网页端与桌面端 | `just check-web` | JavaScript 语法、内嵌资源、桌面壳和更新逻辑 |
| 浏览器交互 | `just check-ui` | 可选的 Chromium 测试，使用本地模拟模型和登录服务。需确保 Node 可以加载 Playwright，且已安装配套 Chromium。 |
| 本机 Shell | `just smoke-native` | 命令输出、超时、凭据和日志写入失败。先下载 Cargo 依赖。 |
| 评测题定义 | `python3 -B evals/cross-agent/bench.py validate` | 校验评测定义，无需实跑模型。 |

`just check` 检查依赖方向、文档、网页资源、Rust 格式和 Clippy，运行工作区测试，并检查部分包关掉默认特性后能否编译。[CI](.github/workflows/ci.yml) 还会在 Linux 和 macOS 上运行入门示例、本机 Shell 检查、评测定义校验并构建 General 正式版。macOS 任务会额外构建桌面应用目录包，并启动 Electron 做冒烟测试。浏览器测试需要单独运行。

## 提交改动或反馈问题

1. 说明一个可观察的变化，给出最小复现步骤、预期结果与实际结果。遇到排版问题时请附上界面语言、窗口大小和缩放比例。
2. 按需补上回归测试，同步更新涉及的中英文指南。列明运行过的命令、结果和验证缺口，区分脚本测试、仿真和真实模型调用。
3. 用 `git diff --cached` 检查暂存内容，同时检查截图是否包含敏感信息。从自己的 Fork 向 `main` 提交 PR。没有补丁也可以[发起 Issue](https://github.com/ChrisVip001/Jeeves/issues/new/choose)。

**请勿将私人数据提交到 Git 或上传到 GitHub。** 用简短的虚构示例替换真实内容。请勿上传 `$JEEVES_HOME`、`auth.json`、带令牌的网页启动地址、对话导出文件或原始终端日志。安全漏洞请按[私下报告流程](SECURITY.zh.md)反馈。
