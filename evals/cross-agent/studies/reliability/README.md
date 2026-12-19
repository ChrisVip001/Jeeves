# General reliability regression on six repositories

[简体中文](README.zh.md) · [Paired trials](trials.csv) · [Current request counts and observations](steps.csv)

**Delivery held at 2/6. Independent patch passes fell from 4/6 to 2/6.** The data do not demonstrate an efficiency or task-solving gain. On code-12 and code-14, the two shared deliveries, requests rose from 12 to 26, tokens from 44,962 to 114,269 and elapsed time from 29.30 to 48.69 seconds. Two disconnects inflated the historical total elapsed time.

## Sample and grading

On 2026-12-19, the new General CLI ran once on each public regression task. DeepSeek Flash received native thinking enabled, medium reasoning effort and one `bash` tool. The external macOS harness isolated files and network access and kept the provider key in a metering proxy. Per-task ceilings were 24 provider requests, 192,000 input tokens, 12,283 output tokens and 240 seconds. Four additional local attempts stopped before the provider. Optional skills were off. No held-out evaluation ran.

All six blank patches failed their targets and all six references passed before the run. A patch passes only if it is in scope and passes the target and every required regression. Delivery also requires normal completion. Historical code-06 and code-17 left passing patches without completing.

Task prompts, initial workspaces and toolchain digests matched. The archive used the older General `native-trial` entry with `run_command`. This run invoked the product via `agent-general -p … --json`. Isolation, product instructions, tool declaration, history projection and startup differed. This is a regression observation with several variables. The trial table records build and fixture hashes. The paid run used build `56289600c707`. Subsequent fixes for lock release, fork accounting, error handling, configuration, trust, image storage and compaction, and log edge cases were tested offline only.

## Outcomes

| Case | Requests | First source change | First test hint | Repeat / matched lines | Grade and termination |
|---|---:|---:|---:|---:|---|
| code-01 | 17 | — | 15 | 220 / 503 | One change failed scope checks, output limit |
| code-06 | 20 | — | — | 285 / 528 | No final change, input reservation |
| code-11 | 16 | 7 | 8 | 69 / 455 | Target failed, 40/41 regressions, input reservation |
| code-12 | 15 | 4 | 5 | 93 / 400 | Passed, 64/64 regressions, delivered |
| code-14 | 11 | 7 | 8 | 40 / 335 | Passed, 7/7 regressions, delivered |
| code-17 | 21 | — | — | 307 / 737 | No final change, input reservation |

First change records an observed content change to an existing production Python source between requests. It says nothing about correctness. Test hints use common runner names and can miss custom checks. No exact command repeated. Of 2,958 matches to normalized source lines of at least 12 bytes, 1,014 (34.3%) appeared in a previous request. First appearances may include duplicates in the same output. There were 1,850 distinct matches. This proxy cannot measure comprehension or redundant input tokens precisely.

Prioritize code-06 and code-17. Across 20 and 21 requests the model received 528 and 737 source matches respectively and left no change. For code-11, inspect verification feedback separately because the change missed the target and failed one regression. The scope rejection on code-01 refers to patch eligibility only.

## Accounting and limitations

| Metric | Archive | Product CLI |
|---|---:|---:|
| Provider requests / missing usage | 55 / 2 | 100 / 0 |
| Multi-call replies / replies with calls | 6 / 51 | 4 / 97 |
| Tool calls | 57 | 101 |
| Input / uncached subset | ≥433,017 / ≥62,841 | 706,841 / 259,865 |
| Output / reasoning subset | ≥16,189 / ≥10,003 | 38,271 / 28,637 |
| Total / median seconds | 394.90 / 44.01 | 235.60 / 35.00 |

The current run used 745,112 tokens including 446,976 cached input tokens. Model round trips took approximately 184.65 seconds, commands 27.97 seconds and probes 0.36 seconds. The remaining 22.62 seconds include startup, snapshots, storage and local transport. Grading was separate. All 101 commands had terminal records, including 10 failures. Both deliveries matched proxy usage exactly. The four error exits lacked CLI usage summaries, so the table uses proxy records. At the host's static estimates of USD 0.27, 0.07 and 1.10 per million uncached input, cached input and output tokens, total cost was about USD 0.14355, or USD 0.07178 per delivery including unsuccessful trials. No vendor invoice was checked. Two historical requests lack usage, precluding a savings estimate.

## Offline reliability and performance

- Local fault injection covered a mid-turn context limit, an interrupted command followed by restart and a lost journal. The original command ran once after a context limit. An unresolved command blocked continuation pending review. These are simulated provider tests.
- For an unchanged 1,000-file tree, median capture time over nine pairs was 35.87 ms for full capture and 15.23 ms for reuse. Across 100 same-time refreshes with 5,000 commitments, full and targeted schedule refreshes took 7,415 and 18 microseconds. This measured schedule computation only. Persistence still writes the entire JSON document.
- The same release test binary created roughly 1 KiB per reply and retained 100 checkpoints. Each cell shows the median of three separate processes per condition, full checkpoints on the left and prefix reuse on the right. RSS includes creation, saving and reload. Timing covers the save only.

| Turns | File size (bytes) | Save (ms) | Peak RSS (MB) |
|---:|---:|---:|---:|
| 10 | 74,107 → 24,431 | 9.36 → 5.61 | 3.64 → 3.36 |
| 50 | 1,468,947 → 118,831 | 9.73 → 5.47 | 10.72 → 4.03 |
| 100 | 5,691,998 → 236,832 | 23.23 → 7.11 | 31.29 → 4.75 |
| 500 | 50,671,912 → 1,101,962 | 163.18 → 8.81 | 314.18 → 8.91 |

- Run `just check` and `just smoke-native` for normal verification. Run `cargo test --release --locked -p agent-local --lib -- --ignored --nocapture --test-threads=1` separately for measurements. Use `JEEVES_BENCH_TURNS=500` with `JEEVES_BENCH_FULL=1` set for full checkpoints and unset for prefix storage. These synthetic measurements cannot predict live session latency.
