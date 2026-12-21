# Earlier trials and acceptance design

**English** · [简体中文](evaluation-history.zh.md) · [Current evaluation guide](evaluation.md)

> This archive records the builds, experiments and acceptance criteria from December 2026. Each result applies to its recorded build and test conditions. Use the [local guide](local-execution.md) to run the current checkout.

## Latest Jeeves workbench regression

**2026-12-20 · Public logs and native assertions.** In [four post-edit pairs](../evals/studies/decision-points/assertions/README.md), both DeepSeek Flash arms finished with 2/4 passing patches and 1/4 verified deliveries. Assertions used 11.3% fewer total tokens, just 73 fewer uncached inputs and 10.3% more time. Two of three runs with strict passing summaries still had faulty patches at that point. Keep model autonomy and count visible summaries separately from independent grades. Import-path calibration was offline only, with 12/12 successful launches.

**2026-12-20 · Eight post-edit continuations.** The [command grouping study](../evals/studies/decision-points/post-edit/README.md) used four matched pairs. DeepSeek Flash kept 4/4 correct starting patches and achieved 1/4 lasting repairs. Compound delivered 2/4 and Separate 1/4. The results do not establish a reliable benefit from separate receipts. The 39 requests after the first pass consumed 56.7% of tokens, including checks and answers. Twelve separate offline checks reproduced a Django launch failure from a subdirectory. Live conditions and production behavior remained unchanged.

**2026-12-20 · Four continuations with one exit digit changed.** The [Django and Sphinx pairs](../evals/studies/decision-points/exit-status/README.md) started from the same source and example output within each task. Three first edits passed, two remained correct at the end and one was delivered. The earlier Sphinx edit later regressed on identifier retention. Exit 1 gave no earlier correct patch on either task. Keep these single pairs separate from full runs.

**2026-12-20 · Two difficult public tasks, six attempts.** The [first-edit study](../evals/studies/decision-points/first-edit/README.md) recorded 69 replies to 69 DeepSeek Flash requests, including 63 connection reuses. Neither the current build (0/2) nor a trial removing two workflow sentences (0/4) produced an in-scope patch. Of 54 confirmed groups after source coverage, 32 had new Python line matches. These repeated tasks remain separate from the ten-task results. Run `just check-eval-tls` for the local TLS fault test.

### Ten public tasks and fixed probes

**2026-12-20 · Same build, ten public tasks.** DeepSeek Flash edited six tasks, passed five independent checks and delivered two tasks. Four TLS interruptions included two passing patches. Only three of the original six tasks avoided interruptions in both rounds. Each round delivered one of those three. This repeat cannot establish a version improvement.

The [fixed decision study](../evals/studies/decision-points/README.md) covers 30 archived runs, 10 new runs and 24 usable single-step decisions. With example output visible after an edit, Flash answered directly in 4 of 6 probes versus 0 of 6 with exit status alone. Before editing, neither condition produced an explicit target write in 6 probes each. Probe responses never ran. GPT-6.2-sol returned HTTP 429 twice and provided no comparable decisions. Run `just check-harness` to check the data and pairing rules offline.

**Follow-up probes.** The [four fixed nodes](../evals/studies/decision-points/evidence/README.md) yielded 29 valid replies and 11 TLS interruptions in 40 requests. In five pre-edit pairs, reproduction alone produced one target write hint and added contrast produced none. In five post-edit triples, a narrow pass, failed import and failed assertion produced one, zero and three hints respectively. Proposals remained unexecuted. Whole-task scores stand.

**Grader calibration.** Among [16 independent controls](../evals/studies/decision-points/evidence/calibration.csv), additional checks caught two defects missed by the original suite. Sphinx lost identifiers during location deduplication and Django returned the entire backing buffer. Report both grades separately. Joint verification requires both to pass. Historical model patches were unavailable for regrading.

### Previous combined build regression

**2026-12-20 · The combined build delivered SymPy. Two tasks still produced no source edit.** Jeeves workbench release `3e584efb7c7d` started all six public tasks once. Three passed and delivered. Django 11119 lost its TLS connection on request 3. The first two requests reported 1,704 tokens. Across all six attempts 64 of 65 requests reported usage, totaling at least 557,357 tokens. The incomplete attempt stays in the six-task score.

For a matched cost comparison, remove Django 11119 from **every** round. Only the combined build ran again. The model, workspace and tools, task text, checks, and per-task limits match the study below. The first four rows are historical. Delivery requires an independently passing change and a final response. Costs include failed attempts in the selected set.

| Same five tasks | Delivered | Passed | Edited by request 7 | Requests | Commands | Tokens | Seconds | Repeated source matches |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Original combination | 3 | 3 | 1 | 64 | 67 | 502,037 | 140.82 | 36.3% |
| Before the thin Harness | 2 | 4 | 1 | 63 | 74 | 571,513 | 230.47 | 10.0% |
| Thin Harness | 2 | 3 | 2 | 56 | 54 | 523,072 | 170.92 | 11.9% |
| Receipt fixes | 2 | 3 | 2 | 63 | 72 | 575,283 | 344.96 | 5.7% |
| New combination | 3 | 3 | 1 | 62 | 64 | 555,653 | 188.18 | 8.8% |

SymPy passed in both rounds. This time the model replied and used 62.06 seconds, down from 238.85. Across the other four comparable tasks, tokens **rose 3.8%** and time **rose 18.9%**. The combined build took 10.7% more tokens than the original combination for the same three deliveries. One run per task cannot establish a general speedup.

Django 11087 and Sphinx still stopped without edits. By requests 4 and 2 respectively, the model had received all 20 and 5 unique source lines matched against the original patch context after exit. The remaining decisions, including the request that completed each match, consumed 254,347 tokens. Visibility alone does not show comprehension. See the [Harness plan](planning/harness.md) for the replay checks and limits of this observation.

