# Thirteen public Skydive-Arena ladders with the same Terra model

[简体中文](README.zh.md) · [Trial records and hashes](scores.json) · [Source analysis and reproduction](protocol.md) · [Local dictation](speech.md)

**Jeeves scored 320.0 and MiniSkydive 232.5.** Under equal per-task attempt limits, Jeeves won eight of the thirteen pairs, tied two and lost three. The mean difference was 87.5 points. Excluding Cups, Jeeves passed 14/60 levels and MiniSkydive passed 8/60. Spreadsheet and collaborative editing account for most of the lead. Audio-visual performance still trails MiniSkydive.

[The earlier Jeeves mean of 111.3](../../desktop/results.md) covered twelve Chinese first levels. Eleven trials hit the attempt limit. [MiniSkydive’s published 453.0](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/MiniSkydive_Technical_Report.pdf) used DeepSeek-V4.1-Flash, different speech recognition and a dedicated evaluation program. The new comparison cannot isolate how many points the refactor gained. The published score remains unreproduced here.

## Interpreting the scores

Both programs used the same GPT-6.1 Terra account, English task guides, official seeds, isolated 1280 × 800 Chromium, local page audio processing and input actuator. The shared setup allowed only public prompts, isolated page images, local audio features and test instructions in requests. Neither used GPT-Live. Each controller retained its own memory, instruction format, review and action selection. The final score is the unweighted mean of the thirteen official task totals. Retests are separate.

| Group | MiniSkydive | Jeeves | Delta |
| --- | ---: | ---: | ---: |
| A · Dynamic vision | 199.5 | 263.0 | +63.5 |
| B · Audio-visual | 286.0 | 91.0 | -195.0 |
| C · Collaboration | 248.5 | 546.0 | +297.5 |
| D · Long-horizon memory | 408.0 | 609.0 | +201.0 |
| E · Comprehensive | 113.3 | 262.8 | +149.5 |

Each pair below lists MiniSkydive first, then Jeeves. Passed counts correct rounds out of ten for Cups and levels out of five elsewhere. Attempts include connection upgrades and unfinished requests. Inputs count browser actions that returned success, including Start. Finish means the controller was still active at the end, regardless of success.

| Task | Mini | Jeeves | Delta | Passed | Attempts | Inputs | End |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Cups | 157 | 135 | -22 | 3 / 2 | 45 / 46 | 11 / 16 | finish / cap |
| Penguin | 242 | 391 | +149 | 1 / 2 | 42 / 41 | 31 / 32 | cap / finish |
| That | 837 | 260 | -577 | 4 / 1 | 62 / 24 | 14 / 5 | cap / answer |
| Chorus | 0 | 0 | 0 | 0 / 0 | 38 / 28 | 1 / 1 | cap / finish |
| Foley | 21 | 13 | -8 | 0 / 0 | 36 / 36 | 12 / 9 | cap / cap |
| Stop | 116 | 259 | +143 | 0 / 0 | 40 / 31 | 19 / 45 | cap / finish |
| Studio | 381 | 833 | +452 | 2 / 4 | 56 / 56 | 30 / 74 | cap / cap |
| Courier | 486 | 700 | +214 | 0 / 0 | 60 / 60 | 21 / 29 | cap / cap |
| Festival | 330 | 518 | +188 | 0 / 2 | 58 / 58 | 31 / 69 | cap / cap |
| Duet | 0 | 26 | +26 | 0 / 0 | 40 / 40 | 16 / 46 | cap / cap |
| Desk | 412 | 973 | +561 | 1 / 5 | 74 / 61 | 64 / 197 | cap / finish |
| Mask | 41 | 52 | +11 | 0 / 0 | 42 / 42 | 29 / 35 | cap / cap |
| Robot | 0 | 0 | 0 | 0 / 0 | 58 / 7 | 18 / 4 | cap / answer |

**The ceilings mattered.** MiniSkydive stopped at the cap in 12 trials and Jeeves in seven. Jeeves also ended twice with a text answer. The page continued in real time until official scoring. No pair had both players still active at the end. This tests delivery under matched limits. An uncapped ranking and run-to-run variance remain unknown.

- Every completed response used WebSocket except MiniSkydive’s Penguin trial, which fell back to HTTP streaming. The mean difference for the 12 pairs with matching transport was +82.3.
- Removing any one task leaves at least a 48.0-point advantage. Desk and Studio account for 1,013 of 1,137 total points of difference. Removing both leaves an 11.3-point mean advantage over eleven tasks.
- Sampling targeted 85 ms. The largest measured frame gaps occurred in Robot at 936 and 878 ms. [Trial records](scores.json) include actual frame counts and gaps, hashes of the prompts, tasks and official exports, level outcomes, timings and controller stop times.

## Where the two controllers differ

The [source comparison](protocol.md) shows how MiniSkydive can start executing complete lines while the model still emits text. It accepts new views and captions, shares history and can look up past events. Jeeves previously relied heavily on the current screen and textual receipts. The new controller retains a short timeline of shared-window changes, aligns speech with screen evidence and places earlier views before their corresponding actions. Only the current view grants input authority. Jeeves reviews the previous result at the next ordinary decision and checks each step of a batch. Both programs request `none` and `low`, but they choose different review points and send different numbers of inputs per decision.

