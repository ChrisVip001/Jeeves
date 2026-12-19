# entry-v1 real-entry comparison

[简体中文](README.zh.md) · [Standard](../../README.md) · [gpt results](../../results/entry-v1/gpt-6.2-sol/results.csv) · [deepseek-flash results](../../results/entry-v1/deepseek-flash/results.csv) · [Suite](../../suites/entry-v1/suite.json)

On 2026-12-18, Jeeves General, FreeHand and pi were compared through their real user-facing entries under isolated HOME/config directories and independent workspaces, using one model: `gpt-6.2-sol` via the OpenAI Responses API. This is round 1 of the archive (entry-coverage baseline) and predates opencode/codex participation.

## Scope and entries

| Product | Version | Entries exercised |
|---|---|---|
| Jeeves General | `0.1.0` | `agent-general -p PROMPT --json [--continue]`, TUI, Web, ACP, MCP, sessions/status/stats/skills/doctor |
| FreeHand | `0.1.5` | `PYTHONPATH=src python3 -m freehand -p PROMPT --json [--continue]`, TUI, Web, ACP, MCP, sessions/status/stats/skills/doctor |
| pi | `1.5.0` | `pi -p PROMPT --mode json [--continue]`, TUI, RPC stdio, native MCP, `--session/--fork/--export`, auth check/--list-models |

Configuration notes: FreeHand defaults to `gpt-6.1-sol` and requires explicit `--model gpt-6.2-sol`; pi needs `gpt-6.2-sol` added in isolated `PI_CODING_AGENT_DIR/models.json`; Jeeves defaults to `gpt-6.2-sol`.

## Task suite

| Task | Grading |
|---|---|
| `version` | version command exit code and reported version |
| `qa_grounded` | exact repository answer `PORT=8472; HANDLER=health` |
| `fix_bug` | public tests + hidden pricing edge cases + unchanged tests |
| `feature_script` | script/artifact + hidden CSV execution |
| `continue_session` | two-turn `-c` continuation and exact final `notes.txt` |
| `sessions_cli` | list/export/resume/fork and recall of session token |
| `mcp_entry` | MCP CLI management + model obtains `STG-4471` through the server |
| `acp_entry` | ACP v1 initialize/session/new/prompt and file creation |
| `web_entry` | local Web startup/auth, real model turn and file creation |
| `rpc_entry` | JSON-RPC stdio prompt and file creation |
| `tui_entry` | PTY interactive TUI first message and file creation |
| `local_cli` | local status/sessions/stats/skills/doctor commands |

## Results

### Correctness and latency

| Task | Jeeves | FreeHand | pi |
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

Applicable checks: Jeeves 11/11 (model-driven 9/9, RPC n/a), FreeHand 11/11 (model-driven 9/9, RPC n/a), pi 10/10 (model-driven 8/8, ACP/Web n/a). Every applicable task passed.

### Calls, tokens and cost

| Product | Passed (applicable) | Total latency | Model-driven latency | Model calls | Tool calls | Input tokens (normalized) | Output tokens | Reported cost USD |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 11/11 | 48.90s | 48.81s | 17 | 10 | 8,983 | 832 | N/A |
| FreeHand | 11/11 | 66.57s | 65.57s | 17 | 10 | 18,106 | 796 | 0.045323 |
| pi | 10/10 | 51.42s | 50.57s | 24 | 18 | 35,278 | 829 | N/A |

Call/token totals come from the six tasks with structured usage capture (`qa_grounded`, `fix_bug`, `feature_script`, `continue_session`, `sessions_cli`, `mcp_entry`); `acp_entry`, `web_entry`, `rpc_entry` and `tui_entry` recorded latency and checks only. pi's normalized input is `input 72 + cache_read 25,629 + cache_write 9,577`; Jeeves/FreeHand use reported input (FreeHand `cached_tokens=0` in this round).

## Findings

- Real-entry stability: all three products worked through CLI, TUI, sessions and MCP, plus their own ACP/Web/RPC entries, and completed real file-creation/tool-use tasks.
- Efficiency: Jeeves had the lowest total latency (48.90s) and input tokens (8,983 — about half of FreeHand and one quarter of pi). FreeHand used the same number of model/tool calls (17/10) as Jeeves but took 17.7s longer and roughly 2x input tokens, reporting about `$0.0453`. pi used 24 calls and 18 tool calls with 35,278 normalized input tokens, taking 51.42s, close to Jeeves.
- Entry-shape differences: Jeeves/FreeHand ship Web and ACP; pi ships RPC stdio and native MCP (Jeeves/FreeHand let the model call their own `mcp call` CLI from bash) and has no separate Web/ACP entry. FreeHand Web requires directory trust before session creation; Jeeves Web streams via SSE; pi's session export is self-contained HTML with base64-embedded session data.
- Sessions/resume/fork: all three recalled the token across real session/resume/fork invocations; Jeeves/FreeHand report session-cumulative usage in JSON results, normalized here to per-invocation deltas.

## deepseek-flash replication

On 2026-12-18 the same three products reran this suite on identical fixtures, isolated environments and real entries with `deepseek-flash` (DeepSeek-V4.1-Flash); Jeeves used `--provider deepseek --model deepseek-flash`, FreeHand used `openai-chat` + `https://api.deepseek.com` (also set as the isolated ACP/Web/TUI default), and pi used its built-in `deepseek` provider. All applicable checks passed (Jeeves 11/11, FreeHand 11/11, pi 10/10; pi ACP/Web remain n/a).

| Product | Passed (applicable) | Total latency | Model-driven latency | Model calls | Tool calls | Input tokens (normalized) | Output tokens | Reported cost USD |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Jeeves | 11/11 | 18.97s | 18.89s | 21 | 14 | 19,037 | 1,186 | N/A |
| FreeHand | 11/11 | 29.82s | 29.20s | 20 | 13 | 30,930 | 2,014 | N/A (no pricing metadata; raw 0.0 is not free) |
| pi | 10/10 | 21.19s | 20.36s | 24 | 18 | 48,862 | 1,649 | 0.005611 |

pi's normalized input is `raw 11,358 + cache_read 37,504`; FreeHand also reports `cache_read_tokens 22,400` (not added again to input). Per-task latency and metrics are in `../../results/entry-v1/deepseek-flash/results.csv` and `summary.json`; FreeHand session configs were verified as `openai-chat` / `deepseek-flash` / `https://api.deepseek.com`.

## Notes and limitations

- One run per product-task cell; latency/token differences are directional. Cost is blank for pi (custom model pricing not configured) and for Jeeves CLI (not reported).
- Entry tasks `acp_entry`/`web_entry`/`tui_entry` did not capture uniform token usage; only latency and check results are recorded.
- opencode and codex were not in this round: opencode was added in round 2; codex was probed in round 2 and blocked upstream.
- No keys or temporary credentials were committed, and raw logs are not archived.

## Data and reproduction

- Normalized data: `../../results/entry-v1/gpt-6.2-sol/summary.json` + `results.csv` and `../../results/entry-v1/deepseek-flash/summary.json` + `results.csv` (schema in `../../standard.json`).
- Tasks and frozen fixtures: `../../suites/entry-v1/` (`suite.json`, `manifest.jsonl`, `lock.json`, `fixtures/`, `hidden/`).
- Rerun: `python3 -B evals/cross-agent/run.py --suite entry-v1 --products jeeves,freehand,pi` (gpt-6.2-sol, `OPENAI_API_KEY`) or add `--model deepseek-flash` (`DEEPSEEK_API_KEY`).
- Offline validation: `python3 -B evals/cross-agent/bench.py validate`.