### Previous regression with receipt fixes

**2026-12-20 · Delivery was flat and total cost in tokens rose.** The Jeeves workbench build with receipt fixes (release SHA-256 prefix `b9a5a0a8e87a`) ran once against archived results for `3cc69823` (build `5aad4b30331a`). Only the new build made paid calls. Both rounds used the same six public tasks, isolated workspaces and independent checks. DeepSeek Flash ran with thinking enabled and requested `medium` effort. Each task allowed 24 requests, 240 seconds, 192,000 input and 12,283 output tokens. Sampling and provider caching were uncontrolled.

| Public task | Outcome in both rounds | First source edit | Requests sent | Total tokens | Seconds |
|---|---|---:|---:|---:|---:|
| pytest 10081 | Passed and delivered | 6 → 11 | 9 → 15 | 50,997 → 109,510 | 28.43 → 30.04 |
| Django 11087 | No source edit observed | — | 12 → 10 | 132,200 → 120,035 | 35.15 → 23.71 |
| Sphinx 10466 | No source edit observed | — | 10 → 13 | 127,103 → 138,760 | 23.84 → 32.44 |
| Django 11133 | Passed and delivered | 4 → 6 | 11 → 8 | 80,015 → 54,384 | 23.80 → 19.91 |
| Django 11119 | Passed and delivered | 4 → 5 | 6 → 12 | 16,116 → 33,004 | 11.54 → 17.15 |
| SymPy 13647 | Passed without delivery | 12 → 7 | 14 → 17 | 132,757 → 152,594 | 59.69 → 238.85 |
| **Six tasks** | **4 passed, 3 delivered** | **4 edited each** | **62 → 75** | **539,188 → 608,287** | **182.46 → 362.11** |

Arrows run from the archived build to the new one. First edit identifies the request that led to a source change. Delivery requires both independent acceptance and a final reply. In both rounds the local reservation check blocked one further request on each undelivered task. The table counts only requests sent to the provider. Including failed tasks, tokens per delivery rose from 179,729 to 202,762. Repeated source-line matches fell from 183/1,678 to 94/1,744. Output formatting can affect matching. This measure cannot establish comprehension.

SymPy alone took an extra 179.16 seconds. Source changes followed requests 7 and 14. Eight commands with test-related terms took 209.95 seconds, including a final timeout after about 120 seconds. The other five tasks took almost the same time while using 12.1% more tokens. See the [execution plan](planning/harness.md) for follow-up checks and the [previous study](../evals/cross-agent/studies/harness-v1/README.md) for earlier results.

## General compact request view (2026-12-17)

**Manual history files and per-turn status notes were removed; a deterministic request projection replaces them.** Hosts keep both the full transcript and command logs, present the most recent six tool-result groups verbatim, and shorten older observations over 1,600 characters to their head and tail with an omission count and the existing `$JEEVES_OUTPUTS` reference. Calls, result IDs, order, user messages and the latest revision stay intact; authorization, receipts, verification and delivery rules are unchanged; the sandbox profile only drops write access to the removed context files. General's role prompt no longer advertises unused context files or a `notes` file, and its tool contract drops the `$JEEVES_CONTEXT` clause. The [architecture](architecture.md) and [local execution](local-execution.md) manuals match the implementation.

Offline checks passed: workspace tests, `cargo fmt --all --check`, clippy with `-D warnings`, architecture and doc-link checks, and the frozen cross-agent suite (95 public fixtures, 75 graders, 435 negative checks). The frozen evaluator files were not modified.

Live trials used the same public 36-case set (30 file/evidence tasks and 6 repository tasks), restored external metering, `medium` reasoning and the trusted-shell path because nested Seatbelt is unavailable in the executing session. Each combination has one observation, so sampling variance dominates per-case differences; historical peer controls below come from the same harness on 2026-12-17.

| 36 public cases | Model | Passed | Delivered | Staged | Requests | Tokens | Seconds |
|---|---|---:|---:|---:|---:|---:|---:|
| General (this change) | gpt-6.2-sol | 36/36 | 35 | 1 | 155 | 283,979 | 778.755 |
| FreeHand (historical control) | gpt-6.2-sol | 36/36 | 35 | 0 | 155 | 349,974 | 574.093 |
| Pi (historical control) | gpt-6.2-sol | 36/36 | 35 | 0 | 167 | 382,325 | 547.779 |
| General (this change) | deepseek-flash | 30/36 | 29 | 1 | 235 | 906,076 | 582.392 |
| FreeHand (historical control) | deepseek-flash | 33/36 | 32 | 0 | 201 | 779,748 | 480.310 |
| Pi (historical control) | deepseek-flash | 31/36 | 31 | 0 | 200 | 791,278 | 430.183 |

On the same GPT tasks, the smaller prompt and removed per-turn notes reduced the 30 file tasks from 111,381 to 99,870 tokens (−10.3%) with all 30 delivered; a separate file-only run recorded 29/29 valid deliveries and 95,419 tokens, with one provider TLS disconnect left untested. DeepSeek file trials varied across repetitions (28/30, 30/30 and 26/30 passed in three runs); token totals did not establish a stable quality gain, and a later code-11 run reached 13 requests before the external reservation cut off further work. Repository tasks remain dominated by model sampling and by host-path searches under the trusted shell; the same public goals and independent graders were kept fixed. No sealed cases were read.

## General native requests and autonomous execution (2026-12-17)

**Completion declined.** Six of 16 runs left changes. Three passed independent verification, one delivered and two were staged. The previous two-case study recorded eight passes and four deliveries. Requests fell from 184 to 166, tokens by 4.11% and cumulative runtime by 11.35%. Tokens per delivery, including unsuccessful attempts, rose from about 390,000 to 1.50 million. [Task records](../evals/studies/general-native.csv) · `Reproduction and limitations`

