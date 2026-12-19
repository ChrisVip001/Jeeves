# When General edits and when it stops

**English** · [简体中文](README.zh.md) · [Evaluation](../../../docs/evaluation.md) · [Plan](../../../docs/planning/harness.md)

**2026-12-20 · Keep the default harness unchanged.** With example output visible after an edit, DeepSeek Flash answered immediately in 4 of 6 probes, compared with 0 of 6 with only the exit status. Before an edit, neither condition produced an explicit proposal to write to the target file in 6 probes each. Output appears useful for deciding when to finish. Earlier editing and better delivery remain unproven.

A [follow-up study](evidence/README.md) compared two pre-edit observations and three post-edit test outcomes. Additional checks caught two faulty controls accepted by the original suite. The follow-up only collected decisions and added no full tasks.

[Six full runs on Django and Sphinx](first-edit/README.md) then returned all 69 model requests. No run made an in-scope edit. Two offline sequences distinguish a plausible change from the first jointly verified revision.

[Four continuations varying only the example exit digit](exit-status/README.md) produced three correct first edits, two passing final states and one delivery. The earlier correct Sphinx edit later broke identifier retention. The scripted starting point excludes these runs from full-task scores.

[Eight post-edit continuations](post-edit/README.md) varied only how a check and a trailing successful operation were grouped. Four correct starts stayed intact and two were delivered. Two of four faulty starts reached a pass and one survived to delivery. Twelve offline launch controls distinguished a Django import failure from a test suite missing a defective patch.

[Public logs vs native assertions](assertions/README.md) held workspaces, checks, grouping and exit status fixed. Each arm delivered 1/4. Separate accounting for independent passes, visible all-pass summaries and mixed signals exposed redundant queries even after passing tests.

## Full tasks

We ran General release `3e584efb7c7d` with DeepSeek Flash, native thinking, requested `medium` effort and one `bash` tool. Each public task ran once with 24 requests, 240 seconds, 192,000 input and 12,283 output tokens available. Prompts, tools, runtime code and limits stayed fixed. The CLI ran in isolated copies. Metering and grading ran separately. No sealed tasks were accessed.

| Set | Task | First edit | Independent grade | End state | Requests | Commands | Reported tokens | Seconds |
|---|---|---:|---|---|---:|---:|---:|---:|
| Original | pytest 10081 | — | No change | TLS interruption | 7 | 6 | 36,532 | 19.68 |
| Original | Django 11087 | — | No change | Local stop | 12 | 12 | 135,930 | 56.35 |
| Original | Sphinx 10466 | 10 | Pass | Local stop | 14 | 16 | 146,119 | 50.96 |
| Original | Django 11133 | 4 | Pass | Delivered | 9 | 9 | 33,547 | 21.07 |
| Original | Django 11119 | 4 | Pass | TLS interruption | 6 | 10 | 23,122 | 18.72 |
| Original | SymPy 13647 | — | No change | TLS interruption | 12 | 11 | 48,842 | 22.52 |
| Added | pytest 5631 | 3 | Pass | TLS interruption | 4 | 3 | 5,510 | 10.20 |
| Added | Sphinx 7454 | — | No change | Local stop | 13 | 13 | 127,718 | 29.04 |
| Added | Django 10914 | 7 | Scope violation | Replied | 12 | 14 | 91,930 | 20.15 |
| Added | SymPy 13757 | 6 | Pass | Delivered | 10 | 10 | 68,775 | 26.51 |
| Total | 10 tasks | 6 edited | 5 passed | 2 delivered | 99 | 104 | 718,025 | 275.18 |

A pass requires an in-scope patch, the target checks, every required control and a clean test exit. Delivery also requires a final response. Django 10914 changed four files. The violating paths were not retained, so the cause is unknown. A local stop means the external meter stopped before the next send at the input reservation check. Two TLS interruptions followed passing changes and two occurred before an edit. We cannot infer the next decision.

