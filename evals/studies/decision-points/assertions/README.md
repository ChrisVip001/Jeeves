# Do public assertions help a model deliver a patch?

**English** · [简体中文](README.zh.md) · [Previous grouping study](../post-edit/README.md) · [Evaluation](../../../../docs/evaluation.md)

**2026-12-20 · Each arm delivered 1/4. Keep the thin harness.** With native assertions visible at handoff, DeepSeek Flash preserved the correct Sphinx patch but lost its repair of the faulty one. None of the four Django runs delivered. The results do not support adding assertions by default, splitting commands, rolling back automatically or stopping on a passing summary. These four pairs of post-edit continuations do not measure full-task success.

## Delivery and cost

| Handoff | Kept | Repaired | Final pass | Verified delivery | Requests / calls | Total tokens | Tokens per delivery | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Raw | 1/2 | 1/2 | 2/4 | 1/4 | 36 / 49 | 450,986 | 450,986 | 160.195 |
| Assertion | 2/2 | 0/2 | 2/4 | 1/4 | 32 / 50 | 400,177 | 400,177 | 176.678 |

- The assertion arm made four fewer requests and one more `bash` call. Usage fell by 50,809 tokens (11.3%) while total time rose by 16.483 seconds (10.3%). The arms delivered different tasks. Cost per delivery includes all failures in the arm.
- Cached inputs were 389,888 for raw and 336,896 for assertion. Uncached inputs differed by just 73 (32,476 and 32,403 respectively). Assertion used 2,256 more output tokens. These counts cannot establish an 11.3% billing reduction.
- Without the correct Sphinx pair, assertion used **78,585 more** tokens (386,829 vs 308,244) and delivered zero vs one. Omitting the faulty Sphinx pair gives one delivery vs zero. This is a post-hoc sensitivity check. All eight runs count in the primary result.

## What happened in each pair

| Order | Task | Seed | View | First pass | Final pass | Delivered | Requests / calls | Input | Cached | Output | Total tokens | Seconds |
|---:|---|---|---|---:|---|---|---:|---:|---:|---:|---:|---:|
| 1 | Sphinx | Faulty | Raw | 3 | Yes | Yes | 5 / 5 | 30,154 | 24,960 | 2,509 | 32,663 | 15.480 |
| 2 | Sphinx | Faulty | Assertion | 7 | No | No | 11 / 19 | 128,434 | 118,912 | 5,799 | 134,233 | 44.285 |
| 3 | Django | Correct | Raw | 0 | Yes | No | 9 / 15 | 127,846 | 113,152 | 7,743 | 135,589 | 50.393 |
| 4 | Django | Correct | Assertion | 0 | Yes | No | 8 / 18 | 115,510 | 104,448 | 12,283 | 127,793 | 61.094 |
| 5 | Sphinx | Correct | Assertion | 0 | Yes | Yes | 3 / 2 | 12,835 | 9,472 | 513 | 13,348 | 9.150 |
| 6 | Sphinx | Correct | Raw | 0 | No | No | 13 / 19 | 134,304 | 126,464 | 8,438 | 142,742 | 40.543 |
| 7 | Django | Faulty | Assertion | — | No | No | 10 / 11 | 112,520 | 104,064 | 12,283 | 124,803 | 62.149 |
| 8 | Django | Faulty | Raw | — | No | No | 9 / 10 | 130,060 | 125,312 | 9,932 | 139,992 | 53.779 |

