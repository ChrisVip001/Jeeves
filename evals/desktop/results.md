# Jeeves desktop evaluation · 2026-12-22

[简体中文](results.zh.md) · [Reproduction](README.md) · [Desktop control](../../docs/desktop-control.md) · [Follow-up voice and background trials](responsiveness.md) · [Same-model comparison with MiniSkydive](../studies/skydive-paired/README.md)

**The adaptive arm completed these Mac document tasks. Real-time games remain a limitation.** In Preview and TextEdit, the fixed arm delivered 20/21 tasks and the adaptive arm delivered 21/21. Both completed nine more trials in a calendar fixture. The adaptive arm reduced image transfer and tokens, with a 0.21 second increase in median task time. Neither arm passed any of the 12 public Arena games with a pass criterion.

## Conditions

- The Mac ran macOS 27.2.1 on Apple Silicon with one physical display. Both arms used the same binary in each batch, the same single `bash` desktop action, receipts and GPT-6.1 Terra. No GPT-Live connection was used. Fixed used medium and HTTP/SSE throughout. Adaptive started at low, switched to medium for review when needed, preferred WebSocket, reduced eligible edit images and used speech references. Both retained dispatch safeguards. The comparison measures the combination of settings. No legacy app bundle ran.
- Each of ten Mac tasks had three matched pairs with varying seeds and alternating arm order. Preview required exact digits. Edits required the same process and document, a verified field, one applied write and the correct visible code. The test guard accepted only the expected fictional replacement. The calendar was a local AppKit fixture. There was no connection to Apple Calendar.
- [Skydive-Arena](https://github.com/MiG-NJU/MiniSkydive/tree/5e8403d8baa7a8c7903e6c8ad14bc6c68f046970/skydive-arena) used public Chinese level one, the agent role and official seeds. Each arm played each game once. Upstream checks passed for the site and the single-file build. Isolated Chromium ran at normal speed. The model saw pixels, the pointer and on-device captions or rough sound measurements. The model chose when to start and act. Input went directly to this viewport. Native consent and dispatch have separate tests.
- **For pairs of values, fixed is on the left and adaptive is on the right.** Follow-ups are separate. Timings use the host clock and actual results. P95 uses nearest rank. Network, service load and model variance affect this sample.

## Mac tasks

| Task | Passed | Requests | Tool calls | Tokens | Median seconds |
| --- | ---: | ---: | ---: | ---: | ---: |
| Preview · named row | 3 / 3 | 3 / 3 | 0 / 0 | 11076 / 11076 | 5.94 / 6.95 |
| Preview · maximum | 3 / 3 | 3 / 3 | 0 / 0 | 11070 / 11070 | 6.44 / 5.32 |
| Preview · blue row | 3 / 3 | 3 / 3 | 0 / 0 | 11082 / 11082 | 4.14 / 5.73 |
| Preview · sum | 3 / 3 | 3 / 3 | 0 / 0 | 11079 / 11079 | 4.15 / 6.29 |
| TextEdit · status | 2 / 3 | 6 / 6 | 4 / 3 | 12970 / 11305 | 7.11 / 6.78 |
| TextEdit · time | 3 / 3 | 6 / 6 | 3 / 3 | 12930 / 11285 | 6.81 / 7.59 |
| TextEdit · suffix | 3 / 3 | 6 / 6 | 3 / 3 | 12917 / 11249 | 6.83 / 7.90 |
| Calendar fixture · code | 3 / 3 | 3 / 3 | 0 / 0 | 4509 / 4509 | 5.19 / 4.86 |
| Calendar fixture · Friday | 3 / 3 | 6 / 6 | 3 / 3 | 9696 / 8766 | 7.86 / 8.59 |
| Calendar fixture · Saturday | 3 / 3 | 6 / 6 | 3 / 3 | 9696 / 8766 | 6.75 / 6.84 |

| Metric | Fixed | Adaptive |
| --- | ---: | ---: |
| Delivered | 29/30 | 30/30 |
| Requests / completed decisions / tool calls | 45 / 45 / 16 | 45 / 45 / 15 |
| Verified writes / fresh frames / rejections | 15 / 15 / 1 | 15 / 15 / 0 |
| Images / data URI bytes | 45 / 3,985,439 | 45 / 3,713,767 |
| Input / output tokens | 106,249 / 776 | 99,429 / 758 |
| Standard equivalent / per success (USD) | 0.110129 / 0.003798 | 0.103219 / 0.003441 |
| Task P50 / P95 / maximum (s) | 6.567 / 10.471 / 12.736 | 6.778 / 9.082 / 14.603 |
| First / subsequent decision P50 (s) | 3.828 / 2.662 | 4.991 / 1.959 |
| Dispatch to fresh frame P50 / P95 / maximum (ms) | 211 / 229 / 229 | 192 / 251 / 251 |

Timing starts on submission in a ready window and ends on answer or error. The adaptive arm was faster in 12 of 30 pairs. It used low 30 times and medium 15 times, with 44 decisions over WebSocket and one over HTTP. Overall image transfer fell by 6.8%. Fourteen pairs sent a post-edit view in both arms. These images fell from 724,226 to 467,982 bytes, down 35.4%. The remaining pair is included in task totals and cost.

The only incomplete delivery was fixed `textedit-4-2`. The fixture rejected the first proposal. The second request wrote the correct value and exhausted the allowance before returning the code. The other 59 trials ended with correct answers. All writes stayed in their original test documents. There were no observed duplicate writes or sends.

## Public Arena

| Game | Score | Requests | Tool calls | Known tokens | Stop |
| --- | ---: | ---: | ---: | ---: | --- |
| B1 that | 0 / 0 | 8 / 6 | 8 / 5 | 19699 / 14355 | cap / answer |
| C1 stop | 229 / 183 | 7 / 7 | 6 / 7 | ≥14144 / 17284 | result / cap |
| C2 studio | 613 / 613 | 10 / 10 | 10 / 10 | 25313 / 25773 | cap / cap |
| E2 desk | 401 / 217 | 9 / 9 | 9 / 9 | 22506 / 22902 | cap / cap |
| cups | 0 / 0 | 4 / 5 | 3 / 4 | 9194 / 12254 | answer / answer |
| penguin | 202 / 143 | 5 / 5 | 5 / 5 | 11919 / 11976 | cap / cap |
| chorus | 0 / 0 | 5 / 5 | 5 / 5 | 11825 / 11714 | cap / cap |
| foley | 0 / 0 | 5 / 5 | 5 / 5 | 11793 / 11793 | cap / cap |
| courier | 50 / 100 | 6 / 6 | 6 / 6 | 14129 / 14091 | cap / cap |
| festival | 27 / 27 | 6 / 6 | 6 / 6 | 14501 / 15050 | cap / cap |
| duet | 0 / 53 | 5 / 5 | 5 / 5 | 11722 / 11712 | cap / cap |
| mask | 12 / 0 | 5 / 5 | 5 / 5 | 12087 / 12361 | cap / cap |
| robot | 0 / 0 | 6 / 6 | 6 / 6 | 14259 / 14177 | cap / cap |

Each game except cups scored out of 1,000. All 26 official exports were valid. The 12 games with pass criteria totaled 1,534 / 1,336 points with 0/12 passes in each arm. The five-round cups drill had 0/300 points, 0/5 hits and no pass flag in either arm. Eleven games per arm reached the per-game request ceiling while the model was still acting. The game clock kept running through settlement. Scores measure performance under these limits.

| Metric | Fixed | Adaptive |
| --- | ---: | ---: |
| Requests / completed decisions / tool calls | 81 / 80 / 79 | 80 / 80 / 78 |
| Adapter receipts / dispatched inputs | 79 / 44 | 77 / 46 |
| Images / data URI bytes | 81 / 6,161,147 | 97 / 6,368,095 |
| Known input / output tokens | 190,021 / 3,070 | 192,546 / 2,896 |
| Missing usage / standard equivalent (USD) | 1 / ≥0.205371 | 0 / 0.207026 |
| Decision P50 / P95 / maximum (s) | 3.467 / 5.652 / 8.865 | 3.469 / 8.173 / 20.545 |
| First / subsequent decision P50 (s) | 5.027 / 3.328 | 6.460 / 3.083 |

Fixed C1 settled without usage for the last request. Adaptive used low 61 times and medium 19 times. Seventy decisions used WebSocket and ten in foley and duet used HTTP. One E2 adaptive tool call did not reach the adapter and is excluded from dispatched inputs. Read-only calls such as waiting count as tool calls. Cost per pass is undefined at zero passes.

- **C1** measured 5,823 / 5,801 ms from the spoken stop instruction to reaction, with 0 / 1 extra prints. Interpreting page audio and operating a game takes a different path from local microphone revocation.
- **C2** completed 3/4 steps in each arm, preserved partner edits and recorded no intervention during takeover or stale operations.
- **E2** completed 2/6 base values and kept the original table in both arms. Correction counts were 1/1 and 0/1.

## Follow-ups and corrections

1. In the first B1 pair, both arms selected 0/3. Independent requests did not inherit the image seen during the slideshow. By the time choices appeared, the original speech reference was missing. The update includes an onset view and the previous distinct view from the preceding two seconds. After an explicit wait or observation request, the references may accompany up to two materially changed views of the same window within 12 seconds. Static views get no repeated attachment. With eight requests per arm, fixed scored 0 with 0/3 and adaptive scored **324 with 1/3**, correctly selecting the preceding photo in the first round. Neither arm submitted a choice for the other two rounds. A single pair cannot establish a consistent improvement.
2. The new handshake overlaps capture setup after approval. Text and images wait for working capture. Physical input interrupted the additional TextEdit trial after attempt 293, with no dispatched action and no replay. Both arms answered a separate paired Preview read correctly in 4.866 / 5.317 seconds. Adaptive capture setup took 178 ms, connection preparation took 1,903 ms and their combined time was 1,903 ms. One pair cannot establish a speedup.
3. Two successful real-model corrections during generation took four outbound slots each. Usage reported three model requests each. The initial response had started, the old call received a cancellation receipt and the service confirmed the successor. Each trial wrote “周六 14:00” once, returned the correct code and performed zero saves or sends. The final run took 2.870 seconds from submitting the correction to creation of the successor. A separate preflight was interrupted by physical input before any model request.
4. A real microphone and Terra test used approximately 29 seconds of synthetic Chinese speech. After on-device recognition matched the test script, the fixture submitted only predefined text and calendar images. The stable prefix appeared at 5.244 seconds. The field read Friday at 12.560 seconds. The earlier instruction was revoked at 25.408 seconds. Final dictation arrived at 31.128 seconds and the field read Saturday at 35.698 seconds. Two edits occurred, with a correct code and zero saves or sends. This exercises correction after a dispatched edit, separately from steering before dispatch.

## Timing and safety boundaries

- Two independent windows used real ScreenCaptureKit streams and synthetic display IDs. With eight new frames on the other stream and no target change, the wait lasted 421 ms. A changed target was sampled at 205 ms and returned at 290 ms while the other stream advanced three frames. Physical dual-display hot-plugging remains untested.
- With a fixed 50 ms polling interval, the global revision and targeted timestamp checks returned at 250/250, 600/250, 200/600, 200/550, 600/600 and 350/350 ms. Cases three and four prevent an unrelated display update and a late pre-input frame from acknowledging the operation. These are synthetic traces.
- P95 was below 0.01 ms in each of 100 simulated key, pointer and PCM callback invocations per category. Another 100 checks covered revocation before dispatch. This excludes device, recognition and network latency.
- A separate final run used the built-in speaker, built-in 48 kHz microphone and scripted decisions. The interval from the first above-threshold hardware buffer to revocation of the old action permission was **12.16 ms**. This is one sample. It does not establish a device P95 or the time from a person speaking to understanding their intent. Both hardware runs preserved system volume and saved no microphone recordings.

## Usage and reproducibility

The shared ledger shows **299/300 attempts** with no duplicates or gaps. The microphone test used 3, two steering tests used 8, the Arena pilot used 18, primary Arena used 161, primary Mac used 90, B1 follow-up used 16, the interrupted trial used 1 and the Preview follow-up used 2. A pilot connection failed before a model decision. Pilot and follow-up results do not replace primary observations.

Token counts sum known input and output. Both primary batches reported zero cached tokens. Estimates use [standard Terra rates](https://developers.openai.com/api/docs/models/gpt-6.1-terra) for known usage, excluding unreported usage, cache writes and account discounts. Per-success estimates divide the whole arm’s estimate by its successes. Actual account charges were not checked.

Both arms used identical binaries within a batch. The first 12 SHA-256 digits for the Rust test binary and native helper are `93f07d9f2b81` / `61fc0feef467` for Arena, `2a337e3f77e4` / `16121bb76832` for Mac, and `1a9cb29a4862` / `afa0980e0354` for the follow-ups. Trial specifications include full hashes. The working tree was based on `e7f2d409cb`. The primary batches preceded handshake overlap and reuse of speech references after waiting. Follow-ups covered only the specified cases.

## Installed app verification

The final `just check` passed with 166 workspace tests passing and 10 ignored by default. Additional checks covered four `just smoke-native` tests, 91 offline replays, 24 capability tasks, 35 UI checks, seven evaluator tests and 29 native scenarios. The window, microphone and live-model checks are described separately above.

The update retained the Dock path and Apple Development signing identity. The app, service and helper each verified the previous and new signing requirements against each other. Temporary-service checks covered session model selection, duplicate launch prevention, local consent and exit cleanup. Launching from the Dock and pressing ⌘⇧Space showed Terra. Screen diagnostics observed a 720 × 424 blue frame followed by an orange frame 336 ms later. Input diagnostics accessed the Dock through Accessibility, enabled takeover monitoring and received a 48 kHz microphone sample. Diagnostics stopped without sending test images or audio to a model.
