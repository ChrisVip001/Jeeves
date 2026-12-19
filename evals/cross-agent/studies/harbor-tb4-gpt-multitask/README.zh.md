# Terminal-Bench 4 官方多题 GPT 覆盖测试（harbor-tb4-gpt-multitask）

[English](README.md) · [统一标准](../../README.zh.md) · [逐次结果](trials.csv)

2026-12-19。目标：在更多真实 Harbor 官方题上测试 Jeeves，而不再只测 `foodstuff-beta-activity` 单题。本轮只用 `gpt-6.2-sol` 模型。

## 设置

- 题集：`harbor-framework/terminal-bench` 仓库 tag `v4.1.0`（`https://github.com/harbor-framework/terminal-bench`），与 Harbor 数据集 `terminal-bench/terminal-bench-cpu-only@4.1.0` 同源（平台下载 API 当时返回 500，因此改用官方仓库）。按 7 个类别抽取 14 道 `gpus=0` 的 CPU 题。
- 执行：Jeeves 真实 CLI 二进制（x86_64 `agent-general`）上传到官方容器，在 `/app` 运行 `agent-general -p <instruction> --json --provider openai-responses --model gpt-6.2-sol`；官方隐藏 verifier 独立判分。
- 预算：单题 Agent 上限 480.96s（`--agent-timeout-multiplier 0.0167`，远低于官方 8h），并发 3，环境构建超时 ×1.5；Docker VM 10 CPU / 8GB。
- 平台：本地启动必须设置 `DOCKER_DEFAULT_PLATFORM=linux/amd64`，否则 Harbor 在 Apple Silicon 上默认构建 arm64 容器，x86_64 二进制会报 Rosetta `failed to open elf at /lib64/ld-linux-x86-64.so.2`。

## 结果（有效完成 7 题：3 通过、2 失败、2 超时）

| 任务 | 类别 | 专家估计 (h) | Reward | 状态 | Agent 执行 | 模型调用 | 输入 token | 输出 token |
|---|---|---:|---:|---|---:|---:|---:|---:|
| `foodstuff-beta-activity` | Science | 1.5 | **1.0** | 通过 | 39.5s | 7 | 20,879 | 1,930 |
| `html-js-filter` | Security | 0.75 | **1.0** | 通过 | 262.6s | 7 | 37,875 | 15,942 |
| `intrastat-meldung` | Operations | 3.0 | **1.0** | 通过 | 411.5s | 78 | 2,985,674 | 14,852 |
| `bun-sourcemap-leak` | Software | 1.5 | 0.0 | 失败 | 193.8s | 19 | 136,643 | 10,824 |
| `cargo-flight-dispatch` | Operations | 2.5 | 0.0 | 失败 | 96.4s | 7 | 60,657 | 6,947 |
| `cad-model` | Hardware | 2.0 | 0.0 | AgentTimeoutError | 481.0s | N/A | N/A | N/A |
| `interleaved-vigenere` | Security | 2.0 | 0.0 | AgentTimeoutError | 481.0s | N/A | N/A | N/A |

未完成（GPT API 额度耗尽，无有效 Reward）：

| 任务 | 类别 | 专家估计 (h) | 状态 | 备注 |
|---|---|---:|---|---|
| `music-harmony` | Media | 1.0 | 额度耗尽中断 | 运行 128.0s 后模型调用返回 invalid response，重试首调用即 429 |
| `payments-pipeline-fix` | Software | 2.0 | 额度耗尽未开跑 | 首次模型调用即 429，无 Agent 有效执行 |
| `photonic-waveguide-routing` | Software | 0.75 | 额度耗尽未开跑 | 同上 |
| `production-planning` | Operations | 4.0 | 额度耗尽未开跑 | 同上 |
| `protein-autointerp-disulfide` | Science | 2.0 | 额度耗尽未开跑 | 同上 |
| `vpp-loss-divergence` | ML | 2.0 | 额度耗尽未开跑 | 同上 |
| `risk-scorer-replay` | ML | 4.0 | 额度耗尽未开跑 | 首次因适配器 chmod 问题失败（已修复）；重试时 429 |

