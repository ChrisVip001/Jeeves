# General from reading to delivery

[简体中文](README.zh.md) · [Trials](trials.csv) · [Requests](steps.csv) · [Baseline](../repository-progress/README.md)

2026-12-17. **With complete medium-sized text results, General used 15 fewer requests and delivered one more fix on matched tasks. Independent passes stayed flat.** One run per combination and a historical baseline cannot isolate model variance or network conditions.

## Evidence and change

- In local Pi revision `f47b24b8b`, `packages/coding-agent/src/core/tools/read.ts` supports line offsets. Defaults in `truncate.ts` are 2,000 lines or 50 KiB. In `bash.ts`, OutputAccumulator retains the tail and a path to the full output. Pi exposed read, bash, edit and write. All 31 calls used bash. On pytest, request 2 returned 14,456 bytes with 283 matching source lines. A simulated 2 KiB at each end would lose about 192. The first confirmed change came on request 6.
- FreeHand revision `f0e2395` combines the two streams in `src/freehand/runtime/agent.py`. It drops the middle past 40,000 characters by default and keeps a file. Of 27 requests, 21 proposed multiple calls. Its second pytest request returned 23,587 bytes with 465 matches across two calls. It finished without an edit. Neither batching nor volume predicts success on its own.
- General used `3cd7e918` with one [environment change](../../../environments/digital/src/shell.rs). Instead of clipping all streams over 4 KiB, it keeps complete UTF-8 stdout without NUL up to 16 KiB, 512 lines and 2 KiB per line. All other streams retain the old thresholds, gap markers and raw logs. This fits the observed 14 KiB reads. The optimum is unknown. The kernel, single tool, prompts, reasoning and spending limits stayed fixed.
- Across General's 12 trials we identified 31 complete stdout blocks above the old threshold. Their middles matched 1,749 source lines including repeats. Visibility does not establish which lines the model used.

## Matched results

| Group | Verified | Delivered | Requests | Calls | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|
| General previous matched | 9/11 | 7/11 | 112 | 118 | 773,379 | 448.14 |
| General new matched | 9/11 | 8/11 | 97 | 104 | 725,802 | 371.47 |
| General new all | 10/12 | 9/12 | 101 | 107 | 732,714 | 394.02 |

The previous GPT connection dropped on Django-11119, excluded on both sides. The new run delivered it. Charging all matched attempts to deliveries gives 110,483 vs 90,725 tokens per delivery. Across the original three tasks on both models, verification stayed at 4/6, delivery rose from 2/6 to 3/6 and tokens fell from 559,980 to 437,332.

This comparison uses only the current DeepSeek Flash runs on pytest-10081, Django-11087 and Sphinx-10466.

| Agent | Delivered | Requests | Calls | Tokens | Seconds | Probe seconds included |
|---|---:|---:|---:|---:|---:|---:|
| General | 1/3 | 28 | 37 | 307,237 | 93.40 | 0.007 |
| Pi | 1/3 | 25 | 31 | 287,821 | 54.25 | 2.995 |
| FreeHand | 0/3 | 27 | 48 | 356,939 | 82.10 | 4.773 |

General used 6.75% more tokens than Pi and 13.92% fewer than FreeHand. It took longest. The outer sandbox and toolchain matched. Internal isolation, runtimes and probe costs differed. Elapsed time includes startup, model waits and execution until independent grading starts. Probe time includes observations on requests blocked before forwarding. Calls count proposals.

## First changes and verification

| Issue | Flash first edit, old → new | GPT first edit, old → new | New outcome, Flash / GPT |
|---|---|---|---|
| pytest-10081 | 10 → 5 | 5 → 4 | delivered / delivered |
| Django-11087 | none → none | 10 → 8 | no edit / verified only |
| Sphinx-10466 | none → none | 3 → 3 | no edit / delivered |
| Django-11133 | 7 → 7 | 4 → 3 | delivered / delivered |
| Django-11119 | 5 → 6 | disconnected → 3 | delivered / delivered |
| SymPy-13647 | 10 → 10 | 4 → 3 | delivered / delivered |

- Of nine pairs with edits in both runs, five edited earlier, three tied and one edited later. First edit indices totaled 58 → 49 with a median of 5 in both runs. Counting all requests for the two unchanged tasks, usage through the first change fell from 89 requests and 582,207 tokens to 69 and 490,231. Later usage rose from 23 and 191,172 to 28 and 235,571.
- Flash on pytest received 284 source matches on request 2, edited on 5, saw a test summary on 6 and finished on 8. Pre-edit calls fell from 17 to 6. The target and 63 regressions passed independently.
- On Django-11087, only 1 of 391 source matches in Flash's subsequent requests repeated across batches. On Sphinx the first two batches had 223 matches and later observed batches added three. Neither task had a scope rejection or edit. GPT edited Django-11087 on request 8. The target and 41 regressions passed. A pre-send stop prevented delivery.
- Flash delivered all three additional tasks but usage rose from 171,186 to 265,051 tokens, including 86,554 → 158,421 after editing. On Django-11119 request 6 changed files and returned a nonzero exit, and the first visible test summary came from request 12. Distinguishing test startup errors, assertion failures and redundant checks after success would help explain these costs.

## Reproduction

Run `python3.11 -B evals/cross-agent/repository_results.py` to check build consistency, initial tree, task and toolchain digests, request order, usage, edits and verification. An isolated build redirected only provider transport to the local meter. Production uses HTTPS. Both routes requested medium reasoning. 18 starts, 153 provider requests, 1,323,148 input and 54,326 output tokens. Each task allowed up to 24 requests, 192,000 input and 12,288 output. No historical reruns or sealed tasks.

- General's changed field counts command version transitions. Pi and FreeHand use differences in existing allowed production files between requests, which miss edits reverted within one batch. First change refers to the originating request. Verification requires a passing target, all regressions and exit zero. Delivery also requires normal completion and export.
- wire_shown counts lines in the latest results carried by the next request that match initial production source after stripping outer whitespace and line numbers, minimum 12 bytes. wire_repeat counts matches seen in earlier batches, even across files. General's shown and repeat retain the historical successful stdout filter and may differ from wire counts. Missing values are blank. approx_loss simulates clipping the entire returned text. middle counts only matches in formerly hidden spans of complete General stdout.
- names lists top-level tools. modes, test_output and post_edit_summary use command or output patterns and include same-batch changes and checks. Text can match by accident, failures can produce summaries and checks may run without detectable output. Only independent grading determines success. Published records omit commands, source, conversations and credentials.
- The current recorder also classifies each step's test signals as `startup`, `failure`, `summary` or `other` and counts `$TMPDIR` scratch use, `runtests.py` runner use, test commands and repeated successful summaries after an unchanged green check. These columns were added after this table was recorded and are absent here; they describe future trace exports, not retroactive judgments.
