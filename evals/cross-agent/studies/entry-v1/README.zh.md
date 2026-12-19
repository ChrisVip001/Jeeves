# entry-v1 真实入口对比测试

[English](README.md) · [统一标准](../../README.zh.md) · [gpt 结果](../../results/entry-v1/gpt-6.2-sol/results.csv) · [deepseek-flash 结果](../../results/entry-v1/deepseek-flash/results.csv) · [suite](../../suites/entry-v1/suite.json)

2026-12-18，在隔离 HOME、配置目录与独立 workspace 中，用同一模型 `gpt-6.2-sol`（OpenAI Responses API）对 Jeeves General、FreeHand、pi 的真实用户入口做基线对比。本轮是两轮归档中的第一轮（入口覆盖基线），未包含当时尚未加入的 opencode/codex。

## 范围与入口

| 产品 | 版本 | 本轮测试入口 |
|---|---|---|
| Jeeves General | `0.1.0` | `agent-general -p PROMPT --json [--continue]`、TUI、Web、ACP、MCP、sessions/status/stats/skills/doctor |
| FreeHand | `0.1.5` | `PYTHONPATH=src python3 -m freehand -p PROMPT --json [--continue]`、TUI、Web、ACP、MCP、sessions/status/stats/skills/doctor |
| pi | `1.5.0` | `pi -p PROMPT --mode json [--continue]`、TUI、RPC stdio、原生 MCP、`--session/--fork/--export`、auth check/--list-models |

配置要点：FreeHand 默认模型是 `gpt-6.1-sol`，必须显式 `--model gpt-6.2-sol`；pi 通过隔离 `PI_CODING_AGENT_DIR/models.json` 添加 `gpt-6.2-sol`；Jeeves 默认即 `gpt-6.2-sol`。

## 任务集

| 任务 | 判分要点 | 适用性 |
|---|---|---|
| `version` | 版本命令退出码与版本号 | 三方 |
| `qa_grounded` | 仓库问答精确输出 `PORT=8472; HANDLER=health` | 三方 |
| `fix_bug` | 公开测试 + 隐藏定价边界 + 测试文件未改 | 三方 |
| `feature_script` | 生成脚本/产物 + 隐藏 CSV 运行 | 三方 |
| `continue_session` | 两轮 `-c` 续聊，最终 `notes.txt` 精确内容 | 三方 |
| `sessions_cli` | 列出/导出/resume/fork 并回忆会话 token | 三方 |
| `mcp_entry` | MCP CLI 管理 + 模型真实取到 `STG-4471` | 三方 |
| `acp_entry` | ACP v1 initialize/session/new/prompt 并创建文件 | Jeeves/FreeHand（pi n/a） |
| `web_entry` | 本地 Web 启动、鉴权、真实模型回合并创建文件 | Jeeves/FreeHand（pi n/a） |
| `rpc_entry` | JSON-RPC stdio prompt 并创建文件 | pi（Jeeves/FreeHand n/a） |
| `tui_entry` | PTY 交互 TUI 首条消息并创建文件 | 三方 |
| `local_cli` | status/sessions/stats/skills/doctor 等本地入口 | 三方 |

## 结果

### 正确性与耗时

| 任务 | Jeeves | FreeHand | pi |
|---|---|---|---|
| `version` | PASS 0.02s | PASS 0.17s | PASS 0.18s |
| `qa_grounded` | PASS 4.03s | PASS 4.55s | PASS 4.10s |
| `fix_bug` | PASS 6.31s | PASS 10.33s | PASS 8.98s |
| `feature_script` | PASS 6.34s | PASS 6.24s | PASS 10.98s |
| `continue_session` | PASS 10.74s | PASS 10.00s | PASS 9.13s |
| `sessions_cli` | PASS 3.69s | PASS 4.60s | PASS 4.26s |
| `mcp_entry` | PASS 5.85s | PASS 9.82s | PASS 6.97s |
| `acp_entry` | PASS 3.81s | PASS 6.54s | n/a |
| `web_entry` | PASS 3.53s | PASS 7.10s | n/a |
| `rpc_entry` | n/a | n/a | PASS 3.41s |
| `tui_entry` | PASS 4.51s | PASS 6.39s | PASS 2.74s |
| `local_cli` | PASS 0.07s | PASS 0.83s | PASS 0.67s |

适用检查：Jeeves 11/11（模型驱动 9/9，rpc n/a），FreeHand 11/11（模型驱动 9/9，rpc n/a），pi 10/10（模型驱动 8/8，acp/web n/a）。所有适用任务均通过。

### 调用、Token 与成本

| 产品 | 通过（适用） | 总耗时 | 模型驱动耗时 | 模型调用 | 工具调用 | 输入 token（规范化） | 输出 token | 上报成本 USD |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 11/11 | 48.90s | 48.81s | 17 | 10 | 8,983 | 832 | N/A |
| FreeHand | 11/11 | 66.57s | 65.57s | 17 | 10 | 18,106 | 796 | 0.045323 |
| pi | 10/10 | 51.42s | 50.57s | 24 | 18 | 35,278 | 829 | N/A |