- In **Desk**, Jeeves issued 197 inputs in 60 completed decisions, getting all 46 data items and 19 revisions right. MiniSkydive issued 64 inputs in 73 decisions. Both completed 55 decisions in **Studio**. Jeeves completed 33/34 steps and MiniSkydive completed 13/34.
- In **That**, Jeeves made four correct selections, then gave a progress update as a final answer at about 67 seconds. It left eleven selections unanswered. MiniSkydive got 13/15. The follow-up build lets the model give progress while waiting. A wait consumes the view and requires a new observation. No user instruction is replayed.
- In **Courier**, Jeeves delivered 16/16 orders but sorted only 12/40 parcels in the first four levels. It provided no further input in the fifth. It scored 700 and passed zero levels. Both programs made only 2/5 correct stop decisions in **Stop**. Most of the score difference came from print volume.
- Neither program hit a target in **Chorus**. They hit zero and six notes out of 157 in **Duet**. Local captions and approximate zero-crossing rates cannot convey a complete melody. **Mask** also exposed weak continuous tracking. Neither player sorted an item in **Robot**. Jeeves requested a drag while the pointer was already down, which the actuator rejected. It later tapped S once and reported at about 21 seconds that it could not control the gripper reliably.

## Timing and usage

Times are milliseconds and default to medians. Start measures from the point where the test page and controller are ready, including the initial connection and decision. Subsequent decisions exclude the first completed response of each trial. Gaps measure adjacent input start times within a trial, including multiple inputs from one decision. Excluding Desk, the task with the most inputs, median gaps were 4,809 and 2,905 ms. New decisions still take seconds.

| Metric | MiniSkydive | Jeeves |
| --- | ---: | ---: |
| Start to first input | 3,488 | 4,076 |
| First completed decision | 3,522 | 4,011 |
| First decision output tokens | 10 | 35 |
| Subsequent decisions | 2,998 | 2,353 |
| All decisions, median / p90 | 3,014 / 4,390 | 2,370 / 3,193 |
| Input gap, median / p90 | 3,920 / 14,964 | 849 / 8,851 |
| Gaps up to one second / all gaps | 0 / 284 | 278 / 549 |
| Attempts / of which handshakes | 651 / 13 | 530 / 13 |
| Completed decisions / unfinished requests | 637 / 1 | 517 / 0 |
| Fast / review | 599 / 38 | 256 / 261 |
| WebSocket / HTTP streams | 596 / 41 | 517 / 0 |
| Tool calls / browser inputs | — / 297 | 515 / 562 |
| Rejected / unsettled inputs | 0 / 0 | 1 / 0 |
| Input tokens / of which cached | 31,073,761 / 28,721,165 | 3,588,425 / 2,220,178 |
| Uncached input / output | 2,352,596 / 10,204 | 1,368,247 / 20,268 |
| Request payload, MB | 1459.4 | 191.1 |
| With usage / completed decisions | 637 / 637 | 517 / 517 |

Jeeves started 588 ms later, with faster subsequent decisions and inputs. MiniSkydive emits command lines and Jeeves returns complete tool calls. Tool counts cannot be compared directly. Effort is the requested setting. Token totals cover reported usage. One MiniSkydive request was unfinished at the end of Cups. Request bytes exclude transport overhead. Uncached input fell while generated output rose. Actual charges depend on the provider.

## Independent retests

The primary and Penguin test binary digests both start with `ecaeae33a01a0f38`. The That retest used `9810a3810f67d9ce`. The audit checked the model, prompt and task hashes, capture scripts, upstream sources and speech resources. The installed app includes later fixes. It did not run a second full series.

1. [That](followup.json) used the follow-up build. Changes distinguished progress from termination, prevented stacked waits, corrected view reuse and checked response ownership. The upstream controller stayed unchanged. Both arms used 62 attempts over WebSocket. MiniSkydive got 10/15 correct, passed four levels and scored 642. Jeeves got 11/15 correct, passed three levels and scored 711. It stayed active until hitting the cap at about 221 seconds. The premature progress answer at 67 seconds did not recur. MiniSkydive itself dropped from 837 to 642, so the size of the improvement cannot be attributed solely to code changes.
2. [Penguin](routecheck.json) used the original build to check the transport difference. MiniSkydive scored 255 and Jeeves scored 261. Both ran over WebSocket. As a transport sensitivity check only, substituting this pair with the other 12 unchanged yields 233.5 and 310.0. Neither repeat enters the primary scores.

The ledger reconciled 1478 of 1500 attempts. Selection and diagnostics used 100, the full series used 1,181, the That repeat used 124 and the Penguin repeat used 73. All upgrades, failures and repeats count. The remaining 22 attempts were unused.

## Mac installation and regression checks

The Arena models controlled the offline web page only. Separate native tests ran the latest source on this Mac. Scripts provided the decisions and real applications received the inputs.

- All 49 native scenarios, seven targeted reruns and ten isolated window tasks passed. Each of the five background tasks used a collapsed bar and covered target. A foreground application kept focus and received 5, 10, 10, 10 and 10 inputs respectively. The dedicated Preview and TextEdit instances only used test documents and verified closure on exit.
- Elapsed time from the first of six writes to the last was 432 ms in a foreground batch, 1,558 ms with individual round trips and 699 ms in a background batch. Drift and takeover tests retained only the first confirmed write. Foreground video and covered-window stills both yielded five earlier views, waking waits after 311 and 353 ms.
- Two silent synthetic voice trials in normal mode took 932 and 924 ms from speech end to first input. The longer pause mode took 1,183 ms. Scripted decisions exclude online inference and cannot predict latency for a person using a live model. A spoken change from Friday to Saturday left Saturday in the field. See the [separate Mandarin evaluation](speech.md).
- `just check`, `just smoke-native`, `just check-harness` and `just check-ui` passed. The in-place developer app kept its Apple Development signing identity. Launch from the pinned Dock item verified a single instance and a test window changing from blue to orange in two 720 × 424 frames 295 ms apart. No images left the machine during this check. These trials used no personal desktop, physical microphone or sealed tasks.
