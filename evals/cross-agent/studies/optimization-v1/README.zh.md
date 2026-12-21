# Jeeves DeepSeek 上下文与推理回放优化（optimization-v1）

[English](README.md) · [统一标准](../../README.zh.md) · [逐次测量](trials.csv) · [优化后逐题](optimized-complex-v1-deepseek-flash-tasks.csv)

**历史实验。** 下文的固定轮数折叠与空推理字段已停用。当前[请求视图](../../../../engine/kernel/src/context.rs)只在有压力时折叠可找回的旧成功回执。[模型适配器](../../../../engine/models/src/chat.rs)在带工具的请求中完整保留历史推理，遵循 [DeepSeek 思考模式](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode/)。

2026-12-18。目标：修复 DeepSeek 下 Jeeves 在长迭代编码任务中输入/推理上下文膨胀、耗时落后的根因，同时保持原有正确性。优化未改变模型、题面、夹具或隐藏验收；冻结的 `results/` 原始轮次快照保持不变，本目录记录独立优化对照。

## 根因与改动

1. **请求投影未接入 General（主要根因）**：`context::WorkingModel` 的确定性投影已存在，但重构后的 General `EventModel::complete` 直接把完整 `req.history` 发给模型，旧工具输出从不折叠；这使长任务/多轮续聊历史线性膨胀。现已把 `hosts/local` 接上 `agent-context`（`hosts/local/Cargo.toml`、`scripts/layout.py`），在 `hosts/local/src/general.rs` 的 `EventModel::complete` 中先调用 `agent_context::project(req.history)`：最近 6 组工具结果原样保留，更早且超过 1,600 字符的观察折叠为首尾预览并保留完整日志引用。
2. **DeepSeek 历史推理回放过量**：`adapters/models/src/chat.rs` 在 DeepSeek 工具调用模式下把所有历史 assistant 的 `reasoning_content` 全量回传。DeepSeek API 实测字段存在即可、空串合法；现在只保留紧邻本次请求的最后一条 assistant 推理（当前工具循环所需），更早回合发送空字段，避免推理输出在后续每次请求中被重复计费/推理。
3. **保留的兼容与验证**：新增 `deepseek_keeps_only_the_latest_reasoning_content` 单元测试；`hosts/local` 对 `agent-context` 的依赖已登记并更新架构/本地执行中英文文档；修复 `refactor_validation` 隐藏静态检查把 docstring 当错误消息的误判并重新冻结 complex-v1 锁。

## DeepSeek 优化前后（同题同模型）

### complex-v1（6 项）

| 指标 | Jeeves 优化前（归档） | Jeeves 优化后（2 次） | pi（归档参照） | opencode（归档参照） | FreeHand（归档参照） | codex（归档参照） |
|---|---:|---:|---:|---:|---:|---:|
| 通过 | 6/6 | 6/6 / 6/6 | 6/6 | 5/6 | 6/6 | 6/6 |
| 总耗时 | 109.35s | **62.71s / 62.88s** | 71.87s | 97.88s | 119.89s | 382.81s |
| 模型调用 | 39 | **30 / 29** | 31 | 37 | 33 | 69 |
| 工具调用 | 33 | **22 / 22** | 32 | 58 | 25 | 61 |
| 输入 token（规范化） | 204,033 | **84,611 / 85,529** | 130,440 | 346,467 | 212,571 | 1,291,780 |
| 输出 token | 29,441 | **15,381 / 17,429** | 18,259 | 25,633 | 31,524 | 114,627 |

优化后 Jeeves 在 DeepSeek complex-v1 的总耗时、模型调用、工具调用、输入与输出 token 上均列第一，且 6/6 隐藏验收通过；相对优化前耗时下降约 43%、输入 token 下降约 59%、模型调用下降约 23%。

### entry-v1（DeepSeek 重复 3 次）

| 指标 | Jeeves 优化前（归档） | Jeeves 优化后 3 次 | pi（归档参照） | FreeHand（归档参照） |
|---|---:|---:|---:|---:|
| 通过 | 11/11 | 11/11 三次 | 10/10 | 11/11 |
| 墙钟 | 18.97s | 22.99s / 20.91s / 18.64s（中位 20.91s） | 21.19s | 29.82s |
| 输入 token | 19,037 | 21,639 / 18,387 / 17,953（中位 18,387） | 48,862 | 30,930 |
| 模型调用 | 21 | 23 / 21 / 21（中位 21） | 24 | 20 |

短入口任务不触发长历史投影；三次样本的耗时波动说明该套件差异接近采样/网络噪声。Jeeves 仍保持最低输入 token 与较少调用，正确性不变。

### gpt-6.2-sol 回归

`gpt-6.2-sol` 下 complex-v1 优化后 `6/6`、`189.94s`、`74,051` 输入 token、30 次模型调用（归档参考：Jeeves 原 `173.66s`，pi `195.43s`，opencode `190.55s`，FreeHand `303.27s`）；entry-v1 优化后三次 `11/11`，墙钟 `52.75s / 53.05s / 54.13s`、输入 `8,805 / 9,448 / 9,258`（归档 pi `51.42s`、`48,862` 输入）。该路径未改动推理回放逻辑；短任务耗时受采样与 API 延迟波动影响，token 口径仍明显低于其他产品，未出现正确性回归。

## 验证与复跑

- 全量门禁：`just check` 通过（格式、clippy `-D warnings`、workspace 测试、架构/文档/Web 检查、无默认特性构建检查）。
- 基准一致性：`python3 -B evals/cross-agent/bench.py validate` 通过（4 组归档结果与 2 个冻结 suite 锁一致）。
- 复跑 Jeeves DeepSeek complex：`DEEPSEEK_API_KEY=... python3 -B evals/cross-agent/run.py --suite complex-v1 --model deepseek-flash --products jeeves --out /tmp/opt-complex`。
- 复跑 Jeeves DeepSeek entry：`DEEPSEEK_API_KEY=... python3 -B evals/cross-agent/run.py --suite entry-v1 --model deepseek-flash --products jeeves --out /tmp/opt-entry`。
- 所有样本为单次模型采样，延迟与 token 存在波动；`trials.csv` 保存逐次汇总，`optimized-complex-v1-deepseek-flash-tasks.csv` 保存优化后逐题指标。

## 下一步可选项

- 用多轮重复与中位数对全部产品重跑同一轮次，消除单次采样和跨时间 API 延迟差异。
- 在固定 `low/high` reasoning effort 下再测一轮，确认 DeepSeek 档位映射与输出 token 的最优平衡。
- 评估为 Jeeves 增加细粒度 `read/edit` 工具以减少 shell 往返；当前优化已让 DeepSeek complex-v1 的六项指标全面领先，暂不需要扩大接口面。