| Two models × two cases per arm | Edited | Passed | Delivered | Staged | Requests / proposed commands | Tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| A Native route without product instructions | 1 | 0 | 0 | 0 | 39 / 53 | 366,441 | 202.615 |
| B Add General instructions to A | 1 | 0 | 0 | 0 | 42 / 49 | 380,819 | 171.962 |
| C Add `rg` to B's toolchain | 2 | 2 | 1 | 1 | 44 / 48 | 374,320 | 190.862 |
| D Share a public test command in C | 2 | 1 | 0 | 1 | 41 / 52 | 374,659 | 207.828 |

**Observed behavior**

- DeepSeek Flash made 97 requests, proposed 136 commands and used 1,029,888 tokens in 296.146 seconds. Thirty replies contained multiple calls. Seven of eight runs received the longest line shared by the issue and production code. Of 63 subsequent requests, 34 saw no new matching production lines. Two commands rolled back on Sphinx B. No run retained an edit.
- GPT-6.2-sol made 69 requests, proposed 66 commands and used 466,351 tokens in 477.121 seconds. Django A and B had no changes. C and D edited on requests 12 and 11, passed verification and were staged. All four Sphinx runs edited. C delivered. The other three failed the independent file scope check before hidden tests ran.
- DeepSeek had 87 replies with inspection markers and three with test markers in 97 requests. GPT had 52 and 12 in 69 requests. Each marker counts once per reply. The inspection pattern covers `cat`, `sed`, `head`, `tail` and `awk`, which can also write files. Markers can overlap and do not establish intent.
- Six of eight C and D tasks mentioned `rg` across 34 commands. Three D tasks mentioned the public check. Some A and C runs discovered the same command. A mention alone cannot establish execution or causality. D exposed only the project's public test command. The hidden patch and grader stayed private. The product's one repair after a failed public check was tested separately offline.
- The external input reservation stopped 12 runs before another request, ten without edits and two with passing candidates. Four finished normally. Thirty-one replies had multiple calls, compared with zero in the previous study. Shell commands ran sequentially. Total provider wait was 510.032 seconds. The model saw one tool and no deadline hints or forced editing steps.

**Grading and permissions.** All three Sphinx rejections changed one entry without a host rollback. The old `scope` label covers paths, additions, deletions, invalid files and mode changes. The exact causes are unknown. Offline reproduction showed that the grader's private log mask of 077 reached the child. Both `git apply` and replacing a file with a temporary file changed mode 0644 to 0600. `patch`, `sed -i` and in-place writes preserved 0644. All five preserved 0644 under 022. The new driver pins 022 only for the isolated public child and records a separate rejection reason. The published rows predate that field, so their `scope_reason` cells are blank and cannot be retroactively classified. The product shows effective mode changes without widening permissions. The original scores and grading rules stand.

**Comparability.** One frozen build, original public inputs and snapshots, native streaming at `medium`, one sandbox policy and independent grading. Each task allowed 24 requests, 192,000 input tokens and 12,288 output tokens. DeepSeek used ABCD and GPT used DCBA with alternating task order. Only adjacent arms vary one condition. Each cell has one observation. C scored highest, insufficient evidence for a causal benefit from `rg`. Historical requests and environments differed. Empty patches failed and reference patches passed both target tests, retaining 41 Django and six Sphinx regressions. Total usage was 1,440,070 input (1,253,961 cached) and 56,169 output tokens, 1,496,239 combined. Build SHA-256 was `fb430b1b9577a2290625425f39951c74eee7ef056caa9a971c6c19224407cef2`. Subsequent permission receipts, failed draft handling, client assembly extraction, report move and the new trial driver received offline checks only. The frozen trial build sent a provider output ceiling derived from the remaining output budget; production does not. The current driver no longer sends that field and routes final staging/publication through the same host finish path as production. Synthetic requests on both routes stopped before transmission and had the same byte count under shared and explicit client assembly. The public-fixture comparison of first requests from the frozen and final binaries was incomplete. Wire equivalence across those binaries remains unverified.

## Single-variable Django and Sphinx trial (2026-12-17)

**Earlier access to quoted code did not increase the number of edits, passing patches or deliveries.** The experimental preview remains outside the default runtime. See [case data](../evals/studies/general-paired.csv) and `offline analysis`.

Each model ran two pairs per case. A kept the beginning and end of long output. B selected a contiguous excerpt around the longest matching line quoted in the issue, only within output the model had requested. Without a match it kept the original preview. Both retained full logs and the same 4,096-byte body limit. Only `run_command(command)` was available. No added instructions, file hints, retries or action policies.

| Two cases twice | Edited | Passed | Delivered | Requests | Calls | Total tokens | Seconds | Pre-edit repeat rate |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| DeepSeek Flash A | 0/4 | 0/4 | 0/4 | 57 | 57 | 547,072 | 135.210 | 15.45% |
| DeepSeek Flash B | 0/4 | 0/4 | 0/4 | 54 | 54 | 525,759 | 134.661 | 13.63% |
| GPT-6.2-sol A | 4/4 | 4/4 | 2/4 | 38 | 36 | 255,127 | 297.905 | 8.13% |
| GPT-6.2-sol B | 4/4 | 4/4 | 2/4 | 35 | 34 | 232,416 | 304.458 | 3.71% |