## 阻塞：GPT API 余额耗尽

- 2026-12-19 19:28 UTC 起，OpenAI Responses API 返回 `HTTP 429 insufficient_quota / credit_balance_exhausted`（"You have no credits remaining"）。Jeeves 将流中的失败事件显示为 `the model returned an invalid response`。
- `intrastat-meldung` 单题消耗 2,985,674 输入 token（78 次模型调用），是本轮额度消耗的主要来源。
- 需要充值或更换 GPT API key 后，才能继续测剩余 7 题；复跑命令见下方。

## 改动与验证

- 修复 `evals/cross-agent/harness/harbor/jeeves_agent.py` 的非 root 容器兼容：上传后 `chmod +x` 改为 best-effort，并用 `test -x` 校验，允许 `USER nobody` 的任务运行。`risk-scorer-replay` 重试已通过 setup 并进入模型调用（随后被 429 阻塞）。
- 归档校验：`python3 -B evals/cross-agent/bench.py validate`、`python3 -B scripts/check_doc_links.py` 通过；新文件不含 key。

## 与 FreeHand 测试记录对比

### FreeHand 公开记录

- 来源：FreeHand 仓库 `README.zh-CN.md` / `README.md`（commit `3a712af`，2026-12-19 读取）、`docs/benchmarks.md`，以及本仓库已归档试点 [`freehand-harbor-pilot`](../freehand-harbor-pilot/README.zh.md)。
- FreeHand README 的 Terminal-Bench 4（63 题）汇总表：
  - 主力档 GPT-6-astra：FreeHand 57.1%（$3.34/题），Codex 54.6%（$6.13/题）。
  - 较低档模型行：GPT-6 Sol 下 FreeHand 29.2%、Codex 34.9%。README 只给标签“GPT-6 Sol”，没有该档逐题或成本记录；FreeHand 仓库元数据同时含 `gpt-6-sol` 与 `gpt-6.2-sol`，因此这一行只能作为同档参考，不保证与本次 `gpt-6.2-sol` 完全同 ID；它也不是 GPT-6-astra 的 57.1%。
  - 没有公开逐题记录可查；`docs/benchmarks.md` 只说明 Harbor 跑法。
- 精确同模型、同题的直接记录来自本仓库试点（`freehand-harbor-pilot/trials.csv`）：`foodstuff-beta-activity`、`gpt-6.2-sol` 下 FreeHand reward 0.0、Agent 执行 109.4s、输入 45,358、缓存 29,061、输出 5,046、成本 $0.444331，写出了错误答案。

### 对比

| 来源 | 模型 | 题数 | 通过/得分 | 95% 区间 | 单题成本 | 说明 |
|---|---|---:|---:|---|---|---|---|
| FreeHand README（TB4 63 题汇总） | GPT-6 Sol（同档参考） | 63 | 29.2% | 未公布 | 未公布 | 官方 8h 时限、全 63 题、逐题未知 |
| Jeeves 本轮有效完成 | `gpt-6.2-sol` | 7 | 3/7 = **42.9%** | 15.8%–75.0% | 见下（估算） | 480.96s 上限、类别抽样 7 题 |
| Jeeves 本轮把超时计为未解 | `gpt-6.2-sol` | 9 | 3/9 = 33.3% | 12.1%–64.6% | — | 2 个 `AgentTimeoutError` 计为未通过 |
| FreeHand README（主力档，不同模型） | GPT-6-astra | 63 | 57.1% | 未公布 | $3.34/题 | 非同模型，仅背景 |
| Jeeves 若把 7 个额度阻塞也计为未解 | `gpt-6.2-sol` | 14 | 3/14 = 21.4% | 7.6%–47.6% | — | 不是公平分母：7 题因 API 余额耗尽未能测试 |

