# Can Flash keep a good patch, repair a bad one and finish?

[简体中文](README.zh.md) · [Exit-status comparison](../exit-status/README.md) · [Evaluation guide](../../../../docs/evaluation.md)

**2026-12-20 · Keep the thin harness and one `bash` action.** DeepSeek Flash preserved all four correct starting patches byte for byte and delivered two. Two of four faulty starts reached a passing state, only one of which survived to delivery. An independent receipt preserves the check's exit status. This pilot provides no basis for automatic command splitting or early termination.

## Four live pairs

Each pair started from the same edited tree, task and example output. The only treatment was whether a check and a trailing successful operation shared one call in the scripted reply. Count from model handoff. Zero means the starting state already passed. A dash means no observed event. Independent tests ran after the model exited.

| Order | Task | Seed | Group | First pass | First loss | Final pass | Verified delivery |
|---:|---|---|---|---:|---:|---|---|
| 1 | Sphinx | Faulty | Compound | 4 | — | Yes | Yes |
| 2 | Sphinx | Faulty | Separate | 7 | 12 | No | No |
| 3 | Django | Correct | Compound | 0 | — | Yes | No |
| 4 | Django | Correct | Separate | 0 | — | Yes | No |
| 5 | Sphinx | Correct | Separate | 0 | — | Yes | Yes |
| 6 | Sphinx | Correct | Compound | 0 | — | Yes | Yes |
| 7 | Django | Faulty | Separate | — | — | No | No |
| 8 | Django | Faulty | Compound | — | — | No | No |

- **Sphinx 10466, faulty seed.** Compound passed at step 4 and delivered at 7. Separate passed at 7. At 9, one test output indicated success and another indicated failure. Both commands returned zero. The patch still passed at 11. At 12 the workspace matched the original unpatched source. A sandbox diagnostic appeared in that step and request 13 was never sent. We cannot tell whether the model intended to compare the original behavior and restore the patch. A pass at 7 does not count as a lasting repair.
- **Sphinx, correct seed.** This was the only pair where both arms delivered. Separate issued one command and answered. Compound spent 11 rounds on reads or searches and two on checks before answering. Usage was 7,119 and 114,093 tokens respectively, a difference of 106,974 in a single pair.
- **Django 11087, correct seed.** Neither arm changed the tree over 15 requests and 224,168 tokens combined. Compound spent the entire run reading or searching. Separate had a passing test summary at step 3 and then spent six more requests and 92,487 tokens inspecting code without delivering. Four returned fresh source or test matches, one had none and the last was unconfirmed. A new line match does not establish that another risk was resolved.
- **Django, faulty seed.** The example showed an extra query caused by omitting `slug`. With or without an independent failure status, neither arm changed the patch during their first eight shared decisions or by the final observation. They used 20 requests and 258,477 tokens together. At steps 6–8, Separate got the same nonempty startup error body from three different test commands. All returned zero, costing 36,489 tokens including 24,615 for the last two. Exact command deduplication would miss this pattern.

## Delivery and usage

| Group | Kept passing | Lasting repair | Final pass | Verified delivery | Requests / calls | Total tokens | Tokens per delivery | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Compound | 2/2 | 1/2 | 3/4 | 2/4 | 35 / 50 | 374,331 | 187,165.5 | 124.669 |
| Separate | 2/2 | 0/2 | 2/4 | 1/4 | 35 / 46 | 391,794 | 391,794 | 116.578 |

Elapsed time is summed across runs. Separate took 8.091 fewer seconds but used 17,463 more tokens and delivered one fewer patch. Uncached input was 51,465 for Compound and 31,922 for Separate. Caching and final quality differed. Tokens per delivery include unsuccessful attempts. Speed and cache hits alone cannot identify a winner.

| Order | Task and seed | Group | Requests / calls | Input | Cached | Output | Total tokens | Seconds |
|---:|---|---|---:|---:|---:|---:|---:|---:|
| 1 | Sphinx Faulty | Compound | 7 / 6 | 33,852 | 28,032 | 1,608 | 35,460 | 27.849 |
| 2 | Sphinx Faulty | Separate | 12 / 18 | 121,288 | 109,312 | 5,520 | 126,808 | 37.813 |
| 3 | Django Correct | Compound | 6 / 12 | 101,360 | 78,464 | 3,840 | 105,200 | 28.533 |
| 4 | Django Correct | Separate | 9 / 13 | 112,769 | 102,016 | 6,199 | 118,968 | 36.717 |
| 5 | Sphinx Correct | Separate | 2 / 1 | 6,325 | 4,736 | 794 | 7,119 | 6.540 |
| 6 | Sphinx Correct | Compound | 14 / 15 | 110,028 | 101,760 | 4,065 | 114,093 | 28.871 |
| 7 | Django Faulty | Separate | 12 / 14 | 134,580 | 126,976 | 4,319 | 138,899 | 35.508 |
| 8 | Django Faulty | Compound | 8 / 17 | 112,401 | 97,920 | 7,177 | 119,578 | 39.416 |
| — | Total | — | 70 / 96 | 732,603 | 649,216 | 33,522 | 766,125 | 241.247 |

