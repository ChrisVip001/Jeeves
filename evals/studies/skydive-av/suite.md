# All 13 public ladder games

[中文](suite.zh.md) · [Findings and reproduction](README.md) · [Trial data and build digests](scores.json)

Jeeves averaged **297.8** and MiniSkydive **86.8** on the same Mac, with nine wins for Jeeves, two draws and two losses. The players used GPT-6.1 Terra, the same English prompts, recognizer, seeds, browser and per-game limits. Each controller decided when to observe, act and stop. One pair per game counts toward the primary result. One comparison cannot estimate performance over many runs or establish official rankings.

Since the [previous run](../skydive-paired/README.md), Jeeves improved from 91.0 to 388.0 on audiovisual tasks while its overall score fell from 320.0 to 297.8. MiniSkydive also fell from 232.5 to 86.8 overall. Request latency and sampling changed between runs, so the difference cannot be attributed solely to the refactor.

## Per-game scores

| Group | Jeeves | MiniSkydive | Difference |
| --- | ---: | ---: | ---: |
| A · Dynamic vision | 266.5 | 102.5 | +164.0 |
| B · Audiovisual | 388.0 | 82.7 | +305.3 |
| C · Real-time collaboration | 293.0 | 102.5 | +190.5 |
| D · Long-term memory | 374.5 | 124.0 | +250.5 |
| E · Integrated tasks | 210.0 | 55.8 | +154.3 |
| 13-game mean | 297.8 | 86.8 | +211.0 |

Pairs are in Jeeves / MiniSkydive order. Passed counts Cups hits across ten rounds and levels cleared out of five elsewhere. Attempts include handshakes and interruptions. Inputs are acknowledged browser actions, including Start. End means the controller lasted until scoring.

| Game | Jeeves | MiniSkydive | Passed | Attempts | Inputs | End reason |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Cups | 180 | 0 | 2 / 0 | 33 / 9 | 11 / 3 | end / connection |
| Penguin | 353 | 205 | 2 / 1 | 29 / 15 | 29 / 9 | end / end |
| That | 770 | 248 | 5 / 1 | 62 / 31 | 16 / 10 | end / end |
| Chorus | 394 | 0 | 3 / 0 | 33 / 20 | 7 / 1 | end / end |
| Foley | 0 | 0 | 0 / 0 | 27 / 17 | 7 / 4 | end / end |
| Stop | 38 | 18 | 0 / 0 | 26 / 13 | 10 / 5 | end / end |
| Studio | 548 | 187 | 2 / 0 | 56 / 27 | 46 / 16 | cap / end |
| Courier | 678 | 232 | 0 / 0 | 60 / 23 | 27 / 15 | cap / connection |
| Festival | 71 | 16 | 0 / 0 | 19 / 38 | 20 / 26 | connection / end |
| Duet | 2 | 16 | 0 / 0 | 36 / 18 | 14 / 8 | end / end |
| Desk | 826 | 170 | 4 / 0 | 50 / 32 | 200 / 26 | end / end |
| Mask | 12 | 37 | 0 / 0 | 42 / 33 | 31 / 22 | cap / end |
| Robot | 0 | 0 | 0 / 0 | 58 / 22 | 40 / 12 | cap / connection |

Excluding Cups, Jeeves passed 16/60 levels and MiniSkydive passed 2/60. MiniSkydive timed out on Cups, Courier and Robot. Jeeves timed out on Festival. Excluding all four pairs gives **327.0 / 97.9** over nine games. Restricting the comparison to the seven games in which both controllers lasted until scoring gives **340.4 / 93.9**. Each filter changes the mix of tasks. All 13 remain in the main result.

The host reported the Festival timeout through the answer channel. The audit previously classified it as an intentional stop. This diagnostic now requires both a transport interruption message and an outstanding request with no completed decision. No exported score changed.

## First input and subsequent actions

| Primary suite | Jeeves | MiniSkydive |
| --- | ---: | ---: |
| Outbound attempts | 531 | 298 |
| Upgrades | 14 | 13 |
| Incomplete requests | 8 | 12 |
| Completed decisions | 509 | 273 |
| Fast | 402 | 259 |
| Review | 107 | 14 |
| Tool calls | 509 | — |
| Browser inputs | 458 | 157 |
| Reported input tokens | 2,909,507 | 8,627,127 |
| Including cached tokens | 1,603,319 | 7,929,726 |
| Uncached input tokens | 1,306,188 | 697,401 |
| Reported output tokens | 16,632 | 4,681 |
| Decisions reporting usage | 509 | 273 |
| Payload (decimal MB) | 149.0 | 396.5 |
| Median decision, ms | 3,904 | 9,918 |
| 90th percentile decision, ms | 6,816 | 24,866 |
| Median interval between inputs, ms | 1,017 | 15,899 |
| Consecutive inputs within one second | 222 / 445 | 0 / 144 |
| Median time from grant to first input, ms | 10,205 | 5,490 |
| Median first-turn time to content, ms | 2,260 | 2,223 |

Token totals include only usage reported for completed decisions. MiniSkydive emits text actions and has no equivalent to the Jeeves tool-call count. Both used WebSocket for all completed decisions. Jeeves sent smaller payloads but made more requests and used more uncached input and output tokens. Actual charges for each path are unknown.

- Median first decisions took 2,500 and 2,495 ms. Median times from page readiness to first input were 6,733 and 2,358 ms. In 11/13 Jeeves starts there were 21 consecutive observation pairs with no action request in between. The bridge increments its ID for every observation and action request. Adjacent observation IDs establish that the executor received no intervening action. The original run did not store arguments, so IDs alone cannot establish the reason for each instance.
- The first browser input usually clicks Start. The end-of-speech to Mac input test has a different clock. Consecutive actions include multiple inputs from a single decision. On Desk, 163 of 199 Jeeves intervals fell within a second, with a 91 ms median. In Duet, which requires repeated decisions on new signals, the players hit just 1/157 and 2/157 beats.
- Capture targeted 85 ms. On Robot the longest observed frame gaps were 1,119 and 2,126 ms. The readers discarded 1,104 and 903 blocks with duplicate or decreasing playback timestamps in Robot. No blocks were dropped for this reason in That, Chorus or Foley.

## Three audiovisual tasks

1. **That** had identical normalized captions in order for all 15 utterances. Median time from speech onset to caption differed by 9 ms. Jeeves made 12 correct and three incorrect selections with no omissions. MiniSkydive made four correct and two incorrect selections, leaving nine unanswered. For rounds with a selection, median selection times were 5.61 and 10.19 seconds. Median decisions took 3.44 and 8.57 seconds, with median payloads of about 269 and 1,565 kB. In the earlier run, Jeeves stopped prematurely despite a faster decision median of 1.86 versus 3.27 seconds.
2. **Chorus** had ten Jeeves listening windows. Six triggered, all hits, with no false alarms. Time from the last note to dispatch had a 63 ms median. The game recorded delays of 117–142 ms. Jeeves scored twice on each of the first three levels and missed both remaining levels. It watched for an old motif after a change and later missed a correct melody because accompanying notes interrupted the required sequence. MiniSkydive made no answer keypresses.
3. **Foley** had zero hits out of 54 for both players. None of the three Jeeves color conditions fired. Of six direct presses, five were outside every timing window and one was on time for the wrong sound. For MiniSkydive the corresponding counts were two and one. Median decisions took 5.56 and 10.06 seconds. Even the first level allowed only 1.3 seconds of lateness. Choosing a useful signal, location and key in advance remains a limitation.
