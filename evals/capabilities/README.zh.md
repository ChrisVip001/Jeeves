# 评测 Harness、技能、MCP 与记忆

[English](README.md)

`run.py` 在临时数据目录和项目里运行真实的 `agent-general` CLI 与 Web API。默认使用本机回环地址上的模拟 Responses 服务和带审计日志的 Python MCP 服务器。测试需要本地监听端口，无需外部服务或厂商凭据。

## 评测内容

24 个确定性任务检查真实请求内容、命令结果、独立检查和持久化。模型决策由本地脚本提供。真实决策能力需要另行评测。

| 任务 | 检查内容 |
|---|---|
| `window_room` | 窗口充足时，第九次请求仍能看到第二条长回执的中段 |
| `window_pressure` | 有压力时缩短早期回执，通过日志读回省略行，核对已保存的历史和回执数 |
| `window_overflow` | 主动拒绝过长请求，核对缩短后的重试与命令执行次数，防止重复执行 |
| `window_settings` | 8,192 窗口下的关闭、自动与按模型覆盖三组请求序列 |
| `summary_requests` | 先使用可恢复的较短视图，摘要失败后遇到窗口拒绝不重复请求 |
| `interrupted_evidence` | 复制已收到两条回执的未结束会话。重启后失败计数一致，禁止重放 |
| `optional_requests` | 检查 Web 设置、按轮次授权、刷新复用和取消。普通回答不额外请求建议 |
| `context_integrity` | 拒绝错配和越界修改，检查原生字段同步，摘要排除已编辑的旧值和本地命令 |
| `output_view` | 保留 600 条带行号的搜索结果、普通源码及中间诊断，核对原始日志、短列表实际节省的字节和稳定的请求前缀 |
| `shell_facts` | 区分普通目录、嵌套的 Git 工作区与损坏的 Git 文件。检查慢命令耗时、单次写入和稳定的工具声明 |
| `call_groups` | 整组参数拒绝时无副作用，按标识符返回原因，仅按顺序执行修正后的调用 |
| `deliver_code`、`deliver_data`、`deliver_research`、`deliver_document`、`deliver_files` | 比较项目全部文件与预期产物，重启 CLI 后显式检查当前版本，确认再次修改会使结果失效 |
| `missing_reply` | 写入文件后拒绝下一请求，核对失败事件中的执行证据和用量。重启 CLI 后检查文件，验证通过仍保留原始回复失败状态，不重放写入 |
| `skills_injection_scope` | 信任项目 A 前只加载全局技能。执行 `agent-general trust .` 后，两类技能摘要都出现，超限尾部均未加载。项目 B 仍只看到全局技能 |
| `skills_read_full_file` | 先核对受信项目的技能摘要已出现，再让模拟模型通过 `bash` 读取完整文件，确认下一次模型请求包含原先省略的标记 |
| `mcp_discovery_call_error` | MCP 审计日志确认工具发现、参数错误和修正后的重试。模型能收到错误，并使用成功调用的结果作答 |
| `memory_session_recall_isolation` | 使用 `--resume` 后能召回一条事实，另一个项目的新会话看不到它 |
| `memory_compaction_summary` | `POST /api/sessions/<id>/context {"action":"compact"}` 调用摘要模型，摘要保留事实并保存压缩提示，`--resume` 可继续使用 |
| `memory_context_edit` | 通过 `POST /api/sessions/<id>/context` 编辑用户上下文条目后，下一次模型请求中的旧事实被替换 |
| `personal_preference_forget` | 若有 `agent-personal`，检查偏好来源、拒绝过期版本，并确认遗忘后内容已清空、版本已递增 |

## 运行

```bash
just check-harness                                        # 构建两个程序并运行全部任务
python3 -B evals/capabilities/run.py --suite harness       # 三项上下文、五项交付、一次回复丢失
python3 -B evals/capabilities/run.py --suite skills        # skills | mcp | memory | harness | all
python3 -B evals/capabilities/run.py --out "$(mktemp -d)"
```

脚本默认使用 `target/debug/agent-general`，可通过 `--bin` 指定其他路径。默认输出目录为 `evals/capabilities/.runs/latest`，也可通过 `--out` 指定。目录中包含 `summary.json`、`results.csv` 和 `raw/` 下的日志。任一适用任务失败时，退出码非零。如果同一目录下缺少 `agent-personal`，其任务会记为 `n/a`。

### 可选在线模型模式

```bash
python3 -B evals/capabilities/run.py --live-home /path/to/JEEVES_HOME
```

**此模式可能产生费用。** 请使用权限受限的专用测试账号。脚本会将 `general/config.json` 和 `general/auth.json` 复制到临时目录，使用真实模型检查技能范围、MCP 调用和会话召回。`--keep` 会保留这些副本和临时项目。请保护这些文件，并在分享前检查报告。

## 当前实现边界

- [指令加载](../../hosts/local/src/general/instructions.rs)按名称排序，列出位置和最多 200 字符的描述。检查 `SKILL.md` 开头 8 KiB 的单行描述或标题。受信项目的 `.jeeves/skills`、`.agents/skills` 依次优先于同名全局技能。测试只信任自己的临时项目。
- 原生模式列出已配置的 MCP 服务。模型通过 `bash` 调用 `agent-general mcp tools` 和 `agent-general mcp call`。原生 Shell 权限与项目信任分别管理。隔离模式见[本地运行](../../docs/local-execution.zh.md)。
- General 管理会话历史、压缩、恢复和上下文编辑。Personal 独立管理持久化偏好。