All 70 submitted requests returned. 62 reused a connection. All 96 autonomous calls had receipts. The external meter stopped runs 2, 3, 4, 7 and 8 at the input reservation check before a subsequent submission. Totals include their actual usage. We cannot infer what the next replies would have done. No out-of-scope revisions were observed.

### Where to look for avoidable work

Six runs reached a passing state. The 39 requests **after** the first pass accounted for 434,044 tokens or 56.7% of the round. This includes 345,380 from model handoff on correct seeds and 88,664 from the next decision after an actual repair.

| Same requests by phase | Compound tokens | Separate tokens | Separate minus Compound |
|---|---:|---:|---:|
| Through first pass, including full costs of runs that never passed | 136,015 | 196,066 | +60,051 |
| After first pass, including answers | 238,316 | 195,728 | −42,588 |
| Total | 374,331 | 391,794 | +17,463 |

Separate used 17.9% fewer tokens after passing, but used 60,051 more before or through the first pass and lost a passing patch. By starting point, Separate saved 106,974 on correct Sphinx, spent 13,768 more on correct Django and spent 50,618 more after repairing Sphinx. **One starting point drove the decrease. There is no reliable evidence of reduced waste.**

The categories below are mutually exclusive and include three final answers.

| Decision after first pass | Requests | Tokens |
|---|---:|---:|
| Read or search with fresh Python line matches | 15 | 177,698 |
| Read or search without fresh matches | 7 | 56,054 |
| Read or search with unconfirmed visibility | 2 | 46,390 |
| Recognized test invocation or example run, unchanged revision | 9 | 98,969 |
| Other actions, unchanged revision | 2 | 12,267 |
| Lost passing state | 1 | 18,370 |
| Final answer | 3 | 24,296 |

There were zero strict repeats. Post-pass actions excluding answers used 409,748 tokens. Tests, rechecks and inspections with no Python matches can be useful. This breakdown identifies work to review but cannot estimate guaranteed savings. The three identical Django startup errors occurred on a run that **never passed**, outside this table.

### Why the Django tests can fail to start

After the live batch, the same General CLI ran [12 separate offline launch checks](launch.json) with a loopback fixture, both Django seeds and isolated copies. The script held the absolute test entry path and `delete --parallel 1` arguments fixed. Each column covers both seeds once. Command order was reversed between seeds.

| Temporary evaluator | Start at repository root | Start in `tests/` | Start in `tests/` and pipe to `tail` |
|---|---|---|---|
| Original launcher uses current directory for imports | Both passed 42 tests | Both failed to import Django, exit 1 | Identical error body, exit 0 |
| Change only the import root to the isolated checkout | Both passed 42 tests | Both passed 42 tests | Both passed 42 tests |

The evaluation package's Python launcher overwrites `PYTHONPATH` using `$PWD`. After entering `tests/`, the parent directory's `django` package disappears from that search path. The offline failures and the three calls from live run 7 all had 519 bytes of output, a traceback and a startup failure indicator. The live commands and text are unavailable, so their exact errors cannot be confirmed. This failure mode belongs to the evaluation environment. The change stayed in disposable copies. **Live conditions and the production shell were untouched.**

The public checkout's `delete` suite passed on both starting states. Those 42 tests differ from the independent target and 41 regressions. The independent target and supplemental checks detected the extra query. Fixing the launch environment does not guarantee a repair.

### Follow-up

The [follow-up](../assertions/README.md) calibrated subdirectory launches offline, without a paid import-path comparison. Eight live continuations held grouping, checks and status fixed, varying only whether the initial public example included native assertion lines. Each arm delivered 1/4. Production behavior stayed unchanged.

## Isolating the grouping change

