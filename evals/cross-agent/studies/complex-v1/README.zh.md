# complex-v1 复杂编码任务对比

[English](README.md) · [统一标准](../../README.zh.md) · [gpt 结果](../../results/complex-v1/gpt-6.2-sol/results.csv) · [deepseek-flash 结果](../../results/complex-v1/deepseek-flash/results.csv) · [suite](../../suites/complex-v1/suite.json) · [gpt codex 探测](../../results/complex-v1/gpt-6.2-sol/codex_probe.json)

2026-12-18，在隔离 HOME、配置目录与独立 workspace 中，用同一模型 `gpt-6.2-sol`（OpenAI Responses API）对 Jeeves General、FreeHand、pi、opencode 执行六项更复杂的真实编码任务；本轮同时探测了 codex，但被上游鉴权阻塞。

## 范围与入口

| 产品 | 版本 | 本轮测试入口 | 状态 |
|---|---|---|---|
| Jeeves General | `0.1.0` | `agent-general -p PROMPT --json [--continue]` | available |
| FreeHand | `0.1.5` | `PYTHONPATH=src python3 -m freehand -p PROMPT --json [--continue]` | available |
| pi | `1.5.0` | `pi -p PROMPT --mode json [--continue]` | available |
| opencode | `v2.2.5` | `opencode run --standalone --auto --format json --model openai/gpt-6.2-sol [--continue]` | available |
| codex | `0.171.0` | `codex exec --json`（自定义 provider/API key 与 ChatGPT 登录态均探测） | blocked（见下） |

配置要点：FreeHand 显式 `--model gpt-6.2-sol`；pi 在隔离 `models.json` 添加 `gpt-6.2-sol`；opencode 通过隔离的 `opencode.json` 定义 `openai/gpt-6.2-sol`（1M 上下文/128K 输出）并设置 `baseURL=https://api.openai.com/v1`。

## 任务集

| 任务 | 复杂度与隐藏验收 |
|---|---|
| `refactor_validation` | 多文件重构：抽出共享校验模块、修复 `bool` 当整数缺陷；公开/隐藏边界用例、精确错误消息与 AST 静态检查无重复校验 |
| `billing_engine` | 计费事件状态机：幂等、冲突重复 ID、部分退款上限、布尔/非法金额、负余额；隐藏边界测试 |
| `invoicing` | 多模块计费 bug 修复：解析、半入取整、会员/优惠券/运费顺序、精确渲染；隐藏测试 |
| `todo_http` | 从 SPEC 从零实现 HTTP Todo 服务：CRUD、过滤、原子 PATCH、JSON 校验、原子持久化、重启恢复、并发 POST 唯一 ID |
| `kvstore_multiturn` | 3 轮续聊：TTL → 事务 batch 回滚/嵌套保护 → 原子 JSON 持久化 + compact；每轮后跑专项隐藏层测试 |
| `expr_interpreter` | 从零实现表达式语言解释器：优先级/结合性、短路、惰性三目、变量、错误、注释；禁止 eval/exec/compile/ast 的 AST 静态检查 |

所有夹具先由参考实现验证公开测试与隐藏测试全部通过，再用于真实模型对比；公开测试不被修改。

## 结果

### 正确性与耗时

| 任务 | Jeeves | FreeHand | pi | opencode | codex |
|---|---|---|---|---|---|
| `refactor_validation` | PASS 13.29s | PASS 19.75s | PASS 17.83s | PASS 23.06s | BLOCKED |
| `billing_engine` | PASS 12.88s | PASS 28.51s | PASS 17.28s | PASS 16.31s | BLOCKED |
| `invoicing` | PASS 22.20s | PASS 33.66s | PASS 19.84s | PASS 16.67s | BLOCKED |
| `todo_http` | PASS 36.56s | PASS 72.38s | PASS 34.27s | PASS 35.64s | BLOCKED |
| `kvstore_multiturn` | PASS 51.07s | PASS 83.54s | PASS 62.62s | PASS 60.15s | BLOCKED |
| `expr_interpreter` | PASS 37.66s | PASS 65.43s | PASS 43.59s | PASS 38.72s | BLOCKED |

四个可运行产品全部 6/6 通过；codex 六行记为 `blocked`，不进入通过率分母。

### 调用、Token 与成本

