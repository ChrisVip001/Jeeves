# From end of speech to first input · 2026-12-22

[简体中文](responsiveness.zh.md) · [User guide](../../docs/desktop-control.md) · [Reproduction](README.md) · [Earlier full suite](results.md) · [Same-model comparison with MiniSkydive](../studies/skydive-paired/README.md)

**The Mac can work in a covered window while another app is in use. It can batch independent inputs in one view. Decisions that depend on each new frame still take seconds.** GPT-6.1 Terra passed 23 narrowly scoped Mac trials and neither of two public real-time Arena trials. Fewer short utterances were missed. Transcription errors can still change the meaning of an instruction.

## First input after speech

The same synthetic Mandarin request to change the weekday to Friday played into the on-device recognizer at real-time speed in a dedicated AppKit calendar. Only a transcript matching the fixed phrase allowed the script to submit the preset text. Terra had to edit the field and report a random code. Seeds 5018, 3868 and 6798 rotated the order of three configurations. All nine trials used build A, made two inference requests each and passed. No GPT-Live connection was involved.

| Build A configuration | Speech end to first system input in seconds | Median in seconds | Median task time in seconds |
| --- | --- | ---: | ---: |
| Connect on transcript, low | 5.556 / 5.532 / 5.859 | 5.556 | 10.522 |
| Preconnect, low | 4.817 / 4.631 / 3.760 | 4.631 | 8.817 |
| Preconnect, none on first decision | 3.550 / 3.296 / 4.797 | 3.550 | 9.636 |

The interval starts at the end of the last voiced audio block and ends just before the OS call. Task time includes speaking, startup, readback and the answer. Median time to first input fell 2.006 seconds, about 36%. Against preconnected low, none moved first on two of three seeds but took 0.819 seconds longer by median task time. Network and service load vary. Three trials per arm cannot establish a reliable speedup for other tasks.

Build B filtered caret-only differences and allowed a longer quiet interval. Two repeats used the first two seeds. The inference interval includes transport. Dispatch includes local checks.

| Seed | Transcript | View preparation | Network and inference | Dispatch | Total in ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| 5018 | 820 | 40 | 2367 | 31 | 3258 |
| 3868 | 743 | 46 | 4306 | 34 | 5129 |

## Mandarin recognition

The pre-refactor and updated native fixtures received identical 24 kHz mono samples in 10 ms blocks. Cases included quiet speech, numbers, corrections, code switching and a 430 ms pause. Each case started with 500 ms of background noise. Pairs below are ordered before / after.

| Cases | Nonempty | Whole sentence matched | Total character edit distance |
| --- | ---: | ---: | ---: |
| Tingting, 10 common phrases | 7 / 10 | 4 / 6 | 26 → 7 over 96 characters |
| Tingting, 10 additional phrases | 6 / 10 | 4 / 6 | 32 → 9 over 93 characters |
| Reed, same additional phrases | 8 / 10 | 0 / 0 | 46 → 33 over 93 characters |
| All 30 | 21 / 30 | 8 / 12 | 104 → 49 over 282 characters |

- Exact match requires one final transcript and ignores punctuation, spaces and case. “三点半” and “3:30” differ. Character error rate fell from 36.9% to 17.4%, counting deletions, substitutions and insertions. The correct text was among combinations of alternatives in 17 cases. Only the test can compare against ground truth. This does not count as 17 correct transcripts.
- For cases with text, the median time from onset to first caption fell from 1,094 to 824 ms. The median time from speech end to final transcript changed from 642 to 637 ms. A tap and a noise-only case produced one empty event on the older version and none on the new one. Real speakers and accents need separate checks. Select the microphone and use **本机试说** before sharing, or choose **先校对，回车后执行** for names and numbers.
- A debug variant with fast captions disabled matched the same 12 of 30 sentences. Its median first caption took 2,577 ms. Build settings differed, so this is only a diagnostic comparison.
- A separate built-in microphone and speaker check initially timed out after nine seconds in persistent room noise. With a rolling lower-quartile noise estimate and transient filtering, the final native fixture received the short script as one matching segment through the 48 kHz built-in microphone. Revocation took 12.1 ms from the triggering block. Final transcription took 742 ms from the last voiced block. The first interval excludes detection time and both exclude model inference. Microphone audio was neither stored nor transmitted.

## Background and continuous input

- Build A used three real TextEdit and three Preview trials. Another process covered the target and the bar was collapsed. TextEdit edits required the original temporary document and window, correct text and a single write receipt. Preview required the exact number. All six passed. Takeover events went directly through the gate callback. No keys were sent to a user's foreground app. Later offline checks continuously edited the covering app's own text while verifying it stayed in front. They covered background presses, edits, scrolling and restoring the bar.
- Terra chose six independent fields in one call and read back the code in a second request. Build A had two trials per setting. With low, median first decision, time between the first and sixth OS calls and total task time were 7.700 s, 365 ms and 10.891 s. With none they were 7.987 s, 323 ms and 11.222 s. Typed input retained low. Build B used compact step arrays on both low seeds. The first output fell from 168 to 112 tokens. Median decision, input span and task time were 7.130 s, 353 ms and 9.746 s.
- Scripted trials use the same window checks and system input. A changed target, competing edit to the next field or manual takeover prevents the remaining inputs. Stage Manager thumbnails cannot reliably locate a field by pixels. The next edit can reuse a recent post-input view only with a named Accessibility control and a verifiable original value.
- Background input needs verifiable native controls. It cannot inject global keyboard or mouse events into a covered window or drag arbitrarily on custom canvases. Minimization, document switches and geometry changes invalidate the target.