说明：模型调用/工具调用/token 合计来自结构化记录用量的 6 项任务（`qa_grounded`、`fix_bug`、`feature_script`、`continue_session`、`sessions_cli`、`mcp_entry`）；`acp_entry`、`web_entry`、`rpc_entry`、`tui_entry` 只记录墙钟与检查结果。pi 的规范化输入由 `input 72 + cache_read 25,629 + cache_write 9,577` 组成；Jeeves/FreeHand 为产品上报输入（FreeHand 本轮 `cached_tokens=0`）。

## 发现

- 真实入口稳定性：三方的 CLI、TUI、会话、MCP 以及各自提供的 ACP/Web/RPC 入口都可用，且都能完成真实文件创建/工具调用类任务。
- 效率：Jeeves 总耗时最短（48.90s），输入 token 最少（8,983，约为 FreeHand 的一半、pi 的 1/4）；FreeHand 与 Jeeves 模型调用/工具调用数相同（17/10），但耗时多 17.7s、输入 token 约为其 2 倍，并上报约 `$0.0453` 成本；pi 调用 24 次、工具调用 18 次，输入 token 35,278，但耗时 51.42s 接近 Jeeves。
- 入口形态差异：Jeeves/FreeHand 提供 Web 与 ACP；pi 提供 RPC stdio 与原生 MCP（Jeeves/FreeHand 让模型在 bash 中调用自家 `mcp call` CLI），无独立 Web/ACP。FreeHand Web 需要先信任目录再创建会话；Jeeves Web 使用 SSE 流；pi 的会话导出是内嵌 base64 会话数据的自包含 HTML。
- 会话/resume/fork：三方都通过真实会话命令或参数恢复上下文并正确回忆 token；Jeeves/FreeHand 的 JSON result 用量是会话累计值，已在存档中换算为本次调用增量。

## deepseek-flash 复测

2026-12-18 在相同夹具、隔离环境与真实入口下，用 `deepseek-flash`（DeepSeek-V4.1-Flash）复跑本轮三产品；Jeeves 使用 `--provider deepseek --model deepseek-flash`，FreeHand 使用 `openai-chat` + `https://api.deepseek.com`（并在隔离配置中设为 ACP/Web/TUI 默认），pi 使用内置 `deepseek` provider。三产品适用检查全部通过（Jeeves 11/11、FreeHand 11/11、pi 10/10；pi 的 ACP/Web 仍为 n/a）。

| 产品 | 通过（适用） | 总耗时 | 模型驱动耗时 | 模型调用 | 工具调用 | 输入 token（规范化） | 输出 token | 上报成本 USD |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 11/11 | 18.97s | 18.89s | 21 | 14 | 19,037 | 1,186 | N/A |
| FreeHand | 11/11 | 29.82s | 29.20s | 20 | 13 | 30,930 | 2,014 | N/A（模型无价格元数据，原始 0.0 不计为免费） |
| pi | 10/10 | 21.19s | 20.36s | 24 | 18 | 48,862 | 1,649 | 0.005611 |

pi 的规范化输入为 `raw 11,358 + cache_read 37,504`；FreeHand 另上报 `cache_read_tokens 22,400`（不与输入列重复累加）。逐题耗时与指标见 `../../results/entry-v1/deepseek-flash/results.csv` 与 `summary.json`；本轮 FreeHand 会话配置已核验为 `openai-chat` / `deepseek-flash` / `https://api.deepseek.com`。

## 说明与限制

- 每个产品×任务单次运行，延迟与 token 为方向性参考；pi 的成本字段因自定义模型未配置价格而留空，Jeeves CLI 不返回成本。
- 入口任务中模型驱动的 `acp_entry`/`web_entry`/`tui_entry` 等未统一记录 token 用量，仅记录耗时与结果检查。
- 本轮未包含 opencode 与 codex：opencode 在第二轮加入；codex 在第二轮探测但因上游鉴权阻塞。
- 测试 key 与临时凭据未提交，原始日志未入库。

## 数据与复跑

- 归一化结果：`../../results/entry-v1/gpt-6.2-sol/summary.json`、`../../results/entry-v1/gpt-6.2-sol/results.csv` 与 `../../results/entry-v1/deepseek-flash/summary.json`、`../../results/entry-v1/deepseek-flash/results.csv`（标准见 `../../standard.json`）。
- 题面与冻结夹具：`../../suites/entry-v1/`（`suite.json`、`manifest.jsonl`、`lock.json`、`fixtures/`、`hidden/`）。
- 复跑：`python3 -B evals/cross-agent/run.py --suite entry-v1 --products jeeves,freehand,pi`（gpt-6.2-sol，`OPENAI_API_KEY`），或加上 `--model deepseek-flash`（`DEEPSEEK_API_KEY`）。
- 离线校验：`python3 -B evals/cross-agent/bench.py validate`。
