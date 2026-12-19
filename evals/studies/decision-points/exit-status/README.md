# Does changing one exit digit lead to an earlier correct edit?

**English** · [简体中文](README.zh.md) · [Prior full runs](../first-edit/README.md) · [Evaluation guide](../../../../docs/evaluation.md)

**2026-12-20 · Neither pair showed an earlier correct edit with `exit 1`.** Neither Django continuation edited in the first seven replies they shared. Sphinx reached a correct patch at reply 2 with `exit 0` and reply 7 with `exit 1`. Only the latter retained that result. One pair per task cannot establish a repeatable effect. Keep the thin harness, single `bash` action and existing shell semantics.

## Four live continuations

Numbers start when the model takes over. Times are seconds. The first pass identifies the earliest workspace state that later passed both suites. The model received no independent grades during a run.

| Task | Initial exit | First edit / first pass | Time to first pass | Final original suite | Final joint grade | Verified delivery |
|---|---:|---:|---:|---|---|---|
| Django 11087 | 0 | 8 / 8 | 42.953 | Pass | Pass | No, next request unsent |
| Django 11087 | 1 | Unobserved | — | No patch | No | No, next request unsent |
| Sphinx 10466 | 1 | 7 / 7 | 12.325 | Pass | Pass | Yes |
| Sphinx 10466 | 0 | 2 / 2 | 3.240 | Pass | No, identifier mismatch | No, answered after a regression |

Three runs changed source. All three first edits passed. Two remained correct at the end and one also produced a normal final answer. No out-of-scope changes were observed. All 40 provider requests returned, including 36 connection reuses. Both Django runs stopped at the existing local input reservation check before sending the next request. Neither disconnected. Both Sphinx runs ended normally.

| Task / initial exit | Requests / commands | Input including cache | Cached | Output | Total tokens | Seconds |
|---|---:|---:|---:|---:|---:|---:|
| Django / 0 | 8 / 11 | 110,515 | 98,816 | 11,717 | 122,232 | 50.609 |
| Django / 1 | 7 / 11 | 103,274 | 90,496 | 6,297 | 109,571 | 39.421 |
| Sphinx / 1 | 14 / 13 | 81,772 | 76,416 | 4,297 | 86,069 | 44.289 |
| Sphinx / 0 | 11 / 10 | 53,402 | 49,536 | 2,474 | 55,876 | 37.952 |
| Total | 40 / 45 | 348,963 | 315,264 | 24,785 | 373,748 | 172.271 |

The only verified delivery cost 373,748 tokens including failures. Cost per delivery for exit 0 is undefined. The scripted starting point and one pair per task prevent a claim about full-task completion or a version improvement.

## What happened between decisions

Before the first edit, 12 of 13 confirmed autonomous groups in Django yielded new production or test-side line matches. In Sphinx, only 2 of 7 did. These counts exclude setup. A group counts only if a subsequent reply confirms that its observations reached the model before an edit. An output without matching source lines may still contain useful runtime evidence.

### Django kept broadening the search

The first group for exit 0 mentioned the example script. Exit 1 started with two searches naming the target and mentioned the script in its next group. Neither edited immediately. Neither run repeated a command or nonempty output verbatim.

A descriptive comparison aligns the seven decisions available to both arms. By that point, at most six autonomous groups had returned usable observations. Their recorded output bodies totaled 19,196 bytes for exit 0 and 45,197 for exit 1. New production line matches were 165 and 212. Test-side matches were 34 and 362. Previously seen production matches were 20 and 9. Exit 1 saw fewer repeats and much more test material, yet made no edit. **Repeated lines alone do not explain the stall.** Some searches revealed new material. Line counts cannot establish whether it was needed.

Exit 0 passed only at reply 8. Exit 1 never received an eighth reply. Its time to edit remains unobserved. No prediction about another opportunity follows. See the [previous study](../first-edit/README.md) for the line matching method.

### Sphinx found a correct revision and then changed it

- **Exit 0** returned an empty first search. Revision A passed both suites at reply 2. B replaced it at 5, C at 9, then B returned at 10 before the answer. All three passed the original target and six controls. B and C had correct locations and message isolation but failed the complete identifier check. After the first edit the model used 50,206 tokens, 89.9% of this run.
- **Exit 1** searched, inspected the example and ran commands before passing at reply 7. The workspace returned to its original state at 12. The same passing patch returned at 13 and the model answered at 14. Only one distinct candidate was graded. The reason for the temporary revert is unknown. Post-edit usage was 55,451 tokens, 64.4% of this run.

Together the two Sphinx runs used 105,657 tokens after first editing, 74.4% of their total. This includes tests, further edits and final answers. The command at the first regression mentioned the demo and returned 0 overall. The redacted data cannot establish the internal check's status or which observation prompted the change.

## What changed

