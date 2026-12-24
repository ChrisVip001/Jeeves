# Dictation, time to first input and audiovisual control

[中文](README.zh.md) · [Mac guide](../../../docs/desktop-control.md) · [Previous comparison](../skydive-paired/README.md)

## Matched suite and independent repeats

**Jeeves averaged 297.8 and MiniSkydive 86.8 on the 13 public ladder games.** Jeeves won nine, drew two and lost two. Excluding both players in each game with a transport timeout left nine pairs averaging 327.0 and 97.9. Jeeves led on audiovisual tasks but finished below its own earlier overall score of 320.0. Both controllers experienced slower model responses than in the previous run. The [full report](suite.md) includes limits, receipts, stopping reasons and usage.

| Audiovisual task | Primary Jeeves | Primary MiniSkydive | Repeat Jeeves | Repeat MiniSkydive |
| --- | ---: | ---: | ---: | ---: |
| That · spoken references | 770 | 248 | 831 | 188 |
| Chorus · melodic recall | 394 | 0 | 312 | 0 |
| Foley · timed sound effects | 0 | 0 | 22 | 0 |
| **Three-game mean** | **388.0** | **82.7** | **388.3** | **62.7** |

The [primary](scores.json) and [independent repeat](followup.json) used identical build digests, per-game seeds, prompts and task fingerprints. All results stand. Both That pairs had identical normalized English captions for all 15 utterances. Jeeves made all 15 choices in both games, with 12 and 13 correct. Chorus produced 6/17 and 5/17 hits without false alarms. All 11 keys were dispatched within 61–64 ms of the final note. The game observed 117–142 ms offsets.

Jeeves hit only 3/54 in the Foley repeat. The five keys triggered by color changes took 31–44 ms to submit. Only one used the right sound at the right time. Direct presses yielded the other two hits. Jeeves also hit only 1/157 beats in Duet. Repeatedly choosing the next target remains difficult even when one reaction can be set up in advance.

## Same tasks with DeepSeek Flash

After the authorized Terra budget was spent, the complete 13-game public suite ran again on **2026-12-24** with both controllers on `deepseek-flash` (Chat Completions over HTTP/SSE, no preconnect). The suite, prompts, 85 ms capture, 1280 × 800 viewport, official seeds, effort levels and per-game limits match the matched suite above. The [audited result](deepseek-flash.json) keeps every game: **Jeeves averaged 51.0 and MiniSkydive 29.8** (six wins, four ties, three losses).

| Game | MiniSkydive | Jeeves |
| --- | ---: | ---: |
| Cups | 0 | 0 |
| Penguin | 39 | 86 |
| That | 0 | 380 |
| Chorus | 0 | 0 |
| Foley | 0 | 0 |
| Stop | 18 | 20 |
| Studio | 87 | 0 |
| Courier | 185 | 73 |
| Festival | 0 | 9 |
| Duet | 8 | 0 |
| Desk | 50 | 83 |
| Mask | 0 | 12 |
| Robot | 0 | 0 |

Jeeves stopped with an answer in 11 of 13 trials (eight at the per-game ceiling) and finished in two; MiniSkydive finished in 11, with one transport stop and one ceiling. First decisions took a median 2,798 ms for Jeeves and 2,352 ms for MiniSkydive; later decisions took 2,906 and 6,629 ms. Formal play used 920 attempts (Jeeves 489, MiniSkydive 431) of the same 1,304 ceilings; calibration used 20 and pre-calibration debugging 8, totaling 948 under the 1,400 ceiling set for this run. Logged admissions from 9 through 948 are contiguous and unique. DeepSeek Chat support in this run included image inputs and disabled thinking for the `none` effort; the Terra results above stand separately and are not replaced.

## Why the same model and recognizer diverged

The previous three audiovisual scores differed by 585 points in total, or 195 on average. That accounts for 577 of those points and Foley for eight. Neither player scored in Chorus. At 66.969 seconds on the test page clock, Jeeves submitted a progress report as its final answer. It picked correctly on the first four attempts and made no further choices. The recorder continued to capture the remaining 11 utterances. MiniSkydive answered 13 correctly. [All 15 captions agree](previous-audio.json) after case and punctuation normalization. Median time from speech onset to a caption was 1,584 ms for Jeeves and 1,594 ms for MiniSkydive. The breakdown puts the main loss after recognition. In the [previous follow-up](../skydive-paired/README.md), the earlier Jeeves build scored 711 on That. A single recovery cannot be attributed entirely to this change.