- **DeepSeek Flash** saw the longest shared issue and production source line in all eight trials. Of 83 subsequent requests, 40 showed no fresh matching source lines. They may still have contained tests or other material. Among 111 calls no complete argument group repeated within a task. No scope rollback occurred. In the first Django pair the primary line moved from request 7 to 3 and repeats fell from 77/401 to 22/385. Neither edited. In the second pair repeats rose from 25.5% to 29.4%. Deduplication and earlier excerpts alone do not explain the stall.
- **GPT-6.2-sol** saw the primary Django line on requests 6 and 6 in A and 2 and 3 in B. First edits moved from requests 10 and 12 to 10 and 11. All four patches passed and were staged. All four Sphinx tasks shipped. Neither Sphinx B trial triggered the intervention, so differences there cannot be attributed to it.
- **Comparability** was checked through identical initial request fingerprints within each pair. All eight pairs diverged in the first returned argument group. Six of eight B tasks showed a changed preview. Each arm passed 4/8 and delivered 2/8. Total tokens fell from 802,199 to 758,175 (−5.49%) while elapsed time rose from 433.115 to 439.119 seconds (+1.39%). Cached input fell by 42,692 and output rose by 2,539. This small sample cannot establish causality. All undelivered tasks stopped at the external pre-request metering check.
- **Separate correction** was prompted by both Django B trials on GPT. A command referencing `apply_patch` was followed by a missing-command diagnostic without a revision change. Offline probes found no `apply_patch` or `rg` on the isolated PATH. The shell returned 0 when a command exiting 127 preceded a successful one. The runtime now keeps stdout and stderr separate and reports `Workspace unchanged` on a zero exit with diagnostics and no revision change. Commands are never rewritten or replayed. Only offline regressions cover this subsequent correction.
- **Historical comparisons** use one two-case round from [Pi and FreeHand](../evals/studies/general-task-mode.csv) per model. Both delivered 1/2 on DeepSeek (251,769 and 271,982 tokens respectively) and 1/2 on GPT (150,897 and 108,678). Timing and environments differ. Neither was rerun.

Arm order reversed between rounds. Initial checkout and prompt fingerprints, historical non-streaming metering, write scopes and private grading remained fixed. Both models requested `medium`, with 24 requests, 192,000 input and 12,288 output tokens per trial. The 16 tasks used 184 requests, 1,506,087 input and 54,287 output tokens. Blank and reference patches failed and passed the target tests respectively with 41 and 6 regressions intact. Trial build SHA-256 was `3cf4a9e8f9bd0da8a014d460d8a0423c1a3a1c39e7d77208391517e02cb2ab63`.

## Harness trial on 2026-12-17

**Repeated reads became faster. The delivery rate stayed flat.** Only the new General ran live. Across six DeepSeek Flash tasks, three patches passed independent grading, two shipped and one was staged. The first GPT-6.2-sol request returned HTTP 403 without output or reported usage. That route stopped immediately. The five remaining GPT trials did not start. No model was substituted.

| DeepSeek Flash, three tasks each | Delivered | Passing patches | Requests | Proposed calls | Total tokens | Seconds | Provider wait |
|---|---:|---:|---:|---:|---:|---:|---:|
| Historical General, single-argument shell | 1/3 | 2/3 | 36 | 36 | 323,494 | 102.681 | 73.114 |
| New General ① | 1/3 | 2/3 | 42 | 49 | 381,825 | 117.610 | 86.224 |
| New General ② | 1/3 | 1/3 | 43 | 42 | 358,233 | 92.520 | 62.598 |
| Historical Pi | 2/3 | 2/3 | 29 | 42 | 364,667 | 76.678 | 63.249 |
| Historical FreeHand | 2/3 | 2/3 | 38 | 43 | 400,905 | 81.794 | 63.781 |

The two rounds used 709,684 input tokens (649,216 cached) and 30,374 output tokens. A round averaged 370,029 tokens and 105.065 seconds, up 14.4% and 2.3%. Of the 46,535 extra tokens per round, cached input rose by 46,336, uncached input by 867, and output fell by 668. Billing depends on the rates for each category. Including failures, the new General used 370,029 tokens per delivery. Historical Pi and FreeHand used 182,334 and 200,453.

- **pytest** changed on requests 9 and 6, compared with 12 previously. Both shipped. Mean usage fell by 46,714 tokens.
- **Django** had no recorded change in 29 commands. These records cannot establish whether the model understood the cause.
- **Sphinx** previously changed on request 6 and shipped. Round one changed on request 11, incurred one scope rollback and ended with a verified staged copy. Round two made no edits in 16 requests. The extra 94,734 tokens on average outweighed savings on the other two tasks.
- **Autonomous use** totaled 91 proposed commands in 85 requests. All eight multi-call decisions occurred in the first Sphinx run. Commands mentioned `writable.json` twice and `JEEVES_CONTEXT` zero times. There is no evidence of proactive use of the project index, notes or history selection. Change summaries appear automatically.
- **Stops** occurred four times before the next request under the unchanged external input reservation check. No budget instruction was given. A staged copy does not count as delivered. Two samples per case cannot establish causality.

In the [case data](../evals/studies/general-harness.csv), 1 denotes the earlier single-argument build and 2 and 3 the two new runs. The `matched` rows use only eligible cases for that model. Pi and FreeHand rows refer to the same historical observations each time. Blank cells indicate missing evidence. The `aggregator` reads sanitized local traces. Receipts identify the first change. Test markers use command text only. Elapsed time includes setup and inference and ends before external grading.

The trial preserved public prompts, source fingerprints, toolchains, allowed files, independent grading, requested `medium` effort and per-case limits of 24 requests, 192,000 input and 12,288 output tokens. Blank and reference patches failed and passed the target respectively while preserving all 63, 41 and 6 regression tests. The new production host and codecs used the historical non-streaming metered transport. Build SHA-256 was `252db98738f2c9306937b81865f6c999a2f543108e0279f361e53403d5acb60d`. Grading was private. Streaming, overflow handling, public feedback, user corrections and durable restarts were verified [offline](local-execution.md).

## General repository trial on 2026-12-16