| 产品 | 通过 | 总耗时 | 模型调用 | 工具调用 | 输入 token（规范化） | 输出 token | 上报成本 USD |
|---|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 6/6 | 173.66s | 31 | 23 | 68,255 | 11,302 | N/A |
| FreeHand | 6/6 | 303.27s | 33 | 25 | 114,712 | 18,752 | 0.316512 |
| pi | 6/6 | 195.43s | 38 | 52 | 118,654 | 11,793 | N/A |
| opencode | 6/6 | 190.55s | 37 | 52 | 263,665 | 11,312 | 0.373527 |

口径：`输入（规范化）`对 pi/opencode 为 `input + cache_read + cache_write`（pi: `114 + 88,608 + 29,932`；opencode: `85,036 + 138,506 + 40,123`），Jeeves/FreeHand 为产品上报输入（FreeHand 另上报 `cache_read_tokens` 62,267，不重复计入本列）；Jeeves CLI 不返回 cost，pi 自定义模型未配置价格，成本留空。

## 发现

- 正确性没有拉开差距：四方均 6/6，包含严格隐藏测试与 AST 检查；当前 `gpt-6.2-sol` 能稳定完成多文件重构、HTTP 服务、状态机、三轮迭代和禁止 eval 的解释器。差异集中在效率与 token/成本。
- Jeeves 总耗时最短（173.66s）、规范化输入 token 最低（68,255，约为 opencode 的 1/3.9、pi/FreeHand 的约 60%）、模型调用 31 次与工具调用 23 次最少；在重构、状态机、多轮迭代、解释器四项最快。
- FreeHand 总耗时最慢（303.27s，6 项中 5 项最慢；`refactor_validation` 为 19.75s，排第三），输出 token 18,752 最高（更冗长）；上报成本约 `$0.3165`。
- pi 模型调用 38 次、工具调用 52 次，为四方最多之一；输入 token 118,654；耗时 195.43s 居中；`todo_http` 单项最快（34.27s）。
- opencode 耗时 190.55s 与 pi/Jeeves 接近，但提示开销最大：规范化输入 token 263,665（约为 pi 的 2.2 倍、Jeeves 的 3.9 倍），上报成本 `$0.3735` 最高；`invoicing` 单项最快（16.67s），工具调用 52 次与 pi 相同。

## deepseek-flash 复测

2026-12-18 在相同六项复杂任务、隔离环境与真实入口下，用 `deepseek-flash`（DeepSeek-V4.1-Flash）复跑全部产品，并成功接入 codex（自定义 `model_providers.deepseek`，`base_url=https://api.deepseek.com`，`wire_api=responses`）。Jeeves、FreeHand、pi、codex 均 6/6，opencode 5/6：`todo_http` 公开测试通过但隐藏测试失败——其 `POST /todos` 接受了规范禁止的未知字段 `done`（期望 400）。

| 任务 | Jeeves | FreeHand | pi | opencode | codex |
|---|---|---|---|---|---|
| `refactor_validation` | PASS 6.11s | PASS 5.24s | PASS 7.94s | PASS 7.73s | PASS 28.77s |
| `billing_engine` | PASS 9.84s | PASS 10.33s | PASS 7.93s | PASS 11.86s | PASS 30.75s |
| `invoicing` | PASS 6.80s | PASS 4.71s | PASS 5.59s | PASS 5.85s | PASS 21.45s |
| `todo_http` | PASS 22.98s | PASS 13.93s | PASS 14.45s | FAIL 18.20s | PASS 101.94s |
| `kvstore_multiturn` | PASS 51.14s | PASS 65.94s | PASS 26.66s | PASS 40.74s | PASS 136.62s |
| `expr_interpreter` | PASS 12.48s | PASS 19.74s | PASS 9.30s | PASS 13.50s | PASS 63.28s |

| 产品 | 通过 | 总耗时 | 模型调用 | 工具调用 | 输入 token（规范化） | 输出 token | 上报成本 USD |
|---|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 6/6 | 109.35s | 39 | 33 | 204,033 | 29,441 | N/A |
| FreeHand | 6/6 | 119.89s | 33 | 25 | 212,571 | 31,524 | N/A（模型无价格元数据） |
| pi | 6/6 | 71.87s | 31 | 32 | 130,440 | 18,259 | 0.029056 |
| opencode | 5/6 | 97.88s | 37 | 58 | 346,467 | 25,633 | 0.023603 |
| codex | 6/6 | 382.81s | 69* | 61 | 1,291,780 | 114,627 | N/A |