## Final local regression

The native fixture `68f0be976bd1a42c` passed 47 default scenarios, six additional ones, eight standalone window trials and three Rust-to-native integration checks. Source digests matched before and after the run. The following measurements used scripted decisions and consumed no outbound attempts.

- In a roughly 30-second synthetic instruction, the first clause stabilized at 3.064 s. The fixture read Friday back at 3.334 s, retracted the old instruction at 24.234 s and read Saturday back at 30.324 s. The correction arrived after the first edit and needed a separate receipt.
- Preview, TextEdit and the calendar each ran once under a covering foreground process that made 4, 10 and 9 local edits respectively in its own editor. In another trial the bar was collapsed before speaking. The foreground editor changed 52 times and the background field changed once. No keystrokes were injected into a user's foreground app.
- A 20-event scroll took 543 ms. A simulated pointer takeover limited the scroll to seven events. A synthetic spoken stop in the background limited it to three. Intercepting native drag events before OS delivery recorded 37 events in 562 ms, or 12 events when interrupted. Each path released the mouse button exactly once. This check does not test the final drop in a real Mac application.
- Five further rounds rotated the order of the six-field form cases. Only the interval between the first and sixth OS inputs is timed below. The first decision and final readback are excluded.

| Execution | Five runs (ms) | Median (ms) |
| --- | --- | ---: |
| Foreground, one at a time | 1328, 1325, 1353, 1354, 1361 | 1353 |
| Foreground sequence | 293, 324, 328, 290, 316 | 316 |
| Background sequence | 517, 530, 528, 531, 517 | 528 |

The fixture previously removed temporary documents before TextEdit finished saving. Eight dedicated test processes remained. We verified their launch arguments, single temporary window path and synthetic text before cleanup. The fixture now waits for a normal quit before deleting its file and checks both outcomes. All eight additional foreground and background trials passed with fixture `33d7227f02ff7f4e`, including changes to an identifier, a time and an English suffix. All six dedicated Preview and TextEdit trials confirmed cleanup. No dedicated process remained.

## Real-time limits

Build C ran one trial per arm of public [Skydive-Arena](https://github.com/MiG-NJU/MiniSkydive/tree/5e8403d8baa7a8c7903e6c8ad14bc6c68f046970/skydive-arena) C1 “我没叫你停”, level 1. Both arms used the normal clock, viewport, pointer and on-device captions from page audio. Each trial allowed seven outbound attempts including upgrades, then waited for the official result. No sealed tasks ran.

| Setting | Upgrades / inference | Tool calls / dispatched | Median decision | Score | Passed |
| --- | ---: | ---: | ---: | ---: | --- |
| Fixed medium, HTTP | 0 / 7 | 7 / 4 | 2.330 s | 59/1000 | No |
| Adaptive, WebSocket | 1 / 6 | 6 / 4 | 1.835 s | 111/1000 | No |

Both runs started the task and printed three times. Neither stopped correctly. Adaptive decisions still took 1.70–3.94 s each. Batching and timed scrolling or dragging help once the actions are known. Reacting to a new signal still requires a model round trip. These ceilings include upgrades, so scores cannot be subtracted from the [earlier full suite](results.md) to infer a speedup.

## Accounting and builds

| Batch | Passed / tried | Upgrades | Inference | Tool calls | Input / output tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| A · 9 voice, 4 forms, 6 background | 19 / 19 | 19 | 35 | 16 | 49,439 / 1,306 |
| B · 2 voice, 2 forms | 4 / 4 | 4 | 8 | 4 | 12,828 / 352 |
| C · public Arena | 0 / 2 | 1 | 13 | 13 | 32,367 / 403 |
| Total | 23 / 25 | 24 | 56 | 33 | 94,634 / 2,061 |

One ledger recorded attempts 1 through 80 with no gaps or missing inference usage. At the rates used by the [evaluation guide](README.md), the estimate is about USD 0.105. Actual billing may differ. Live voice trials used only the known script after a local match. Outbound content was limited to isolated test windows, public task images and test text. No personal desktop or raw microphone audio went to the model.

Each batch pinned a pair of binaries. These are the first 16 hex digits of each SHA-256 digest.

| Batch | Rust | Swift |
| --- | --- | --- |
| A | `088bc717c3d040d3` | `d23b0bf8872a61be` |
| B | `7738f6623c6a65d4` | `9756fd9af638d1fd` |
| C | `c2ee994ea1ad783e` | `3d0b66d8af03f438` |

The dictation replay used older helper `afa0980e0354845f` and updated helper `7c438cc04fb13143`. Later microphone preview, drag release and background form changes were tested locally. Live results cover the frozen development builds. The final Dock package made no further paid requests.