- 点估计：有效完成口径 42.9% 对同档 FreeHand 29.2%（+13.7 个百分点）；但 n=7，单侧精确二项检验 `P(X≥3 | p=0.292)=0.335`，不显著，且这 14 题按类别与较轻构建挑选（排除了 freecad/playwright/torch 等重题），不能外推为领先全部 63 题。
- 同模型同题精确对照（`foodstuff-beta-activity`）：Jeeves 优化后 1.0、39.5s、输入 20,879 / 输出 1,930（按同价估算上限约 $0.31）对 FreeHand 0.0、109.4s、输入 45,358（含 29,061 缓存）/ 输出 5,046、$0.444331。这道题上 Jeeves 正确、更快、token 更少、估算成本更低。
- 成本/效率警示：按 FreeHand `docs/benchmarks.md` 的 flat 价格（$10/M 输入、$50/M 输出；Jeeves 不上报缓存折扣，故为上限估计），本轮有 token 数据的 5 题合计约 $34.94：`foodstuff-beta-activity` $0.305、`html-js-filter` $1.176、`intrastat-meldung` $30.599、`bun-sourcemap-leak` $1.908、`cargo-flight-dispatch` $0.954。`intrastat-meldung` 一题 2,985,674 输入 token 占绝大多数，使平均约 $6.99/题，高于 FreeHand GPT-6-astra 的 $3.34/题；两项超时任务 token 未记录。通过率点估计暂高不代表成本更优。
- 时间口径：本轮 Agent 执行为 39.5–481.0s（上限 480.96s）；FreeHand README 的 31.7 分钟/题是五个基准、主力模型的归一化均值，不能直接对比；同题对比为 39.5s 对 109.4s。

### 结论

- 用已完成结果看，Jeeves 在 7 题有效样本上 3/7（42.9%）通过，高于 FreeHand README 公开的同档 GPT-6 Sol 29.2% 点估计；但样本 n=7、非全 63 题且仍有 7 题被余额阻塞，统计上不显著；唯一同模型同题直接对照 `foodstuff-beta-activity` 上 Jeeves 1.0 对 FreeHand 0.0。
- FreeHand 主力模型 GPT-6-astra 的 57.1% 仍高于当前点估计；其 63 题全量且有 8h 预算，公开材料没有逐题记录，无法做严格逐题比较。
- 成本上 Jeeves 当前单题 token/成本方差大（`intrastat-meldung` 一题估算约 $30.6），是下一优先级；需充值补完剩余 7 题，并在全部 63 题上复测才能形成可比结论。

## 限制与复跑

1. 本轮仅 `gpt-6.2-sol` 一个模型；单题单样本；480.96s 上限远低于官方 8h，超时不等于题目不可解。
2. 不是完整 63 题 CPU-only 题集，也不是 FreeHand 946 题全量榜单；14 题为按类别抽取的样本，其中 7 题因额度阻断无有效结果。
3. 复跑剩余 7 题（充值后）：

```bash
DOCKER_DEFAULT_PLATFORM=linux/amd64 OPENAI_API_KEY="${OPENAI_API_KEY:?}" \
JEEVES_LINUX_BIN=/tmp/jeeves-linux-amd64-build/agent-general \
PYTHONPATH="$PWD/evals/cross-agent/harness/harbor" \
harbor run -p /tmp/tb4-repo/tasks -a jeeves_agent:JeevesAgent -m openai/gpt-6.2-sol \
-i music-harmony -i payments-pipeline-fix -i photonic-waveguide-routing -i production-planning \
-i protein-autointerp-disulfide -i vpp-loss-divergence -i risk-scorer-replay \
--agent-timeout-multiplier 0.0167 --environment-build-timeout-multiplier 1.5 --n-concurrent 3 \
--yes --jobs-dir /tmp/harbor-gpt-retry2 -q
```