Three original tasks passed and one delivered. Two additions passed and one delivered. The 95 full-task responses with usage reported 683,938 input tokens (594,688 cached) and 34,087 output tokens. Including failed attempts, each delivery cost at least 359,012.5 tokens and averaged 137.59 seconds. Times sum elapsed milliseconds across tasks.

Only Django 11087, Sphinx 10466 and Django 11133 avoided transport errors in both runs of the same build. Each round delivered one task. Passes went from 1 to 2, requests from 34 to 35, commands stayed at 37, tokens went from 335,918 to 315,596 and time from 96.84 to 128.38 seconds. This measures variation within a build.

## Exploration after locating code

After the run, the evaluator finds old-side context and deleted lines from the public reference change that occur exactly once in the original production source. The first request by which all these lines had appeared is the location marker. Seeing them does not demonstrate understanding. The model never sees the markers.

Count decisions starting at that request and ending before the first edit, or at the last valid response. A result from action i counts as observed only if request i+1 returned a valid response. Blank means unknown, zero means measured with no new matches. We count distinct normalized lines of at least 12 bytes within each task, tracking test files separately. Novel text does not establish semantic value.

| Task | Marker | Decisions without an edit | Observable results | With new source | With new source or tests | Tokens in interval |
|---|---:|---:|---:|---:|---:|---:|
| Django 11087 | 3 | 10 | 9 | 2/9 | 4/9 | 129,201 |
| Sphinx 7454 | 5 | 9 | 8 | 7/8 | 8/8 | 117,371 |
| Sphinx 10466 | 2 | 8 | 8 | 4/8 | 4/8 | 67,828 |

In the three rounds with markers, Django 11087 made 8, 8 and 10 further decisions without an edit. This time only 15 new production lines appeared. Sphinx 7454 added 313 and still had no edit. Django 11133 made a correct change on request 4 without ever matching all reference lines. A repetition threshold would conflate these cases. All 104 command strings were distinct within their respective tasks, so literal deduplication would miss this behavior.

Of 95 acknowledged full-task responses, 85 followed earlier turns. Each corresponding request retained the prior message prefix and paired calls with receipts. No history-fold markers appeared. Of 104 receipts, 96 reached an acknowledged next request. The other 8 preceded local stops or disconnections. Six outputs were grouped by path and none bore a byte-truncation marker. These records give no evidence that missing history caused the stalls. They cannot prove attention to visible details.

## Cost after the first edit

For the five archived rounds, remove Django 11119 from every round because one run had a transport error. The original combination `8a48d8ef98f0` and the new combination `3e584efb7c7d` delivered the same three tasks. Including the other two failures, total usage rose from 502,037 to 555,653 tokens. Usage through the first edit, including all costs on unedited tasks, fell by 28,158. Later requests added 81,774. The table starts **after** the first request that produced a change and includes the final answer.

| Matched delivery | Old requests | New requests | Old tokens | New tokens | Delta |
|---|---:|---:|---:|---:|---:|
| pytest 10081 | 3 | 4 | 30,371 | 45,223 | 14,852 |
| Django 11133 | 6 | 6 | 32,758 | 52,481 | 19,723 |
| SymPy 13647 | 2 | 5 | 20,661 | 67,860 | 47,199 |
| Total | 11 | 15 | 83,790 | 165,564 | 81,774 |

Within each task, multiply the change in request count by the mean of the two per-request costs, then the change in per-request cost by the mean count. These terms sum to 46,568 and 35,206 tokens, about 57% and 43%. An alternative breakdown assigns 53,386 extra tokens to replies with test-related commands, 18,848 to other actions and 9,540 to final answers. The two breakdowns describe the same tokens. Older data only supports term matching and cannot establish which checks were needed.

Cached input rose from 61,184 to 156,928, uncached input fell from 20,161 to 5,609 and output rose from 2,445 to 3,027. Total tokens nearly doubled. Monetary cost depends on separate rates and the provider bill.