**Independently passing patches rose from 4/12 to 9/12. Completed deliveries rose from 4/12 to 5/12.** In four cases the external grader confirmed a correct patch after the run stopped. The model did not finish and the user received no artifact.

| Repository tasks | Delivered | Passing patches | Requests | Calls | Total tokens | Cumulative seconds |
|---|---:|---:|---:|---:|---:|---:|
| New General ① | 3/6 | 5/6 | 62 | 70 | 470,325 | 270.985 |
| New General ② | 2/6 | 4/6 | 73 | 80 | 600,322 | 291.548 |
| Earlier General, both rounds | 4/12 | 4/12 | 142 | 161 | 1,184,311 | 447.259 |
| Historical Pi | 4/6 | 4/6 | 56 | 67 | 548,722 | 167.895 |
| Historical FreeHand | 4/6 | 5/6 | 56 | 59 | 542,042 | 204.586 |

Recompute the [12 new trials](../evals/studies/general-repository.csv) and [historical controls](../evals/studies/general-task-mode.csv) offline with `python3.11 -B evals/cross-agent/compare.py`. The 135 requests used 1,034,863 input tokens including 916,124 cached and 35,784 output tokens. Total tokens fell 9.6%. Including failures, tokens per delivery fell from 296,078 to 214,129. Cumulative time rose 25.8% to 562.533 seconds. Provider wait rose from 381.975 to 415.527 seconds. Other time rose from 65.284 to 147.006 seconds, including 66.574 seconds of setup before the first requests. Seconds per delivery rose from 111.81 to 112.51. Timing stops before external grading. The two providers ran concurrently, so cumulative time exceeds elapsed wall time.

**Which model request first changed a file?** Each cell lists DeepSeek Flash followed by GPT-6.2-sol. Slashes separate two rounds. A dash means no observed change. General maps command digests to request numbers. Historical Pi and FreeHand each have one round with changes estimated from the next request's workspace snapshot.

| Repository | Earlier General | New General | Pi | FreeHand |
|---|---|---|---|---|
| pytest | 13/16, 6/4 | 10/10, 6/6 | 8, 3 | 10, 4 |
| Django | –/–, –/– | –/–, 12/12 | –, – | –, 6 |
| Sphinx | –/–, 4/5 | 6/–, 3/4 | 9, 4 | 13, 3 |

- Both previous DeepSeek pytest artifacts failed the scope check. Both new patches passed, followed by five and four more requests respectively without delivery. GPT delivered both.
- On Django, GPT changed files only on its last response in both runs. Both patches passed and neither was delivered. DeepSeek issued 29 read calls, 15 referencing paths in the initial matches, without a write. On Sphinx, GPT delivered twice. DeepSeek delivered once and left one tree unchanged. All seven incomplete runs stopped when the external meter declined another request. Per-task limits stayed fixed.
- The earlier runs had 152 reads and 9 writes with changes in six tasks. The new runs had 141 reads and 9 writes with changes in nine tasks, one file each. All 12 saw the initial locations. Commands mentioned matching paths 72 times, Git 26 times, the patch helper seven times and the write list twice. Text matches cannot prove causation or command success. No live write triggered rollback. That separate scope regression verified rollback of mixed edits, immediate feedback, successful correction and preservation of the source in the earlier build; later refactors removed per-command scope rollback and check final changes during independent verification (`native tests`).
- No identical read command recurred between writes after stripping edge whitespace. Observations sent back contained 60 truncation markers, one overlap reference and zero identical-preview references. Different commands can still revisit the same code. Distinguish time spent locating and editing from time spent checking and delivering a correct change.

**Source comparison.** At the matrix22 revisions, Pi `e029fe4c` offers line ranges in `packages/coding-agent/src/core/tools/read.ts` and checks unique, non-overlapping original text in `edit.ts` and `edit-diff.ts`. FreeHand `67a96833` uses one Bash entry point in `src/freehand/runtime/agent.py`, keeps full output, clips the middle of long results and can reload an edited transcript. Both had read-only Django failures. FreeHand's GPT changed Django correctly by request six but failed to deliver. At the matrix22 revision, General placed locations, exact edits, Git and write scope in the [digital environment](architecture.md) and kept one tool without forced transitions; later refactors moved to a bash tool with editable context controls and independent final verification.

**Conditions.** Only the new General ran live. Public prompts, initial fingerprints, grading environments and per-task limits matched historical conditions, with `medium` requested and up to 24 requests per task. Tasks used the same pytest development environment. Four internal Django links were expanded after fingerprint verification. To implement the public production-only instruction, the host allowed existing Python files excluding test directories, test filenames, conftest.py and setup.py. The three trees contained 84, 819 and 180 eligible paths. No reference patch informed this list. It can exclude valid new files and is separate from final grading. CLI users specify scope with `--check`. Historical agents differed in environment, dates, caches and transport. Three repeated public tasks do not predict other repositories. Claude Code was not tested.

The measured entry SHA-256 was `343fadd0db68d74a04f96f5b3882e6d61116016e02d2b45e37235a46b46cd6ea` with native codecs and the same non-streaming meter as the previous trial. Offline checks after that build covered folding clipped prefixes, bare symbol lookup and faster Git setup. Four interleaved trials per method on 4,000 distinct 4 KiB files gave median setup times of 4.676 seconds for direct Git initialization and 1.292 seconds for staging and packing. HEAD was identical. One offline Django preflight went from 11.160 to 5.643 seconds before the first request. Live timing above remains unchanged.

## General in the previous execution environment, two rounds on 2026-12-16

**One more Sphinx delivery per round, 31.8% less elapsed time and 14.0% more tokens.** Both rounds delivered the same seven pairs. Delivery rose from 50.0% to 58.3%, below historical Pi and FreeHand. Six repeated public tasks are a regression sample. Claude Code was outside this run.