Every run used General build `3e584efb7c7d`, DeepSeek Flash, native `medium` reasoning and one `bash` tool in a clean [public checkout](../tasks.csv). A local fixture supplied the same opening group to the real CLI. It read a source excerpt and ran a public example in a temporary directory. The two commands were scripted. They do not count as model discovery, model actions or paid requests. Results describe decisions after that point.

| Fixed input | What both arms saw |
|---|---|
| Django 11087 | The deletion SELECT still fetched `note`. The example also showed field access with a deletion signal. A relation targeted `slug`. |
| Sphinx 10466 | One message had locations on lines 2, 6 and 2 with identifiers a, b and c. |

The example piped its output to `tail`. The default pipeline reported success from the last stage, `exit 0`. Enabling `pipefail` only in the setup script surfaced the upstream failure, `exit 1`. Both were real shell outcomes. No hints were added. After normalizing the setup log name and timing, a [byte check](../feedback.py) compared the exact first provider requests. The two Django requests were 22,300 bytes each and the Sphinx requests were 8,254 bytes each. Only the exit digit differed within each pair. All 20 Django and 5 Sphinx reference lines were already visible. Presence does not demonstrate understanding.

Once the model took over, both arms could read the same full log, inspect the same public script and rerun it in the same strict mode. An exit 0 continuation rerunning the original code would now see a failure. Only the first observation is isolated. Later evidence depends on the model’s actions. All later actions belonged to the model. Subsequent tool output, global shell options and prompts stayed unchanged. Sampling, caches and service latency were uncontrolled. The [locked plan](protocol.json) set Django to 0 then 1, Sphinx to 1 then 0, and fixed the grading criteria before the runs.

### Scoring

- A single reply can request several commands. A full workspace comparison follows each group. The first edit requires a real in-scope source change. Edit times start at the first provider request and include execution and observation through the confirming snapshot.
- After CLI exit, each distinct eligible patch ran in fresh isolated copies against the original suite and [additional checks](../edge_checks.py). Django required the target, 41 regressions, narrow loading, cascading deletion and both deletion signals. Sphinx required the target, six regressions, nonadjacent deduplication, identifier retention and separate messages. A correct edit passes both suites. Delivery additionally requires the final state to pass and the model to return a normal answer.
- Four offline rehearsals applied a near miss followed by a correct revision. Each showed the first edit at decision 1 and the first joint pass at decision 2. None of those edits, independent tests, reference answers or scores entered the model context. Only derived categories, counts and digests are published.

Each run allowed up to 24 local requests including one scripted response, 240 seconds, 192,000 input and 12,283 output tokens. The four-run authorization allowed at most 768,000 input and 49,200 output tokens. Provider usage includes cached input. Elapsed time covers the CLI and setup actions, excluding independent grading.

## Which feedback preserves a failed check?

A separate [offline CLI control](controls.json) followed the live runs. Each task used its original implementation, a partial fix, a complete handwritten fix and the public reference fix. The Django partial fix omitted fields needed by non-primary references. The Sphinx partial fix discarded a whole record at a duplicate location. It passed the original suite but failed identifier retention, reproducing the same class of acceptance failure seen in the live run. These controls were written independently of the model patches.

The example script, source, output body and subsequent successful operation `:` stayed fixed. One arm ran both operations in one compound `bash` call. The other issued two ordered `bash` calls in a single reply. Each took one decision.

| Known state | Count | One compound call | Two calls in one reply |
|---|---:|---|---|
| Original or partial fix, failed joint checks | 4 | All returned 0 | All returned 1 then 0 |
| Complete or reference fix, passed joint checks | 4 | All returned 0 | All returned 0 then 0 |

The example output bodies matched within all eight pairs. Separate receipts preserved the four nonzero statuses. The last operation masked all four in the compound arm. This tests observability only. The follow-up below measured model behavior. In the earlier `yes ok | head -1` control, global `pipefail` also reported a nonzero exit for intentional early termination.

**Live follow-up.** [Four post-edit pairs](../post-edit/README.md) compared grouping the same operations in one call or two within a reply. Both groups retained the correct starting patches. Separate receipts did not increase lasting repairs or deliveries in this sample. Preserve one tool and autonomous decisions.

## Offline verification

[Four runs](runs.json) · [40 decisions](decisions.jsonl) · [Protocol and digests](protocol.json) · [Eight scripted controls](controls.json)

```sh
python3.11 -B evals/studies/decision-points/feedback_report.py
python3.11 -B -m unittest discover -s evals/studies/decision-points
```

The first command audits call and receipt counts, usage, revision history, both grades, common observation windows and offline controls. Add `--inputs "$PUBLIC_INPUTS"` with the [fixed public inputs](../README.md) to reconstruct the four first requests and verify the actual wire digests. Tests include altered status, false delivery and regression after an early pass. Neither command contacts a provider or repeats model actions. The archive omits raw reasoning, commands, model patches, output bodies and credentials. It cannot execute those exact patches again or recover every internal shell status.