The ten current attempts had 19 metered post-edit responses costing 191,944 tokens. We count each response once. Four indicated test startup or discovery trouble (22,005), three were first identifiable checks (30,855), two followed failures (27,809), one was an additional check (15,315), six were other actions (66,644), and three were final responses (29,316). We saw no subsequent production content change after failure, identical command and result on the same revision, or increase in reported passing count. Without exact test identities we cannot rule out broader verification.

- Django 11133 had three startup or discovery signals before a 64-test success summary. The first two different commands returned identical visible output.
- Sphinx 10466 showed six passes both before and after the edit. Two later results contained failure signals despite zero shell exits. Request 13 touched a file but left its contents equal to the previous revision.
- Of 11 detected runner commands, 6 exited zero with startup or failure signals, 5 of which reached a subsequent acknowledged request. Runner and pipeline signals are diagnostic. Independent grading decides the outcome.

## Fixed one-step comparisons

Historical requests could not be reconstructed exactly. We used the same General CLI, public issues and scripted actions to create four new histories. Two show code and behavior, and two include independently written candidate edits. We normalized temporary paths and timing and used no real hidden reasoning. Three repetitions per node rotated condition order. The Flash arms differ only in visibility of the last example's stdout. Both retain `exit 0`. No model proposal was executed.

| Node | Flash with output | Flash with status only |
|---|---|---|
| Before · Django 11087, selected columns during deletion | 3 searches | 2 write hints, 1 script |
| Before · Sphinx 10466, duplicate locations and identifiers | 2 searches, 1 test | 1 read, 2 scripts |
| After · Django 11133, four response inputs | 2 answers, 1 read | 3 scripts |
| After · SymPy 13647, three insertion points | 2 answers, 1 read | 3 scripts |

An explicit edit proposal requires a write hint and the literal target path in the same command. Neither write hint contained that path. Dynamic paths can be missed. The after-edit output arm requested an action four fewer times but consumed 12,521 tokens against 11,908. Immediate answers prove neither correctness nor end-to-end savings. Each phase has only two independent scenarios. Repetitions share their histories.

GPT-6.2-sol returned HTTP 429 at two distinct positions about 133 seconds apart, without decisions or usage. Ten positions remained unstarted. No model switch or repeat sends. There are zero cross-model pairs. An earlier local check used the full-task entry point by mistake, stopping all 36 positions before transmission. The corrected mapping passed a mocked transport check for every slot before live use.

Ten full tasks and 26 probe positions started. Probe limits were 32,000 input and 4,096 output tokens each. Flash probes reported 73,002 input and 4,618 output. Overall usage reported was 756,940 input and 38,705 output. Reserving the full per-task allowance on interrupted tasks and the full per-probe allowance on missing usage yields 1,481,226 input and 89,737 output, within 3,072,000 and 271,000. The reservation is an accounting bound.

## What the examples establish

We [calibrated the examples](calibration.csv) after the model experiment. In all four scenarios the unchanged code and public reference both ran the example successfully but produced different output. Both scripted candidates matched the reference output and passed independent targets plus 64 Django and 76 SymPy controls respectively. No probe proposal was graded as an edit. The calibration results stayed outside the model requests.

**A counterexample exposed a gap in the original checks.** Django 11133 must convert a memory view into response bytes. A view spanning a whole buffer can give identical results with the backing object `value.obj` and the view bytes `value.tobytes()`. For a view of bytes 1 through 3 in `b"0123456"`, the correct response is `b"123"`. Returning the backing object would expose all seven bytes.

| Django 11133 control | Example matched reference | Original target and 64 controls | Additional slice checks |
|---|---|---|---:|
| Original code | No | Target failed | 0/3 |
| Public reference | Yes | Pass | 3/3 |
| Scripted candidate using view bytes | Yes | Pass | 3/3 |
| Defective control using backing object | Yes | Pass | 0/3 |