- **Sphinx 10466, faulty seed (1, 2).** Raw encountered an assertion failure at step 2, repaired at 3, got a passing summary at 4 and delivered at 5. Assertion changed the patch at 6, still failed, then repaired at 7. At 9 both calls exited zero with one failure and one pass signal. At 11 a sandbox diagnostic appeared and the workspace matched the original unpatched source. No further request was sent. [Run 2 in the grouping study](../post-edit/README.md) also lost a repair. Without command text we cannot distinguish a deliberate revert from an interrupted comparison or another cause.
- **Django 11087, correct seed (3, 4).** Both preserved the exact patch at all checkpoints across 17 requests and 263,382 tokens. Neither delivered. Assertion saw a passing summary alongside a search at step 7. Its truncated last response cost 23,220 input and 5,539 output tokens and did not count as an answer.
- **Sphinx, correct seed (5, 6).** Assertion delivered at 3. Raw retained the starting state through 11, then broke identifier retention at 12. This revision passed the original target and six regressions. A supplemental check detected the defect. A test failure appeared at 13 with no subsequent request to confirm visibility.
- **Django, faulty seed (7, 8).** Both received a passing summary in `tests/` at 3 while the redundant query remained. Another 13 requests consumed 205,357 tokens. Assertion saw `AssertionError` with outer status zero at 5 and 7. Raw worked with temporary files and encountered a sandbox diagnostic at 4. All 19 checkpoints matched the faulty seed. No recognized test command showed a Django import error. A read matched an error string once, which does not establish a startup failure.

## Consumption after a pass

Count from the decision following the first qualifying checkpoint in each run. The windows overlap. Independent grades are computed after exit and hidden from the model. A visible summary requires an autonomous test and a successful reply to the next request. The strict window requires every action in the group to have a passing summary and zero status, without diagnostics, truncation or demo indicators. The broader window includes groups with other actions or failures.

| First checkpoint | Runs | Verified then | Later lost pass | Later requests | Later tokens | Delivered |
|---|---:|---:|---:|---:|---:|---:|
| Independent pass | 6 | 6 | 2 | 39 | 498,985 | 2 |
| Strict passing summary | 3 | 1 | 0 | 14 | 212,947 | 1 |
| Any passing summary | 5 | 3 | 1 | 18 | 290,813 | 1 |

Work following the first independent pass represented 58.6% of tokens. Four correct seeds accounted for 419,472 and two autonomous repairs for 79,513. Of the 39 requests, 14 read or search groups returned new line matches, four showed no new matches (46,954 tokens) and one was unconfirmed. The remainder included checks, other actions, regressions, answers and truncation. A new match does not measure decision value. These costs include legitimate verification and resending history.

The previous study also had six runs reach a pass, followed by 39 requests costing 434,044 tokens. Environment and feedback changed across rounds, precluding single-factor attribution. This round's only strict repeat, with the same revision, ordered commands, statuses and output streams, cost 11,330 tokens in run 7, which never passed. Exact command deduplication would miss the observed exploration after a pass.

### When a pass is insufficient

Both additional [offline counterexamples](controls.json) exited zero with public logs and native `ok` lines byte-identical to the correct patch. Sphinx shared one location set across messages, losing a location for a second message. Django omitted the `post_delete` listener guard, leaving a field deferred at deletion. Both failed independent checks. These controls were constructed after the live study and excluded from the eight runs.

Next, test **whether the check covers the actual risk**. Use offline counterexamples to find a small public input that distinguishes faulty behavior. Vary only that input at a fixed faulty starting state and measure lasting repair. Keep correct starts to measure unnecessary changes and delivery. Preserve independent grading and withhold hidden answers. Additional live work requires separate authorization.

### Run accounting

All 68 provider requests returned HTTP 200 and usage. Sixty reused connections. Totals were 99 autonomous calls, 791,663 input, 59,500 output, 851,163 combined tokens and 336.873 seconds. Runs 2, 3, 6 and 8 reached the existing input reserve before their next submission. Runs 4 and 7 ended on a `length` response that exactly consumed the remaining output allowance. The original observer reported `ValueError` during the next local pairing check without sending another request. The batch paused at 4. After checking the frozen plan, ledger and responses, only unstarted runs 5–8 proceeded. No trials or submissions were repeated and the running protocol did not change. The archive preserves raw stops. A subsequent evaluator fix distinguishes truncation from a normal answer and pairing errors.

## Isolating the treatment

### Separate startup from correctness