[MiniSkydive](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L726-L795) keeps frames and audio observations across decisions. Jeeves now connects speech onset to the corresponding frame and earlier changes. Waiting supports a progress note while a task unfolds. A final answer still ends control. A takeover invalidates the previous instruction.

Chorus tests melody recognition. Foley asks the player to time sound effects to visual events. Ordinary transcripts lose pitch, and a network round trip can exceed the entire key window. Jeeves measures notes and color edges locally. The model can request one key on a future condition. On Mac the user must approve it and keep focus on a non-editable foreground surface for up to eight seconds. The isolated browser has no Mac approval dialog. The model must still select the correct cue, location or tune and key.

### Ideas from other implementations

- [OpenSkydive](https://github.com/nafisfaysal/OpenSkydive/blob/cbc92f4fd0fa374b2f54f3bee4c431bd94816120/Sources/OpenSkydive/LivePreparation.swift#L65-L110) starts preparation on stable captions and checks the final utterance. Jeeves runs local sentence decoding during the silence window. Renewed speech invalidates that attempt.
- [Freefall](https://github.com/walidboulanouar/freefall/blob/c7435af74fcb071677eed4f248e99be0df3bfd54/src/freefall/capture/ring.py#L114-L163) separates acquisition time and arrival time. Jeeves ties captions to onset and notes to playback. Late events cannot fire a stale key.
- [DeskDive](https://github.com/lymvista/DeskDive/blob/c1702349ab7a44d4620791fa909a64d99befdc9c/src/control/owner/authority.rs#L85-L156) changes ownership epochs. Jeeves checks the instruction version at speech onset, observation, transcript commit and input dispatch.

## Speech end to first input

Two interleaved comparisons used the same synthetic Mandarin utterance in six isolated calendar windows per version. The only edit was to change Thursday to Friday in a field labeled 星期. Each trial checked the original document, exactly one edit and zero sends. Columns show separate medians, so their sum can differ from the total median. Timing ends at system submission, before subsequent verification.

| Version and pairing | ASR | Observe | First decision | Dispatch | End to input | Attempts |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First baseline | 807 ms | 44 ms | 2,861 ms | 24 ms | 3,698 ms | 18 |
| [First revision, Terra only](latency.json) | 640 ms | 48 ms | 3,367 ms | 22 ms | 4,067 ms | 18 |
| Second baseline | 798 ms | 48 ms | 2,622 ms | 26 ms | 3,466 ms | 18 |
| [Second revision, local fill enabled](field.json) | 633 ms | 52 ms | 107 ms | 19 ms | 805 ms | 12 |

Improved recognition and shorter action encoding were faster in two of six initial pairs. The second revision uses local Qwen3.5 0.8B to propose a literal, passes it through the existing single `bash` action and receipt path, then lets Terra verify. It was faster in all six pairs, ranging from 791 to 943 ms. All six edits in each arm succeeded. Remote input fell from 19,902 to 9,780 tokens and remote output from 322 to 76. Those figures exclude local computation. The timing applies only to this single spoken task.

In a separate text test, 17 of 20 direct field edits produced the right value and three deferred. All 20 counterexamples deferred. This test excludes speech, real editing and network latency. In development the small model sometimes interpreted hypotheses as commands. A proposal must now match the focused field and quote an authorized replacement span verbatim. Loading and warming the model took 7.85 seconds on the first trial and 0.67 and 0.85 seconds on subsequent trials. A cold decoder does not block a request. [Local fill](../../../docs/desktop-control.md#fill-a-focused-text-field-by-voice) requires explicit selection. Other instructions can still take several seconds.

## Why the opening needed more than one look

In the suite the median time from page readiness to the first input was 6.73 s for Jeeves and 2.36 s for MiniSkydive. To separate response time from rejected commands, the [opening diagnostic](opening.json) allowed one handshake and one decision at each of the same 13 public menus per version. Success required an acknowledged click and a menu that had closed when the controller stopped. Failures stay in the denominator. Only successful attempts contribute to the last column.

| Browser adapter | Started on first decision | Median first decision | Median readiness to input |
| --- | ---: | ---: | ---: |
| View identifier and coordinates in one array | 2/13 | 2,780 ms | 2,125 ms (2 games) |
| Separate view and action fields | 7/13 | 2,755 ms | 2,937 ms (7 games) |
| Also accept a final observation delay | 13/13 | 2,627 ms | 2,692 ms (13 games) |

The first two versions alternated order. In the first, nine requests used a number for a string view ID and two used a different string. None of these 11 requests executed. The second rejected six calls with a click and a further step with a numeric argument. Logs retained argument types only. In the separate third pass, 12 replies ended in a wait and one in an observation. The final delay now changes when to read the result, without counting another input. Expired views, excessive delays and waits between writes still invalidate the batch. These changes leave the Mac window and permission checks intact.

The original full comparison stands. These probes do not establish a new full-game score. The Mac uses different action fields. Timing a start button cannot establish speech response time.

## Transport repeats and total attempts

The [transport repeats](transport.json) scored 105 to 45 in Cups, 691 to 447 in Courier and 498 to 20 in Festival. All six ran without a transport fault. Jeeves in Courier and both players in Festival reached the per-game ceiling. The Robot pair required a reserve of 116 attempts with only 97 remaining, leaving both original scores at zero. All scored comparisons used the same controller builds. Every repeat is separate from the primary suite.

The shared counter recorded 1,481 of the 1,500 authorized outbound attempts. The suite used 829, the audiovisual repeats 207, transport repeats 281, opening checks 78, the two Mac latency comparisons 66 and pilots 20. The audit verified that each number from 1 to 1,481 appeared exactly once.

## Detecting a signal and choosing the right key

The [offline browser probe](reaction.json) specified the cue in advance and timed key delivery inside the test page. The page received all 12 melody and 12 color events. Final note to keydown took 63.5 ms at the median and 78.9 ms at P90. Color change to keydown took 84.7 and 87.3 ms respectively. This excludes understanding the task, choosing the target and querying the model.

The [melody replay](rhythm.json) generated 32 seeded short pieces under eight conditions each. Strict matching recognized 32/32 solos. Adding bass notes between beats reduced this to 0/32 even though the detector found every main pitch. A rule allowing low offbeat notes recovered 32/32 and found an extra match in the retained tail of Chorus after scoring. The same waveform can represent a different piece in which the extra notes matter. The permissive rule would then have 32 false positives. On a separate set with a passing note at a random time and pitch it produced 14 false matches out of 32. Changed intervals, missing pitches and unrelated melodies produced none. Actual key dispatch retains strict matching.

## Consecutive signals on the isolated Mac receiver

The [Mac receiver log](mac-cues.json) drives the signed AppKit fixture with synthetic display changes and playback. A single colour cue arrived 27–33 ms after its sample. With changes 100, 140, 180, 220 and 280 ms apart, all four repeats delivered 24 of 24 keys in time; the 100 ms group took a median 46.5 ms from sample to receipt (71 ms maximum). In the mixed series, Space for red, B for green and A for the melody arrived in order. Six repeated presses at a 200 ms period all arrived (first 118 ms, then 28–47 ms). Holding a colour or changing the window title stopped the remaining presses, and a sample matching both a colour and a melody sent no key. These timings cover the local receiver and input gate only.

## Mandarin dictation and local field proposals

The [seven-voice probe](field-voice-probe.json) replays the 40 written field requests through the installed Mandarin voices. Of 140 direct instructions, 47 sentences were transcribed exactly, 23 passed the dictation cross-check and 13 produced a correct local fill candidate. Four of 140 counterexamples produced a candidate, all from one sentence whose question mark was dropped. This probe only prints or proposes text; it wrote to no document. The median time from speech end to the final local caption was 642.5 ms.

The [decoder comparison](field-asr.json) generated each of the 280 utterances (seven voices × 40 commands) once and decoded it offline. The default Qwen3-ASR read more direct sentences exactly than SenseVoice (50 vs 25 of 140) with a slightly lower direct character error rate (31.79% vs 32.59%). Restricting hotwords to the field name lowered direct character error rate to 27.68%; the full form hotword list raised it to 35.36% despite 62 exact sentences. Only the field-name hotword also lowered the counterexample rate; it did not change the finding that the full list trades errors for extra exact sentences. Production still uses the default Qwen3-ASR decoder without hotwords. The larger Qwen3-ASR and Fun-ASR Nano options were not supplied to this run.

## Protocol fixed before reviewing scores

- Use one pair per game in the 13 public English ladder tasks. Average exported game scores with equal weight. Alternate who goes first. Inputs affect subsequent frames and audio, so the streams diverge even under the same seed.
- Report follow-ups separately. After the primary run, try That, Chorus and Foley in that order. Start a pair only when both full allowances fit the remaining approved budget. Skip ahead to a shorter pair if necessary. Keep each original score regardless of the follow-up.
- The first Cups run timed out before we had a paired result. At that point we added a rule for transport failures. After the audiovisual follow-ups, use any remaining allowance to retry affected games in primary order, only as complete pairs and only if they had no follow-up. Report those trials separately.
- Both players use GPT-6.1 Terra, Silero and English SenseVoice Small int8, an 85 ms frame target, 1280 × 800 pixels and official seeds. Both begin connecting at grant during page preparation. Count upgrades, failures and incomplete requests. Allow one retry for a connection failure only after a single observation with no decision, start or input.
- The controllers use their own decision loops with a common browser interface. They receive permitted screen images, public instructions, local audio observations tied to playback and input receipts. They cannot read questions, internal page state or scores through other channels while playing. Exclude sealed tasks. Scores apply to these adapters.
- Measure Mandarin separately. The Mac helper uses Qwen3-ASR for the completed sentence and SenseVoice for short captions. Offline playback, model-driven edits and local responses to previously armed cues measure different latencies.

## Reproduction

The scored build used `0749c65ad685dc3377ae357412bfce12e70201be` plus the changes at the time. The local results directory retains these files and their checksums in `source/tournament`. Start from the base revision in a separate directory and apply the files in the manifest. The three opening snapshots are in `source/first-positional`, `source/first-named` and `source/first-settle`. Compare adapter, tone detector and binary digests for each run. Later UI, speech and recurring key checks are separate. Building the working tree gives the newer version.

Follow the [offline setup](../skydive-paired/protocol.md#check-offline-first) for pinned upstream code, dependencies and the current test binary. Prepare the speech pack using the [Mac guide](../../../docs/desktop-control.md). For the optional field trial, include the local field model and install the seven Mandarin voices listed below. This check sends only locally recognized words to the local model. It performs no window edits. Build the baseline helper and test binary at `0749c65ad685dc3377ae357412bfce12e70201be`. Keep both binaries and one copy of each input. Install NumPy, PyArrow and SoundFile for the [public Mandarin recordings](https://huggingface.co/datasets/knoveleng/aishell1-mandarin/tree/c6dde006238091dc7c81cf5888208140bba33cba/data). The script verifies each of the first two test shards before decoding 64 evenly spaced examples per shard.

~~~sh
study=evals/studies/skydive-av
"$py" -B "$study/mandarin.py" "$work/voice" --baseline "$OLD_HELPER" \
  --shard "$FIRST" --independent "$SECOND"
helper=target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl
"$helper" --check-fields
for voice in Tingting Reed Sandy Eddy Flo Rocko Shelley
do
  JEEVES_TEST_FIELD_VOICE="$voice" "$helper" --check-fields > "$work/$voice.log"
done
"$py" -B "$study/reaction.py" "$mini" "$work/reaction.json"
"$py" -B "$study/latency.py" "$work/latency"
"$py" -B evals/desktop/tournament.py "$work/complete" --binary "$work/player" \
  --mini "$mini" --model gpt-6.1-terra --preconnect
~~~

The last two commands only show the plan. For separately authorized runs, add `--live` and pass the absolute path of the same dedicated counter to both programs with `--ledger`. Supply `--before`, `--old-app`, `--after` and an absolute ledger ceiling via `--limit` to the latency script, which accepts ceilings up to 300. For the second set, use a fixture with the local model, write to a new folder `$work/field` and add `--field`. Give the tournament the overall allowance via `--approved` and include `--retry-empty`. Use a separate folder and `--only` for follow-ups. Retain all logs for verification.

~~~sh
"$py" -B "$study/latency.py" "$work/latency" --report
"$py" -B "$study/latency.py" "$work/field" --field --report
"$py" -B "$study/rhythm.py" --trial "$work/complete/chorus-jeeves/trial.json"
"$py" -B "$study/results.py" "$work/complete" --ledger "$work/wire.json"
"$py" -B "$study/results.py" "$work/followup" --followup-of "$work/complete" --ledger "$work/wire.json"
"$py" -B "$study/results.py" "$work/transport" --followup-of "$work/complete" --ledger "$work/wire.json"
"$py" -B "$study/opening.py" "$work" --report --include-settle
"$py" -B "$study/field_voice.py" "$work"
~~~

The per-window receiver and decoder checks are also offline:

~~~sh
JEEVES_TEST_CUE_LOAD=1 "$helper" --check-cues > "$work/cues.log"
"$py" -B "$study/mac_cues.py" "$work/cues.log" --out "$work/mac-cues.json"
"$py" -B "$study/field_asr.py" --assets target/desktop-speech > "$work/field-asr.json"
~~~
