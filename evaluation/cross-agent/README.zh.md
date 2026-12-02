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

用 `--suite coding` 运行原代码任务集，`--suite deep-research` 运行冻结资料包研究，
`--suite all`（默认）运行两组。研究任务交付 `findings.json`，包含逐项状态、值和原文引文。
判分器根据原始资料包检查必要证据。两个用例分别考查指定时点的政策适用，以及比率、因果归因和来源追溯。

验收来源隔离时，在只能接触这份资料包的临时客体系统中运行。文件判分验证交付的结论，通过工具 trace 核对包外读取。

新增任务时，在 `tasks/<name>/` 下添加 `prompt.md`、`check.sh` 和起始文件目录 `files/`。
可选文件有 `setup.sh`（在工作目录中运行）、`meta.json`（例如 `{"level": "hard", "suite": "deep-research"}`，
默认是 `basic` 和 `coding`）
和参考解 `solution/`（覆盖文件后再执行可选的 `solution/apply.sh`）。检查任务可运行以下命令，
无需 agent 或密钥。

```sh
python3 evaluation/cross-agent/run.py --self-test
```

原始文件通过检查或参考解未通过检查时，自检返回失败。

## 跟踪记录

每次运行都经本地代理。`logs/<run>/requests.jsonl` 记录模型请求体及回复。代理在内存中保存
上游密钥，使用每次运行独立的凭证验证 agent。`report.md` 包含提供方上报的输入 token 和计量覆盖率。
用以下命令查看每次运行的工具序列。

```sh
python3 evaluation/cross-agent/analyze.py cross-agent-results/<time>
```