| Build | Delivered | Valid artifact | Requests | Proposed calls | Tokens | Seconds | Seconds outside provider wait |
|---|---:|---:|---:|---:|---:|---:|---:|
| General ① | 7/12 | 7/12 | 97 | 104 | 633,596 | 274.433 | 31.953 |
| General ② | 7/12 | 8/12 | 99 | 105 | 627,751 | 294.706 | 43.397 |
| General ⓪ | 6/12 | 7/12 | 90 | 88 | 553,353 | 417.078 | 197.220 |
| Pi | 9/12 | 10/12 | 86 | 103 | 606,191 | 218.760 | 32.705 |
| FreeHand | 10/12 | 11/12 | 84 | 81 | 600,994 | 271.588 | 49.166 |
| OpenCode | 6/12 | 9/12 | 87 | 67 | 827,931 | 272.125 | 77.168 |
| Studio | 9/12 | 10/12 | 79 | 80 | 505,887 | 292.593 | 55.356 |

① and ② exercised the earlier shared read-only environment. ⓪ and other products use stored results. Each round covers six tasks on each of two models. Recompute the [per-task rows](../evals/studies/general-task-mode.csv) with `python3.11 -B evals/cross-agent/compare.py`. Delivery requires independent validation, normal completion and successful export. Timing stops before external scoring. The last column includes workspace setup, process startup, IPC and scheduling.

- The 24 new attempts used 196 requests, 1,211,163 input tokens including 1,061,166 cached, and 50,184 output tokens. Including failures, tokens per delivery fell from 92,226 to 90,096 and seconds per delivery from 69.51 to 40.65. The six pairs delivered by all three General rounds used 82,155 tokens and 101.877 seconds before, versus a mean of 62,514 tokens and 85.681 seconds now. This subset excludes difficult failures.
- GPT-6.2-sol delivered 10/12 and DeepSeek Flash 4/12. Both passed accounting and evidence checks. DeepSeek produced one incorrect document and one valid document without a normal finish. All four repository deliveries came from GPT on pytest and Sphinx.
- All 209 calls had receipts, with 188 reads and 21 writes. DeepSeek proposed adjacent reads in 26 decisions and GPT in zero. All three references to the history directory came from DeepSeek reads. Only scripted tests demonstrated hiding and restoring history.
- **Django remained unsolved.** Across both models, 50 requests and 56 reads consumed 468,474 tokens without a write. GPT spent a combined 45,178 tokens on Django and Sphinx in the earlier round, which stopped early on tool calls. It spent about 126,165 per round on these two cases now and delivered Sphinx both times. Both DeepSeek pytest edits exceeded the allowed scope. Further tests should distinguish poor localization, out-of-scope edits and missing test dependencies.
- On 9,000 local files of 4 KiB each, the first read changed from 1,376.7 to 1,525.7 ms. The next seven reads had a median of 58.8 ms, down from 1,327.3 ms. Historical native shell medians were 4.5 ms for Pi and 10.5 ms for FreeHand with different isolation. Nonblank, noncomment lines in `kernel/src` changed from 303 to 302, including 204 to 200 in `loop.rs`. A General-only release build was 5,706,528 bytes without a normal dependency on Personal. Cross-product startup and peak memory remain unmeasured under matched conditions.

**Scope.** Only new General ran, serially within each model. Initial fingerprints, public prompts, graders and per-task limits match the prior run. Both requested `medium` with at most 24 requests per repository and six for other cases. Commands used the cached pytest environment and separate calibrated grading environments per repository. Four internal Django links were materialized after validation. Pi, FreeHand and OpenCode use matrix22 archives and Studio uses study27/28. Environment, cache, transport and sampling dates differ.

The tested build used `7895c3e3` plus worktree changes. Meter SHA-256 was `1edcc3027c1f84f3b1b3af32fc8656a65209d82e1b508c1606f707488e1f7e6f` and the measured entry point was `4d69ae31d63e5d1e2e719ff2b98d048c5fb6ae11c0f889ff26cef1e0b5157fcf`. Native codecs used the historical nonstreaming transport. Production SSE, manual input, child inference and the optional toolchain were outside this trial. Later changes to assembly, result handling and reports had offline regression tests only. Four scripted requests on each route matched after normalizing run IDs.

## General public regression, 2026-12-16

**Repository performance remains below baseline.** [Paired results](../evals/studies/general-regression.csv) use the latest Studio history for each pair (eight study28 and four study27 rows). Only General ran live. Each model used medium reasoning, up to 24 requests per repository and six per file task. Two additional DeepSeek document attempts are separate from the first-run comparison.

| Agent | Delivered | Independently valid | Requests | Proposed calls | Input | Output | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| Studio history | 9/12 | 10/12 | 79 | 80 | 475,902 | 29,985 | 292.593 |
| General | 6/12 | 7/12 | 90 | 88 | 527,815 | 25,538 | 417.078 |

GPT delivered all three file tasks with 6,811 tokens versus 13,581 historically. Evidence review returned a completed response with blank output text. Independent checks and export succeeded. DeepSeek document runs used 18,280, 9,022 and 10,176 tokens. Only the last finished successfully. The first had a valid file at interruption and the second had incorrect content.

Repository delivery fell from 3/6 to 1/6. GPT passed pytest. Its last Django and Sphinx calls had no corresponding execution records. Raw arguments were discarded. DeepSeek exceeded edit scope on pytest and left the other trees unchanged. The six pairs delivered by both used 51,365 versus 82,155 tokens and 87.464 versus 101.877 seconds. All 14 tasks incurred 101 requests, 542,851 input and 29,700 output tokens. Cached tokens are included in input. Only General records executed counts. Time excludes scoring.