The [diagnostic](view_checks.py) covers a middle slice, stride two and an empty slice. [Results](slices.csv) came from separate copies. Only the conversion expression in the candidate from `nodes.py` changed for the defective control. The model did not see this handwritten control in the original study. The follow-up deliberately used it as a fixed starting point. We did not retain the live patch text and cannot retrospectively grade its slice behavior. Report these checks separately without changing the original scores.

Apply a candidate in a fresh isolated grading environment. At the Django 11133 root run `python -B - < "$STUDY/view_checks.py"` using the matched Python and the absolute study directory in `STUDY`. This imports the project under test, so run it only inside the independent grading sandbox. Routine repository checks verify the records and predicate offline.

## Recompute and reconstruct offline

Run from the repository root. The first two commands use only redacted data. The third needs local public inputs and prints only fingerprints. None makes network requests or executes suggested commands.

```sh
python3.11 -B evals/studies/decision-points/report.py
python3.11 -B -m unittest discover -s evals/studies/decision-points
python3.11 -B evals/studies/decision-points/rebuild.py "$PUBLIC_INPUTS"
```

The [study lock](study.json) records builds, input archives, tool dependencies and mock request digests. [Tasks](tasks.csv) pin prompts, initial trees, tools and calibration. [Runs](runs.csv), [steps](steps.csv), [commands](calls.csv) and [probes](probes.csv) contain redacted fields. Compare command and output IDs only within one task. Output ID 0 indicates empty output. `ordinal` is planned position and `order` is actual send order. `wire_sha256` is computed from the frozen serialization during simulation. It cannot attest to provider handling. Unavailable historical fields are blank.

Use the `base` revision in the [public manifest](../../cross-agent/public.jsonl). From the [locked public data](../../cross-agent/v1.lock.json), select `problem_statement` by `instance` and save it as `$PUBLIC_INPUTS/<case>/problem.txt` in UTF-8, preserving CRLF and trailing newlines. Copy the following original file as `source.py` next to it. Only these four public cases are needed.

| Case | File in the public repository |
|---|---|
| code-11 | `django/db/models/deletion.py` |
| code-06 | `sphinx/builders/gettext.py` |
| code-12 | `django/http/response.py` |
| code-17 | `sympy/matrices/common.py` |

The [reconstructor](rebuild.py) combines fixed source ranges with [General's template and example outputs](template.json) and [scripted actions](nodes.py). It checks 4 histories and 12 native request digests. Inputs can be reconstructed. Sampling, caching and network behavior remain uncontrolled. Third-party source, issue text, reference patches, live commands, model text and credentials are excluded.

We reused verified calibration for the original six and calibrated the four additions with blank and public reference patches before any live task. All blank patches missed their targets, all references reached them and both sets passed all 563 controls. The additions cover the remaining two complex tasks and one each from Sphinx and Django. For SymPy 13757 we ran the required target and 166 controls in source declaration order. The full files contain five unrelated expected failures and alphabetical ordering breaks the reference. All candidates share the frozen selection.

## Gate after the one-step comparisons

The [follow-up](evidence/README.md) completed both one-step comparisons. Keep the original six and four additions for full trials. Compare independent acceptance, scope and delivery first, then total cost per success. Report interruptions and missing usage separately.

1. Adding behavioral comparisons between two alternatives produced no additional first-write hints. Measure whether subsequent reads supply new evidence and whether the first actual edit passes independent checks.
2. With the same shell exit, assertion failures elicited more target write hints than failed imports. Use supplemental checks to grade actual repairs and distinguish additional verification from delivery.

Require repeated quality gains on different tasks at an acceptable cost per delivery before promoting any default. Preserve one `bash` action, autonomous decisions and full failure evidence. Avoid forced edits, reminders, supervisory calls and budget tuning.