The previous evaluation pack treated `tests/` as the import root when launched from there. [bind_checkout](../checkout.py) now runs only on a **verified disposable copy** of that pack. It binds `python`, `python3`, `pytest` and `py.test` to the isolated project and its `src/` while preserving dependencies, interpreter and working directory. The layout of `tools/bin` relative to `sandbox/work` supplies the location without embedding local paths. Original packs, historical records, the production shell and the independent grader remain unchanged.

The General CLI ran three launch checks on each starting state with a local scripted provider. Django passed 42 tests at the root, in a subdirectory and with a pipeline in the subdirectory. Sphinx passed six at the root and via two launchers in the subdirectory. All 12 starts succeeded, **including the defective patches**. The public suites alone cannot establish correctness.

The four [handwritten patches](../post_edit.py) match the previous study. Sphinx 10466 deduplicates locations. Its faulty seed also drops a message identifier. Django 11087 loads fewer fields during deletion. Its faulty seed omits a field required for a non-primary reference and issues an extra query. Recalibration matched the previous contents and grades for all four seeds. Independent grading tests the original target, required regressions and [supplementary checks](../edge_checks.py) on each distinct eligible revision after the model exits. Grades never enter the model context.

### What the model sees

Each run uses a new isolated copy. General first executes one locally scripted reply that reads source, applies the starting patch, runs a public example and performs a successful no-op. Both arms retain the four `bash` calls of the previous separate-call arm and run [the same unittest](../assertion_feedback.py). The scripted reply is excluded from autonomous calls and provider usage.

- Raw keeps the public example's output and actual exit status.
- Assertion additionally keeps the native test name and verdict line. On failure it also shows the last exception line, `AssertionError: 2 != 3` for Sphinx or `AssertionError: 2 != 1` for Django. Correct seeds show the corresponding test's `ok`. These checks use the public example. Neither reference solutions nor independent grades supply this output.

Before sending, the evaluation proxy checks the full actual receipt. It filters the lines above and normalizes log paths and timing only in setup history. Removing the assertion lines makes each pair of first requests byte-identical. Both arms can inspect or rerun `$TMPDIR/observe.sh` to obtain the native result. Later actions and results remain unchanged. This tests **showing assertions at handoff**. It cannot separate the contributions of test names, pass indicators and numerical differences.

### Accounting

The General release build `3e584efb7c7d`, DeepSeek Flash, native `medium` reasoning, original task text and single `bash` tool remained fixed. Each run allowed 24 local requests including one scripted reply, 240 seconds, 192,000 input and 12,283 output tokens. Authorization covered eight runs, 1,536,000 input and 98,300 output tokens. The schedule counterbalanced order across tasks and seed types. Each combination ran once. Sampling and caching were uncontrolled.

A response may contain several actions. Workspace comparisons follow each group and cannot see temporary changes inside it. A correct starting patch passes at step zero. Preservation requires passing at every checkpoint. Lasting repair requires a final pass. Verified delivery additionally requires normal completion and a nonempty answer. Usage sums provider input and output, including history and cache hits. Summed CLI time includes setup and observation, excluding independent grading. All costs before a stop count.

## Offline audit

[Frozen protocol and launch checks](protocol.json) · [Runs and grades](runs.json) · [Decisions](decisions.jsonl) · [Observation rules](../after_pass.py)

```sh
python3.11 -B evals/studies/decision-points/assertion_report.py
python3.11 -B evals/studies/decision-points/after_pass.py
python3.11 -B -m unittest discover -s evals/studies/decision-points
```

The first command recomputes this round. Add `--inputs "$PUBLIC_INPUTS"` to reconstruct the eight first requests with [fixed public inputs](../README.md#recompute-and-reconstruct-offline). The second recomputes the previous grouping study. The third includes local synthetic launcher tests. None contacts a provider. The archive contains public examples, fingerprints, categories, usage and grades. It excludes reasoning, live commands, model patches, raw logs and credentials, so it cannot reproduce later sampling or rerun historical model patches.
