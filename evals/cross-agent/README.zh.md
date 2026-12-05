# 跨 agent 基准

Jeeves、opencode、Hermes、DeepSeek Harness 和 pi 使用同一个模型完成同一批任务。
默认运行五个 agent，需要把 `opencode`、`hermes`、`dsh` 和 `pi` 放到 `PATH`。
Hermes 版本须支持 `chat --safe-mode --format stream-json`，DeepSeek Harness 版本须支持
headless JSON 输出和内置 `dsh-llm-pi-ai` 的 OpenAI Completions 路由。
详见[评测指南](../../docs/internals/08-quality.zh.md#跨-agent-基准)。

```sh
DEEPSEEK_API_KEY=... just bench-agents \
  --base-url https://api.deepseek.com --model deepseek-v4-pro --key-env DEEPSEEK_API_KEY
```

常用参数包括 `--agents jeeves,pi`、`--tasks fix-off-by-one,csv-report`、`--repeats 5`、
`--timeout 600`、`--jobs 3` 和 `--keep`（保留工作目录）。用
`--level hard`、`--level basic` 或 `--level all` 选择难度。

`--jeeves-acceptance-stop` 让 Runtime 在现有判分器通过稳定的工作区快照后结束编码回合。
独立的 macOS 沙箱执行判分器，只在工具批次完成后私下返回通过或失败。基准结束后仍独立判分。
私有检查耗时写在 `acceptance.jsonl` 中，模型 trace 只记录模型请求。

用 `--suite coding` 运行原代码任务集，`--suite deep-research` 运行冻结资料包研究，
`--suite all`（默认）运行两组。研究任务交付 `findings.json`，包含逐项状态、值和原文引文。
判分器根据原始资料包检查必要证据。八题覆盖时点政策、观察性比率和溯源、合同抵扣、试验证据和队列重叠、跨时区事件还原、
资料中的误导指令、双语验收规则，以及长台账对账。资料包均为虚构，用于评估固定资料范围内的研究能力。

研究模型运行使用 macOS 进程沙箱，只授予临时运行目录、系统工具链、选定 agent 可执行文件与本机模型代理。
专用 agent 安装的其他运行时文件可重复用 `--research-toolchain <path>` 只读授予。不支持该沙箱的平台会拒绝启动研究运行。
Jeeves 还通过 `turn/start` 获得精确的本地资料授权与一个产物路径。Runtime 在写入审批前对照授权快照
核验引文，失败引文最多修复一次。报告单列修复请求以及提供方上报的输入和输出 token。
证据覆盖检查在 trace 中标记为 `[Jeeves evidence coverage]`，计入总请求和 token。判分器和答案位于 agent 进程外。
Jeeves 默认使用 Runtime 的工具加载策略。`--jeeves-tool-policy eager` 可作完整 schema 对照；`--jeeves-soul PATH` 可为隔离的 Runtime 指定系统角色文本，题面和判分器仍使用原文件。
用 `--jeeves-foreground-timeout SECONDS` 可测试更短的前台命令时限。

新增任务时，在 `tasks/<name>/` 下添加 `prompt.md`、`check.sh` 和起始文件目录 `files/`。
可选文件有 `setup.sh`（在工作目录中运行）、`meta.json`（例如 `{"level": "hard", "suite": "deep-research"}`，
默认是 `basic` 和 `coding`）
和参考解 `solution/`（覆盖文件后再执行可选的 `solution/apply.sh`）。检查任务可运行以下命令，
无需 agent 或密钥。

```sh
python3 evals/cross-agent/run.py --self-test
```

原始文件通过检查或参考解未通过检查时，自检返回失败。

## 跟踪记录

每次运行都经本地代理。`logs/<run>/requests.jsonl` 记录模型请求体及回复。代理在内存中保存
上游密钥，使用每次运行独立的凭证验证 agent。`report.md` 包含提供方上报的输入 token 和计量覆盖率。
用以下命令查看每次运行的工具序列。

```sh
python3 evals/cross-agent/analyze.py cross-agent-results/<time>
```

在进程环境中提供 `DEEPSEEK_API_KEY`，运行 `python3 evals/cross-agent/assistant_policy.py --out <新目录>` 可以对照 Jeeves 的两种工具策略。五题分别考查公开来源取证、写入记忆、查询任务、查询日程和按语义选读技能。两组使用同一二进制，每题各跑三次，每次使用新的 Runtime 状态。网页题访问公网，其余题检查实际读取或持久状态。结果记录模型请求、工具调用、模型端 token 和仅用于发现工具的轮数。

复杂题组选用 `--tasks dispatch-replan,research-transfer-cutoff`。在相同模型凭据下运行 `python3 evals/cross-agent/revised_handover.py --binary target/debug/jeeves --out <新目录>`，可以检验进行中的助手交班更正。两种策略各跑三段独立的双轮对话，读取真实任务、日程和技能记录。测试端拒绝审批请求，每轮后检查受保护的记录、工作区和发件箱。另选新目录并加 `--restart-between-turns` 可单独测重启恢复。

## 配对交班交付

用 `cargo build --locked -p jeeves-cli` 构建并导出 `DEEPSEEK_API_KEY`。按顺序填写运行时每百万 token 的美元单价，依次为输入缓存命中、输入缓存未命中、输出。

```sh
python3 evals/cross-agent/handover_baseline.py --binary target/debug/jeeves --out cross-agent-results/handover-new --rates HIT MISS OUTPUT
python3 evals/cross-agent/handover_baseline.py --analyze cross-agent-results/handover-new
```

默认做六对实验，每对复制同一组原始业务记录，交替两组的运行顺序。前置组一次收到经过核验的初版交班单和修订要求。全程组须先自行交付初版，再在同一主聊接收修订。两组均须在修订轮读取对应任务和日程，提交完全匹配的 JSON，封签允许沿用。每组每次执行上限均为 16 次模型请求、单次输出 2,048 token、全程 300 秒。终版交付允许修正初稿，另统计全部检查点均通过的次数，每轮结束后核验受保护状态。

`protocol.json` 记录二进制、模型、价格与限额。`summary.json` 用全部尝试的模型费除以成功交付数，并记录首次失败的检查点，以及证据齐备后首次调用其他工具的位置。后者用于诊断额外开销。离线分析会核对修订轮的实际读取记录，并用原始请求轨迹复算用量。

`post_evidence_tool_calls` 逐个统计模型收到全部所需凭据后提议的工具调用，包括重复读取和被审批拒绝的调用。最后一项凭据返回前发出的并行调用另计。运行 `python3 evals/cross-agent/evidence_gap.py --binary target/debug/jeeves --out <新目录>` 可单独验证证据不足的情况。三个真实模型用例分别提供部分信息、已过期的初稿和缺失的签发记录，同时检查读取凭据和最终答复。