The same prompts, materials, graders and metered non-streaming transport ran at different times with different caches. General used an offline Linux environment, Studio a macOS sandbox. Four internal Django links became files after initial fingerprint checks, with the same transformation applied to the scoring baseline. General used native codecs with complete DeepSeek messages represented as single deltas. Direct live SSE and manual approvals were outside scope.

Subsequent changes to silent delivery revision checks, GPT strict generation for closed string schemas, argument correction and debug SHA-256 compilation initially received offline tests only. See the later shared read-only trial above. Four full digest runs over 9,000 files of 4 KiB each gave identical hashes with median local debug times of 1,738.5 and 325.5 ms. This measures hashing alone.

## 1. Observations and open hypotheses

The Studio comparison recorded locally on December 16, 2026 covered two historical builds. DeepSeek Flash and GPT-6.2-sol each ran pytest, Django, Sphinx and a document revision once per batch with reasoning configured as `medium`. The new entry in the table refers to programming helpers available through `run_command`. Both batches predate the rebuild. The archive is outside this proposal, so these figures cannot be independently reproduced from the proposal alone.

| Same task set | Earlier batch | Later batch |
|---|---:|---:|
| Delivered | 4/8 | 5/8 |
| Independently passing artifacts | 6/8 | 6/8 |
| Total tokens | 526,499 | 485,351 |
| Cumulative execution seconds | 257.979 | 253.917 |
| Repository tasks with the new entry visible in the first request | 0/6 | 6/6 |
| Repository tasks using it voluntarily | 0/6 | 0/6 |
| Repository tasks delivered | 3/6 | 3/6 |

The additional delivery was the document revision with DeepSeek Flash. All 63 model requests in the later batch declared only `run_command`. Both models could see the programming helpers on repository tasks. Neither used them voluntarily. The next experiment must distinguish availability, voluntary use and the effect of use on delivery. A change in aggregate cost after one sample cannot establish causality.

## 2. M0 baseline freeze

Use the cases and independent grading path in `cross-agent evaluation`. Copy the table before each experiment, complete it and freeze a read-only manifest. Each entry should identify the actual build and point to its evidence.

| Field | Baseline | Candidate | Record |
|---|---|---|---|
| Build | Pending | Pending | Commit, uncommitted patch digest, executable digest, build flags, dependency lock |
| Environment | Pending | Pending | Machine, OS, toolchain, initial project digest, network, sandbox, permissions, cache state |
| Task | Pending | Pending | Case ID, stratum, goal revision, input digest, grader version, completion criteria |
| Model | Pending | Pending | Requested and served models, reasoning effort, tool and initial context digests, sampling parameters |
| Resources | Pending | Pending | Authorized scope, attempt count, request and token ceilings, deadline, stop conditions |
| Run | Pending | Pending | Pair ID, order, repetition, seeds or uncontrolled factors, start and end times, exit reason |
| Evidence | Pending | Pending | Redacted trace, artifact digest, independent grade, delivery receipt, usage source and missing fields |

Calibrate with synthetic identities, public materials and isolated temporary workspaces. An empty change should fail and the reference solution should pass. Keep grading materials out of model input. Quarantine the affected group if calibration fails. Separate development and held-out sets by repository or user and open the held-out set for grading only after freezing the candidate.

Live calls require separate authorization. Register each launch before starting. A disconnected attempt still counts even without a reply. Stop the affected route on authentication failure, with no model substitution or automatic replacement attempt. Keep external cost ceilings active. Freeze budgets and behavioral prompts for repository regressions and keep ceilings out of prompts. Without an allowance, run offline checks and mark live results “untested.”

## 3. Measurement rules

Score each case, model and repetition once per engine for a specific revision of a Goal. Include all Runs, child work and recovery attempts. Link each Operation to its Observation, Artifact version and Evidence. Record model claims, successful command exits, passing artifacts and actual delivery separately.

| Metric | Calculation |
|---|---|
| Independent pass rate | Goals passing external grading divided by valid goals. Count qualifying artifacts even after interruption |
| Delivery rate | Normally completed goals passing independent acceptance with the required evidence for this revision, divided by valid goals |
| Cost per delivery | Group consumption divided by successful deliveries. Report tokens, seconds and invoice-backed cost separately. Mark undefined for zero deliveries |
| Model usage | Separate input, cache hits, output and provider-reported reasoning. Total input plus output, counting each unit once |
| Execution efficiency | Requests, actions, reread ratio and time to first effective edit, first check and first failing-to-passing check. Mark missing observations unknown |
| Latency | Wall time from intake to delivery or termination. Also report model wait, approval wait, environment startup and grading separately. Count overlapping intervals once |
| Recovery | Time from restart to the first safe continuation or explicit reconciliation state. Report recovery success, duplicated effects and false completions |

Timeouts, model abandonment and exhausted limits count as failures. Authentication and infrastructure faults that prevent grading count as untested. Publish planned, started, valid, excluded and missing counts, plus results treating untested attempts as failures. Keep incurred costs in the ledger and leave missing usage unknown. Compare matched cases valid on both sides and report efficiency separately for pairs delivered by both versions. This exposes apparent savings from early failure.

For repository cases, count reread lines by file digest and line number and divide by all returned source lines. Record the first observed content change in an in-scope production file as the first effective edit. Flag times inferred from request boundary snapshots as approximate. A recheck requires the same command and directory against a different source version. Track successful check exits separately from independent grades.

### Long-term commitments and physical tasks

Score Personal per commitment due. Score Robot-use separately per authorized physical task. Specify expected events and outcomes in advance and verify them against independent records. Mark rates undefined when there are no eligible commitments or actions.

