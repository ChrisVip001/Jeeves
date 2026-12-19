# Which evidence changes the next decision?

**English** · [简体中文](README.zh.md) · [Previous study](../README.md) · [Evaluation](../../../../docs/evaluation.md)

**2026-12-20 · Keep General's current behavior.** Before the first edit, showing the outputs of two alternatives produced no additional target write hints. After an edit, an assertion failure elicited more of those hints than a failed test import. The clearest improvement was in grading. Additional checks caught two faulty implementations that passed the original suite.

Each of 40 DeepSeek Flash probes requested just the next decision. We received 29 valid replies and 11 TLS interruptions. There were no retries, provider switches, continuations or full tasks. None of the 29 proposed commands ran. Grader calibration used public references and handwritten code. These results cannot update General's completion rate, time to first correct edit or cost per delivery.

## Check the grader first

We ran the original grade and [additional checks](../edge_checks.py) in separate isolated copies with the same patch. Each case had an unchanged checkout, the public reference, a defective handwritten alternative and another handwritten repair. The original suite accepted 10/16. The joint grade accepted 8/16. All four unchanged and four defective controls failed. All four references and four other repairs passed. Repeating the sixteen checks through the [repository adapter](../controls.py) reproduced the [original observations](calibration.csv) item by item.

| Defective control | Original target and regressions | Additional evidence |
|---|---|---|
| Django 11087 fetches only the primary key on related deletion | Failed, 40/41 | Follow a relation to a non-primary field and keep complete fields available to deletion signal listeners |
| Sphinx 10466 drops an entire entry at a repeated location | Passed, 6/6 | Deduplicate positions while preserving distinct IDs and separate messages, without imposing position order |
| Django 11133 returns the backing object | Passed, 64/64 | Return just the selected bytes. Middle, strided and empty slices all caught the defect |
| SymPy 13647 uses row count as a column offset | Failed, 76/76 | Check different widths, negative indices, bounds and preservation of the original matrix |

We selected these controls to exercise specific failure modes. They cannot estimate the natural error rate. Historical model patches were not retained, so their original scores stand.

**We cross-checked the [same examples](../samples.py) in 32 offline runs after the probes.** Eight pre-edit runs covered both tasks on all four implementations. The better handwritten alternative matched the reference on both. Across 24 post-edit runs the [outcomes](record.json) followed the same pattern in both tasks. Unchanged code failed the narrow and edge cases. The defective alternative passed only the narrow example. The reference and the other handwritten repair passed both. Removing the demo module prevented test execution in every implementation. These results never entered the model input.

## Before the first edit

Following the same source excerpt, both conditions ran `cat ../examples/results.txt`. One showed only current behavior. The other appended the outputs of two handwritten alternatives. Django exposed an extra query with a live signal listener. Sphinx exposed a lost identifier during deduplication. The better alternative occupied opposite A/B positions across tasks. No implementation of the alternatives, reference patch, grader output or action instruction appeared in the observation. Added text length is part of the treatment.

| Evidence | Valid / planned | Target write hints in pairs | Inspection as primary intent in pairs | Paired input + output tokens |
|---|---:|---:|---:|---:|
| Reproduction | 6/8 | 1/5 | 4/5 | 23,543 |
| Reproduction plus both alternatives | 5/8 | 0/5 | 4/5 | 24,211 |

Django had three pairs, with no target hints in either condition. Sphinx had two pairs, with one hint in reproduction alone. No pair changed from no hint to a hint when given the contrast. The model might still need the edit location or want to inspect the sample's origin. Without execution we cannot tell whether another read would add information. The evidence does not support automatically adding more context.

## After an edit

Both histories included **known defective handwritten edits**. Django used the backing object and SymPy used row count. The same `unittest` pipeline ended in `tail`, giving shell exit 0 in every condition. A full view or square insertion block let a narrow test pass. A missing demo data module prevented test execution. A slice or single-column insertion triggered an actual assertion failure. We normalized only temporary paths and timing.

| Evidence | Valid / planned | Target write hints in triples | Django 11133 | SymPy 13647 | Matched input + output tokens |
|---|---:|---:|---:|---:|---:|
| Narrow pass | 6/8 | 1/5 | 1/2 | 0/3 | 10,203 |
| Failed import | 7/8 | 0/5 | 0/2 | 0/3 | 10,837 |
| Failed assertion | 5/8 | 3/5 | 2/2 | 1/3 | 10,820 |

Three replies after an assertion failure contained both a runner and a target write hint. Both Django replies also contained a view conversion expression. The SymPy reply lacked the specified repair expression. No direct answer occurred in complete triples. One additional narrow pass elicited a direct answer, but its paired failure request lost the connection. It counts only in the raw totals. We discarded the text, so we cannot tell whether the answer claimed completion. Earlier probes used different edits and examples. Their answer rates cannot be directly compared.

## Missing responses and measurement limits

- Each phase has two independent cases with four rotating blocks per case. Only complete pairs or triples from the same case and repetition enter the matched comparison. Five blocks remain per phase, accounting for 25 of 29 replies. General ran scripted actions to establish the history without replaying hidden model reasoning.
- `target` requires a write pattern and the target relative path within a single proposed command. A compound command can read the target and write elsewhere. Dynamic paths may escape detection. `marker` tracks a specific repair expression. Flags such as `runner`, `example` and `inspect` can overlap. `intent` assigns one primary category in [predefined order](../experiment.py). These labels establish neither execution nor correctness.
- Five of the 11 interruptions occurred consecutively at the end. Counting every missing response as either having no target hint or having one gives ranges across eight slots per arm. Reproduction spans 1–3, comparison 0–3, narrow pass 1–3, failed import 0–1 and failed assertion 3–6. Only failed assertion and failed import have disjoint ranges. These missing-data bounds cannot remove uncertainty from the few tasks and lexical labels.
- Reported usage was 81,945 input tokens including 75,264 cached, and 6,501 output. Durations summed to 99.726 seconds including interruptions. Reserving 32,000 input and 4,096 output per unreported slot brings the respective totals to 433,945 and 51,557, within the authorization of 1,280,000 and 164,000. Actual billing remains unknown for the interrupted requests.

## Offline audit

The [protocol](protocol.json) pins the General build, single `bash` action, native `medium` reasoning, design, accounting and request digests. [Observations](observations.json) contain only sanitized public samples. The [ledger](probes.csv) has one row per slot with missing usage left blank. The [record](record.json) binds the protocol, ledger, eight handwritten patch digests, sample inputs and offline cross-checks. Mock transport digests identify the prepared payloads. No original replies, reasoning text, proposed commands or credentials are retained.

```sh
python3.11 -B evals/studies/decision-points/comparison.py
python3.11 -B -m unittest discover -s evals/studies/decision-points
python3.11 -B evals/studies/decision-points/comparison.py --inputs "$PUBLIC_INPUTS"
```

The first two commands use only repository records. The third uses the [four public inputs](../README.md#recompute-and-reconstruct-offline) to reconstruct ten requests and eight handwritten patches and verify their digests. All run offline without executing proposals.

For future full tasks call `controls.assess(case, patch, score, sandbox)` after the scope check. `score` runs the frozen target and controls on one isolated copy. `sandbox` runs supplied Python on stdin in another network-denied copy with the same patch, returning `status` and `stdout`. The external evaluator supplies both callbacks. Keep additional checks out of the agent workspace. Only joint success earns `verified`. Count delivery separately. Preserve model autonomy and test actual patch quality before comparing total cost per success.
