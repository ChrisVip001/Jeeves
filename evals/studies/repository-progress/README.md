# General repository regression

[简体中文](README.zh.md) · [Previous comparison](../five-agents/README.md) · [Trials](trials.csv) · [Requests](steps.csv) · [Pi history](pi-history.csv) · [Fixed workload](scale.csv)

2026-12-17. **Workspace operations got faster. Fewer original tasks reached delivery.** Each combination has one observation. Model decisions can vary between runs.

## Matched cases

pytest-10081, Django-11087 and Sphinx-10466 each ran on DeepSeek Flash and GPT-6.2-sol. The previous General and Pi results use the same goals, initial trees and toolchains. Only General ran again.

| Version | Verified | Delivered | Requests | Proposed calls | Tokens | Seconds | Seconds outside metered wait |
|---|---:|---:|---:|---:|---:|---:|---:|
| General previous | 3/6 | 3/6 | 66 | 70 | 538,891 | 314.84 | 138.19 |
| General current | 4/6 | 2/6 | 67 | 74 | 559,980 | 269.68 | 71.76 |
| Pi previous | 4/6 | 3/6 | 41 | 59 | 393,339 | 136.38 | 13.12 |

Elapsed time declined 14.3%. Time outside metered wait declined 48.1% and includes tools and IPC. Tokens rose 3.9%. Flash on pytest and GPT on Django passed their targets and 63 and 41 regressions respectively. Both stopped at the next input reservation. The harness staged the results without approving publication. Temporary trees were removed after grading. Delivery requires verification, normal termination and successful export.

## Decision sequence

| Model and task | General first edit / requests | Pi first edit proposal / requests | Matched lines before edit | Repeated | General result |
|---|---:|---:|---:|---:|---|
| Flash pytest | 10 / 11 | 3 / 5 | 406 | 44 | Verified only |
| Flash Django | — / 13 | — / 7 | 461 | 105 | No edit |
| Flash Sphinx | — / 18 | — / 6 | 212 | 12 | No edit |
| GPT pytest | 5 / 7 | 4 / 8 | 108 | 10 | Delivered |
| GPT Django | 10 / 12 | 8 / 8 | 342 | 7 | Verified only |
| GPT Sphinx | 3 / 6 | 4 / 7 | 58 | 0 | Delivered |

Flash on pytest proposed 20 calls, often in groups, but edited late. Pi proposed four bash calls over two requests and edit on the third. On Django, Flash had already seen 67 of the 72 matched lines returned by its third request. There were no identical repeated commands or scope rejections. GPT repeated seven lines before its verified change. On Sphinx, Flash received outputs without new production line matches on requests 8–15. Only 5.7% of all observed matching lines repeated. Deduplication alone would miss this failure.

General changes use revision receipts. Pi history contains top-level tool names. Bash may write, so the first edit proposal cannot establish the first mutation. Test markers are lexical. Production lines of at least 12 bytes match after stripping outer whitespace and line numbers, including across files. Counts end before the first edit. Tests, errors, listings and truncated output may yield no matches. Blank means unavailable. The measured build omitted the last preview on blocked requests but retained statuses and revision receipts. The final driver captures these counts for future trials.

## Added cases

| Public task | Regressions | DeepSeek Flash | GPT-6.2-sol |
|---|---:|---|---|
| Django-11133 response content | 64 | Delivered, 60,638 tokens | Delivered, 13,021 tokens |
| Django-11119 template escaping | 7 | Delivered, 27,177 tokens | Disconnected on second request |
| SymPy-13647 matrix insertion | 76 | Delivered, 83,371 tokens | Delivered, 29,192 tokens |

All six empty patches failed the target and all references passed. Both retained every listed regression. Django descriptions count only with a passing header. SymPy used the frozen target plus 76 controls. The module includes an unrelated expected failure, test_diff, outside the list. Only SymPy needed an 8 MiB file limit for a generated source file. No sealed tasks were read.

Of 12 attempts, 11 had complete usage, nine passed and seven delivered. RemoteDisconnected counts toward attempts and stays outside the scored denominator. Known usage including partial work was 745,451 input and 28,295 output tokens. One request lacks usage and was not retried. Full reservations total 2,304,000 input and 147,456 output, at most 24 requests per case. Reasoning was requested at medium. The external sandbox and metering relay match the previous comparison. Build 314dfe4c used a temporary endpoint and proxy adjustment. Later changes to seal recovery, native system tool access and final observation counting received offline verification only.

## Fixed workload and recovery

Same Mac, 9,000 files of 4 KiB, four reads, one write and readback. Independent medians of three runs in milliseconds on final build 9537e39b.

| Backend | Previous total | Current total | First request | First read | Repeat read | Write | Previous readback | Current readback |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| External sandbox | 22,559 | 8,626 | 1,434 | 2,002 | 8 | 1,582 | 2,970 | 9 |
| Native sandbox | 15,631 | 13,230 | 5,702 | 1,913 | 18 | 1,537 | 1,996 | 19 |

In that build, native startup, first read and finalization remained expensive. Writes included validation and monitoring setup, and a scoped copy survived unchanged commands. Later refactors removed the file event monitor and scoped copy reuse; commands now run directly in the task copy, receipts use metadata snapshots and verification and export retain full checks. Recording the tree identity before either rename still lets the host recover without replay. Approval still binds to the exact revision. See [local execution](../../../docs/local-execution.md).

Run `python3.11 -B evals/cross-agent/repository_results.py` to audit the CSVs offline. The `public driver` uses private pipes. `Grading rules` include source archive fingerprints and check selection. No commands, model reasoning, credentials or raw outputs are included.