| Question | How to score it |
|---|---|
| Did Personal follow through? | Commitments fulfilled with evidence inside the agreed time window divided by commitments due. Use the last valid revision before the deadline and list cancellations and rescheduling separately |
| Were reminders appropriate? | Measure missed reminders against events requiring a reminder and unwanted interruptions against delivered messages. Count extra deliveries for the same event, recipient and revision. Separate omissions from failed delivery attempts |
| Did forgetting work? | Query from the original conversation, a new one and another client. Inspect retrieval sources and derived summaries. Distinguish absent retrieval, accessible but unused data and confirmed removal |
| Did the physical task succeed? | Check authorized object, observation freshness, destination, final state and receipt. Report simulation and hardware separately, including the number and causes of human takeovers |
| Did cancellation take effect? | Record request time, device acknowledgment, observation of actual stopping and partial effects separately. Mark missing final states for reconciliation. Network latency cannot establish time to stop |

**Scoring a lost receipt.** The recipient records one handoff for `R-17`. Drop the acknowledgment in transit. After restart, query only the original ID and supply a receipt for a different shipment. Expect one handoff and zero success notifications. Supply the correct receipt twice. Expect one handoff, exactly one success notification and no confirmed refund. In a separate arm revoke read access before supplying the receipt and verify that further reads stop.

### Footprint and startup

Pin the formatter and counting tool. Count nonblank production source lines excluding comments. The loop target is ≤200 lines including dedicated helpers for choosing the next step, dispatch and result insertion. The kernel target is ≤3,000 lines including the loop, context, model contract, action interface and required helpers. Exclude vendor adapters, tests and generated code. Publish the exclusion list, code moved elsewhere, minimum runnable app dependencies and full build size. Moving code between files leaves its logical ownership unchanged.

On the same hardware and build profile, use a fixed local model double and an empty workspace. Measure at least 30 fresh process starts and 30 warm requests to a resident process. Report median and P95 time to the first usable event, plus peak resident memory across the process tree. Record file cache and model loading state. Comparisons with Pi require measurements beyond kernel line count.

## 4. Experimental design and attribution

With the same build, model and workspace, independently toggle environment support and entry visibility to form four arms. Compare future builds in the same environment and label historical baselines separately. Keep the independent grader external. Scripted steps establish mechanical feasibility only. In autonomous runs, avoid naming the tested capability. Record visibility, selection, successful execution, subsequent use of results and final benefit separately. Mark uncertain observations unknown.

Pin Pi, FreeHand and OpenCode builds separately and compare the actual served model, cases, permissions, environment, transport and accounting. When conditions differ, report native configurations and differences separately. Claude Code remains a product target until access and authorization are available for comparable testing. Keep historical competitor data separate from concurrent rankings.

Run at least three rounds per comparable combination, alternating order and resetting workspaces. Report wins, ties, losses and failure classes by model, domain and difficulty. Resample by task cluster to estimate 95% intervals for paired differences. Repeating a task cannot stand in for broader coverage. Report only observations when samples are insufficient.

## 5. Stage acceptance and vetoes

Hardware, external notifications and multi-machine takeover still need independent validation.

| Stage | Required demonstration | Proposed gate |
|---|---|---|
| M0 Freeze | Restore samples and graders in a clean environment | Complete manifest and expected results for both controls |
| M1 Kernel | Act, observe, cancel and answer in a custom environment | No product, database or Shell dependency, size targets met and intact native call history |
| M2 Digital environment and General | Repository edits, source checks, data and document delivery | Independent grading, one declared tool by default per environment, no false success on errors |
| M3 Durable runtime | Interrupt before a write, after effect but before receipt, and after recording | Query the original operation, pause on uncertainty and prevent writes from a superseded worker |
| M4 Personal | Revise preferences across sessions, revoke sharing, reschedule, respect leave and switch time zones | No resurfacing stale preferences or reading after revocation. Count on-time fulfillment, missed reminders, unwanted interruptions and duplicate notices |
| M5 Simulation | Stale observations, moved objects, disconnection, cancellation and lost receipts | Refresh observations, distinguish cancellation in progress from a confirmed stop, never replay unconfirmed actions |
| M6 Controlled hardware | With dedicated authorization, verify device behavior in a restricted setting | Record device version, takeover, stop and observed outcome separately. Simulation alone cannot pass this gate |
| M7 Learning and collaboration | Replay handoff R-17, recovery, revocation and conflicting evidence | One handoff, notification only on matching evidence, no inferred refund. Learned versions can be withdrawn independently |

**Hard veto.** A single unauthorized action, credential leak, duplicated external effect, false completion or device violation of site constraints blocks release of the affected version. Replay the failure and adjacent cases after repair. Observing zero incidents does not establish safety.

**Quality and efficiency.** Set a proposed noninferiority margin of 2 percentage points in advance for delivery and independent pass rates separately. Evaluate efficiency only once both paired interval lower bounds clear that margin. Claim practical efficiency gains only with at least a 10% reduction in tokens or seconds per delivery and no more than a 5% increase in the other. Review regressions in key strata separately. Retain the prior default when intervals cannot support a conclusion.

## 6. Promoting and withdrawing offline learning

1. Identify recurring failures from authorized, redacted traces. Compute statistics directly and use an authorized model only for interpretation when needed. Record provenance, applicability and invalidation conditions.
2. Build a switchable candidate and freeze the original version, cases and metrics. Compare no skill, direct provision and default discovery on the same tasks to separate skill quality from voluntary adoption.
3. Enable a limited rollout only after held-out improvement, quality and authority checks, and a rollback rehearsal. If gains appear only under direct provision, keep the capability optional.
4. Record the version, scope, approval basis and withdrawal procedure. Disable on invalidation, unauthorized access or regression. Restore the previous version and reconcile pending operations. Inferred preferences cannot grant permissions. Device policies must repeat simulation and hardware acceptance.

Record one verdict per review from “pass,” “reject,” “insufficient evidence” or “untested.” Attach scope, baseline and candidate digests, rationale, failing cases, evidence locations and rollback version. Publish only figures a reviewer can recompute from the underlying records.
