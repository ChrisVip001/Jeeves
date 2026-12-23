# Jeeves 更新记录

[English](CHANGELOG.md) · **简体中文** · [快速开始](README.zh.md)

## 尚未发布

- DeepSeek 连接改用当前有效的 `deepseek-flash` 和 `deepseek-v4-pro` 模型 ID；已保存的旧 ID（`deepseek-v4.1-flash`、`deepseek-chat`、`deepseek-reasoner`）会自动迁移，请求不再因 HTTP 400 失败。
- 模型设置不再限制回复长度：界面移除输出 Token 上限字段，普通对话由服务商按模型默认值决定输出长度；Anthropic Messages 必需 `max_tokens`，使用模型上限。
- 窗口充足时保留完整命令回执。接近上限时按需缩短早期成功输出，已保存的历史不变。
- 在「改动」查看本轮结果，或运行 `jeeves evidence ID` 和 `jeeves verify ID 'COMMAND'`。检查只在明确请求时执行，与文件快照关联。
- macOS 新会话可选择 `--isolated`。默认仍使用原生模式。请先了解[命令权限](SECURITY.zh.md)。
- 进度日志改为追加写入。技能清单只展示简短信息。工作台支持 CSV、TSV 和图片预览。用 `just check-harness` 运行确定性套件。
- 私有数字环境库保留进程执行原语，移除未接入的平行执行环境及命令记录类型。详见[改造计划](docs/planning/harness.zh.md)。
- 工作区整合为四层七个 crate：薄客户端、统一的 `jeeves` 产品 crate（身份、任务、记忆、约定、工作台、交接接线、宿主与服务，以及 `jeevesd`）、共享的 `engine/` 和 `environments/`。约定和偏好共用 `jeeves follow` 入口。

## 0.2.0 · 2026-12-19

这是当前架构的首个源码版本。桌面应用、命令行程序包和内置 Web 服务统一使用 0.2.0，内部 Rust 库各自维护版本。

### 工作台

- 在终端发起任务，切到浏览器或桌面端查看差异，再从保存的会话继续。可查看命令结果、预览文件、创建会话分支，或先检查回退范围再执行。
- 可通过账号登录或 API Key 连接模型，为新对话单独选择默认连接。窄窗口和放大界面下，模型列表说明与操作按钮分行排列。
- 模型只使用一个 Bash 动作，一次决策可以发起多次调用。命令中断且结果不明时，会话会等待核对。
- 本机服务正常关闭后可以再次登记。旧进程延迟退出时，不会清除新进程的登记记录。

### 内核与实验

- 在「跟进」中尝试可改期的本地提醒，用交接仿真检查回执匹配和硬件禁用机制。
- 复现[本地检查](docs/rehearsal.zh.md)，查阅[历史对照](docs/evaluation.zh.md)。历史模型成绩仅对应当时的构建。

### 安装与边界

本次仅发布[源码](docs/local-execution.zh.md)，不提供安装包。Jeeves 使用本机用户权限执行命令，请在隔离环境中运行不可信项目。约定模块使用本地收件箱，交接核验无法控制真实硬件。详见[安全说明](SECURITY.zh.md)。
