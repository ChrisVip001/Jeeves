# 跨 Agent 评测标准

[English](README.md)

本目录是 `evals/cross-agent/` 的统一 Agent 评测标准（`cross-agent-bench-v1`）和归档入口。冻结的 v1 题集（`manifest.jsonl`、`public.jsonl`、`v1.lock.json`）保持原样；新增标准把两轮真实入口对比测试的夹具、隐藏验收、结果数据与结论报告放进同一套可校验结构。

## 回归与泛化分开报告

[DeepSeek Flash 六题基线](studies/flash-paired-20261221/README.zh.md)固定 2026-12-21 四组 CLI 的 24 个试次。后续以 `jeeves-after` 为对照，按相同条件核对交付、请求、工具启动、Token 和耗时。

[P0 到 P3 候选实测](studies/flash-p0-p3-20261221/README.zh.md)分别报告六题、固定四题、中间修改的独立验收与离线启动开销。继续以上述基线为准。

[Harness 回归](studies/harness-v1/README.zh.md)比较新版 Jeeves 工作台和历史组合版，提供逐题与逐请求数据、运行摘要和独立验收结果。

[Jeeves 工作台命令行六题回归](studies/reliability/README.zh.md) 包含逐题用量、读写轨迹、独立验收和离线性能数据。

参与过调参、提示词修改、轨迹分析或修复验证的题一律归入回归集，包括六道公开仓库题和 [optimization-v2](studies/optimization-v2/README.zh.md) 的专项题。已有的冻结清单和历史成绩原样保留。

泛化集须在开发前独立冻结，记录题目、环境和判分器指纹。开发阶段不能查看题目内容或逐步轨迹。题目一经用于诊断，后续只做回归。分别报告两组的样本量、通过率、费用和阻断原因。未跑泛化集时明确标注未测。默认关闭额外技能，带技能的实验单列。

## 目录结构

```text
evals/cross-agent/
  standard.json                  # 标准版本、状态枚举、结果列与指标定义
  bench.py                       # 离线校验、冻结 manifest/lock、统计与结果标准化
  run.py                         # 统一运行入口（调用 suite runner 并写出标准 JSON/CSV）
  suites/<suite-id>/             # 冻结题目：suite.json、manifest.jsonl、lock.json、fixtures/、hidden/、assets/
  results/<suite-id>/<model>/    # summary.json、results.csv（gpt-6.2-sol complex-v1 另含 codex_probe.json）
  studies/<suite-id>/            # README.md / README.zh.md 结论报告
  harness/                       # 两套可复跑 runner：entry_v1.py、complex_v1.py
  manifest.jsonl, public.jsonl, v1.lock.json   # 既有冻结 v1 题集，不改动
```

- [统一标准 JSON](standard.json)
- [entry-v1 题集](suites/entry-v1/suite.json) · [清单](suites/entry-v1/manifest.jsonl) · [报告](studies/entry-v1/README.zh.md) · [gpt-6.2-sol 结果](results/entry-v1/gpt-6.2-sol/results.csv) · [deepseek-flash 结果](results/entry-v1/deepseek-flash/results.csv)
- [complex-v1 题集](suites/complex-v1/suite.json) · [清单](suites/complex-v1/manifest.jsonl) · [报告](studies/complex-v1/README.zh.md) · [gpt-6.2-sol 结果](results/complex-v1/gpt-6.2-sol/results.csv) · [deepseek-flash 结果](results/complex-v1/deepseek-flash/results.csv) · [gpt codex 探测](results/complex-v1/gpt-6.2-sol/codex_probe.json)
- [DeepSeek 上下文/推理优化报告](studies/optimization-v1/README.zh.md)
- [FreeHand Harbor 官方基准试点](studies/freehand-harbor-pilot/README.zh.md) · [逐次结果](studies/freehand-harbor-pilot/trials.csv)
- [官方 Harbor 难题正确率优化报告（optimization-v2）](studies/optimization-v2/README.zh.md) · [逐次结果](studies/optimization-v2/trials.csv)
- [Terminal-Bench 4 官方多题 GPT 覆盖测试](studies/harbor-tb4-gpt-multitask/README.zh.md) · [逐次结果](studies/harbor-tb4-gpt-multitask/trials.csv)

## 统一评测规则

1. **从真实用户入口开始**：Jeeves 用 `jeeves -p ... --json`，FreeHand 用 `python3 -m freehand -p ... --json`，pi 用 `pi -p ... --mode json`，opencode 用 `opencode run --standalone --auto --format json`；同时记录各自的 TUI/Web/ACP/RPC/MCP/会话等真实入口能力。不测试内部内核函数替代用户入口。
2. **同模型内对比与统一环境**：已归档 `gpt-6.2-sol`（OpenAI Responses，https://api.openai.com/v1）与 `deepseek-flash`（DeepSeek Chat Completions/Responses，https://api.deepseek.com）两组；每次运行内所有产品使用同一模型；每个产品使用隔离的 HOME、配置目录与独立 workspace，禁用宿主机缓存/技能污染；无法运行的产品单列为 `blocked`。
3. **客观独立判分**：任务含公开测试与隐藏验收（隐藏边界用例、期望文件/答案、协议事件、AST 检查等）；Agent 声称完成不算通过，且不得修改测试文件或仓库元数据。
4. **统一状态枚举**：`pass`（独立验收通过）、`fail`（验收失败）、`n/a`（该产品不提供此入口，不计入分母）、`blocked`（上游/环境阻塞，保留记录、不计入分母）。n/a 与 blocked 均不虚增通过率。
5. **可冻结与可校验**：每个 suite 的 `suite.json` 定义题目、提示词、夹具与预算；`bench.py freeze` 生成规范化的 `manifest.jsonl`（含每题 sha256）和 `lock.json`（锁定 suite 内所有文件）。任何题目改动必须重新冻结；冻结后的 `manifest.jsonl` / `lock.json` 与结果文件由 `bench.py validate` 离线校验。
6. **只提交脱敏记录**：不写入 API key、auth 副本、推理正文、原始命令/对话或完整日志；只保留结构化检查结果、指标和结论。运行产生的原始日志在本地忽略目录 `.runs/` 中。