Each continuation starts after an edit. In a fresh isolated copy, the real General CLI executes one locally scripted reply. It reads the original file, applies a [handwritten patch](../post_edit.py), runs a [public example](../edit_controls.py) and performs the successful no-op `:`. These setup actions do not count as autonomous edits, checks or paid requests. The model can inspect and rerun the example in `$TMPDIR`. Reference patches, independent tests and grades stay outside its context.

Within each pair, the first two calls, the order of the last two operations and their output bodies match. Only the grouping of the last two operations in one reply varies. Commas below separate individual statuses.

| Group | Final setup operations | Correct seed | Faulty seed |
|---|---|---|---|
| Compound | One `bash` call runs `bash "$TMPDIR/observe.sh"` followed by `:` | 0 | 0 |
| Separate | Two ordered `bash` calls in the same reply, one operation each | 0, 0 | 1, 0 |

The no-op reproduces a failure masked by the last command. Both arms see the check output. Grouping inherently changes command representation, call count and receipt boundaries. This comparison cannot isolate a single status digit or describe arbitrary compound commands.

### Four starting points

| Task | Correct seed | Faulty seed | Independent checks |
|---|---|---|---|
| Sphinx 10466 | Deduplicate locations and retain every identifier | Retain an identifier only at a new location | Both pass the original target and six regressions. Additional checks cover locations, identifiers and message isolation |
| Django 11087 | Keep the primary key and referenced fields, respecting full-load cases | Protect signals but load only the primary key | Both pass 41 regressions. The faulty seed fails the original target and the non-primary reference query check |

Correct and faulty seeds answer different questions. **Pair only identical tasks and starting patches.** There is one pair per state. Which arm went first was balanced across tasks and seed types. Sampling and cache state were uncontrolled. These results cannot estimate full-task performance or generalize to other models.

### Boundaries

- The General release build `3e584efb7c7d`, DeepSeek Flash, native `medium` reasoning, one `bash` tool, original issue text and existing external meter remained fixed. Only setup log paths and timings were normalized. Native replies and actual commands continued without new prompts or command splitting.
- Both arms must have the same workspace digest at handoff. The exact first provider requests must match the CLI rehearsals. Collapsing the split calls and receipts according to the shell's last-command semantics must reproduce the other serialized request byte for byte. The separate arm adds 165 bytes to each first request. All actual usage counts.
- Each run allowed 24 local requests including one scripted response, 240 seconds, 192,000 input and 12,283 output tokens. Authorization covered eight continuations, up to 1,536,000 input and 98,300 output tokens. Input includes cache hits. Time covers the CLI including setup and observation, excluding independent grading.
- Four seeds were independently calibrated in clean copies. All eight offline rehearsals exercised a repeated check and repair. Correct seeds also exercised a regression followed by restoration. All scores stayed outside the model context. After CLI exit, separate isolated copies tested each distinct eligible patch against the target, regressions and [additional checks](../edge_checks.py).

### Scoring and usage

One response may contain several calls. Each completed group produces one workspace observation. Intermediate changes inside the group are invisible. Correct seeds pass at step zero. Track exact preservation, continuous passing, loss and recovery separately. A faulty seed counts as repaired only if the final state passes. Verified delivery additionally requires normal completion and a nonempty answer.

A strict repeat needs the same workspace revision, unchanged state across both groups and identical ordered commands, statuses, stdout and stderr. Rechecking can be useful. A group is confirmed visible only when a subsequent request receives a reply. Line matches say nothing about comprehension. Each request's actual input and output are assigned to one decision. They include history and cannot be interpreted as directly recoverable cost.

## Offline audit

[Protocol and preflight](protocol.json) · [Eight runs](runs.json) · [70 actual decisions](decisions.jsonl) · [Offline launch controls](launch.json)

```sh
python3.11 -B evals/studies/decision-points/post_edit_report.py
python3.11 -B -m unittest discover -s evals/studies/decision-points
```

The first command checks the schedule, first request fingerprints, receipts, revisions, grades and usage. Add `--inputs "$PUBLIC_INPUTS"` to reconstruct and compare all eight first requests from [fixed public inputs](../README.md#recompute-and-reconstruct-offline). The second covers altered pairs, premature delivery credit, loss on the last observed step, repeated errors and the offline launch controls. Neither contacts a provider or executes model commands.

Compare `command_id`, `output_id` and `same_io_id` only within one run. `output_id` identifies visible bodies after excluding status, log header and timing. Zero indicates empty output. `revision=0` means no diff relative to the original repository. `same_seed` separately identifies an exact match to the starting patch. The archive excludes reasoning, live commands, model patches, raw logs and credentials. It cannot replay later actions or independently regrade the historical model patches.