说明：* codex JSON 事件只暴露 turn 级用量，`model_calls` 按“已完成工具项 + 最终 agent_message”推导；codex `input_tokens` 包含缓存输入作为子集（其中缓存读取 1,259,136），不再重复相加。pi/opencode 规范化输入为 `raw input + cache_read + cache_write`；FreeHand/Jeeves 为产品上报输入。FreeHand 的 `deepseek-flash` 无价格条目，原始 `cost_usd=0.0` 记作 N/A；Jeeves/Codex 不上报成本。完整逐题指标见 `../../results/complex-v1/deepseek-flash/`。

对比同套件的 `gpt-6.2-sol` 轮次：DeepSeek 下 Jeeves/FreeHand/pi/opencode 的墙钟耗时均明显更短（如 pi 71.87s vs 195.43s），但 Jeeves 输入 token 更高（204,033 vs 68,255）；codex 从 gpt 轮的 `blocked` 变为可运行并通过 6/6，但耗时与 token 显著高于其他产品（382.81s、1,291,780 输入、114,627 输出）。opencode 出现本轮唯一隐藏失败（`POST /todos` 未拒绝未知字段 `done`）。

## codex 阻塞探测（gpt-6.2-sol 轮次）

- **API key / BYOK**：在隔离 `CODEX_HOME` 配置自定义 Responses provider（`base_url=https://api.openai.com/v1`、`env_key=OPENAI_API_KEY`、模型 `gpt-6.2-sol`）后运行 `codex exec --json`，返回 `codex_byok_restricted_by_api_credit_promo`：该组织因参加 ChatGPT 订阅的 monthly API Credits benefit，不能用于 Codex usage，需要 Organization Owner 取消该 benefit。
- **ChatGPT 登录态**：将 `~/.codex/auth.json` 临时复制到隔离 `CODEX_HOME` 后登录状态正常，但返回 `You’ve hit your usage limit ... try again at Dec 19th, 2026 12:31 PM.`。
- 两次探测均在模型请求阶段失败，未产生可评分任务结果；临时 auth 副本、临时目录和测试 key 文件均已删除，脱敏错误记录见 `../../results/complex-v1/gpt-6.2-sol/codex_probe.json`。恢复方式：更换不受 BYOK 策略限制的 API key、取消该 benefit，或等待/切换有额度的 ChatGPT 账号后重跑。在 `deepseek-flash` 轮次中，codex 已通过 DeepSeek Responses provider 正常运行并 6/6 通过（见上文复测）。

## 说明与限制

- 每个产品×任务单次运行；延迟与 token 差异为方向性参考，存在模型采样与网络波动。
- 初跑 opencode 时发现 harness 未同步子进程 `PWD`，opencode 按 `PWD` 把项目根识别为顶层夹具目录，导致两个任务改错位置；修复 harness（同步 `PWD` 为 workspace）、恢复夹具并统一重跑四个产品的全部六项任务后归档，本报告所有成绩均来自修复后的统一口径。
- 沙箱内 opencode 的 `session list` 曾因 `ps` 的 `EPERM` 失败，但本报告所用 `run --standalone`、`--continue` 均正常。
- 未覆盖超长上下文/压缩、图片输入、真实网络故障、多用户并发、桌面外壳等。

## 数据与复跑

- 归一化结果：`../../results/complex-v1/gpt-6.2-sol/` 与 `../../results/complex-v1/deepseek-flash/` 下的 `summary.json`、`results.csv`；gpt 轮 codex 探测见 `../../results/complex-v1/gpt-6.2-sol/codex_probe.json`。
- 题面与冻结夹具：`../../suites/complex-v1/`（`suite.json`、`manifest.jsonl`、`lock.json`、`fixtures/`、`hidden/`）。
- 复跑：gpt-6.2-sol 用 `python3 -B evals/cross-agent/run.py --suite complex-v1 --products jeeves,freehand,pi,opencode`（`OPENAI_API_KEY`）；deepseek-flash 用 `--model deepseek-flash --products jeeves,freehand,pi,opencode,codex`（`DEEPSEEK_API_KEY`）。
- 离线校验：`python3 -B evals/cross-agent/bench.py validate`。