## 结果模型与指标口径

标准结果字段固定为 `standard.json.result_columns`，每个 `product × task` 一行；`results.csv` 由 `summary.json` 派生，`summary.json` 保留逐项 `checks` 与每产品聚合 `aggregates`。

- `wall_s`：从启动真实入口到进程退出的墙钟时间，包含启动、模型等待与工具执行，不包含外部评分。
- `model_calls` / `tool_calls`：按产品 JSON 事件流或会话用量统计；Jeeves/FreeHand 的会话累计用量在续聊、resume、fork 时已换算为本次调用增量。
- `input_tokens_raw`：产品自身上报输入 token；`input_tokens_norm` 对 pi/opencode 汇总 `input + cache_read + cache_write`（它们拆分缓存输入），Jeeves/FreeHand 等于上报输入。
- `cost_usd`：产品上报的美元成本；Jeeves CLI 不上报、pi 自定义模型未配置价格时留空（`null`），不用 0 冒充免费。
- `passed` 仅在 `pass`/`fail` 时有值；`failed_checks` 列出未通过的检查名。

## 已归档的两轮测试

### 轮次一：entry-v1

2026-12-18 首轮真实入口基线，模型 `gpt-6.2-sol`。12 项任务覆盖版本、仓库问答、修 bug、脚本产物、多轮续聊、会话管理、MCP、ACP、Web、RPC、TUI 与本地管理命令；Jeeves、FreeHand、pi 分别适用 11/11、11/11、10/10（pi 的 ACP/Web 为 n/a，Jeeves/FreeHand 的 RPC 为 n/a）。三方适用检查全部通过。详见 [entry-v1 报告](studies/entry-v1/README.zh.md)。

### 轮次二：complex-v1

2026-12-18 复杂编码任务轮，模型 `gpt-6.2-sol`。6 项任务为多文件重构（含 AST 静态检查）、幂等计费状态机、多模块计费 bug 修复、从规格实现 HTTP Todo 服务、三轮 TTL/事务/持久化迭代、禁止 eval/compile/ast 的表达式解释器；Jeeves、FreeHand、pi、opencode 均 6/6 通过。详见 [complex-v1 报告](studies/complex-v1/README.zh.md)。

### deepseek-flash 复测

2026-12-18 用 `deepseek-flash`（DeepSeek-V4.1-Flash）复跑同一套 `entry-v1` 与 `complex-v1`。`entry-v1`：Jeeves 11/11、FreeHand 11/11、pi 10/10，全部适用项通过；`complex-v1`：Jeeves、FreeHand、pi、codex 均 6/6，opencode 5/6（`todo_http` 隐藏测试拒绝 `POST` 接受未知字段 `done`）。deepseek-flash 下 codex 可通过 DeepSeek Responses 端点正常运行并全部通过六项复杂任务（总耗时 382.81s、规范化输入 1,291,780 token，显著高于其他产品）。详见 [entry-v1 报告](studies/entry-v1/README.zh.md) 与 [complex-v1 报告](studies/complex-v1/README.zh.md)。

### codex 可用性

`codex-cli 0.171.0` 在 `gpt-6.2-sol` 轮次中两条鉴权路径均被上游阻塞：API key 返回 `codex_byok_restricted_by_api_credit_promo`（组织受 API Credits benefit 限制）；ChatGPT 登录态返回 usage limit 耗尽，因此 gpt 结果中 6 行标为 `blocked`，脱敏探测记录在 [gpt-6.2-sol/codex_probe.json](results/complex-v1/gpt-6.2-sol/codex_probe.json)。在 `deepseek-flash` 轮次中，codex 配置 DeepSeek 自定义 provider（Responses API）后可正常执行，6/6 通过。

## 复跑与离线校验

```bash
# 离线校验：冻结 v1、suite 锁、结果 CSV/JSON 与聚合一致性（不调用模型）
python3 -B evals/cross-agent/bench.py validate
python3 -B evals/cross-agent/bench.py stats

# 复跑（gpt 需要 OPENAI_API_KEY；deepseek 需要 DEEPSEEK_API_KEY；也可写入 JEEVES_EVAL_KEY_FILE）
python3 -B evals/cross-agent/run.py --suite complex-v1 --products jeeves,freehand,pi,opencode
python3 -B evals/cross-agent/run.py --suite entry-v1 --products jeeves,freehand,pi
python3 -B evals/cross-agent/run.py --suite complex-v1 --model deepseek-flash --products jeeves,freehand,pi,opencode,codex

# 修改 suite 后重新冻结
python3 -B evals/cross-agent/bench.py freeze <suite-id>
```

## 与冻结 v1 题集的关系

根目录下的 `manifest.jsonl`、`public.jsonl`、`v1.lock.json` 是原有冻结评测语料，保持不可变；`bench.py validate` 会校验其 sha256。新增的 `suites/`、`results/`、`studies/` 与 v1 并行维护，使用独立的 `manifest.jsonl`/`lock.json` 和统一的 `standard.json` 结果 schema，不改变原 v1 语义。
