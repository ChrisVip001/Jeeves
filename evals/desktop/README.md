# Desktop evaluation

[简体中文](README.zh.md) · [Desktop control](../../docs/desktop-control.md) · [Full suite](results.md) · [Voice, background and continuous actions](responsiveness.md) · [Same-model comparison with MiniSkydive](../studies/skydive-paired/README.md) · [Speech and audiovisual retest](../studies/skydive-av/README.md)

This page describes the earlier fixed and adaptive Jeeves arms. The 13 English ladders against MiniSkydive use separate drivers, task settings and allowances. The table describes the internal experiment at the time. See the [desktop guide](../../docs/desktop-control.md) for the current single-window effort settings.

Both arms run the real desktop session, one Terra connection, one `bash` action and the normal receipt loop. The same test binary runs both configurations. The comparison switches exist only in tests.

| Setting | fixed | adaptive |
| --- | --- | --- |
| Model | GPT-6.1 Terra | GPT-6.1 Terra |
| Reasoning | medium | low for typed requests and navigation, none for eligible initial voice requests, medium for review |
| Transport | HTTP/SSE | prefer WebSocket, log actual routes |
| Arena | viewport, sound measurements and local captions | same inputs, plus optional speech reference images |
| Mac | full isolated window | smaller edit readback where eligible, verify against the local original |

This controls the program version and compares the settings as a group. Results cannot establish a separate effect for transport, reasoning effort or resampling. Each arm has the same keys and local safety checks.

## Check locally first

Use a logged-in Mac with screen recording, Accessibility, Input Monitoring and on-device Chinese dictation. The tested environment used Python 3.12, Playwright 1.65.0, its Chromium build and Pillow 13.0.0. Set `ARENA` to a trusted checkout of the [public MiniSkydive directory](https://github.com/MiG-NJU/MiniSkydive/tree/5e8403d8baa7a8c7903e6c8ad14bc6c68f046970/skydive-arena). Run the upstream `build.py` and `check.py` to validate assets and navigation. Use only public tasks.

```sh
sh clients/desktop/scripts/build-control.sh fixture
helper=target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl
"$helper" --check-review
"$helper" --check-streams
python3 -B -m unittest discover -s evals/desktop
python3 -B evals/desktop/native_smoke.py
python3 -B evals/desktop/arena.py --guides "$ARENA"
```

The two-window check uses real ScreenCaptureKit streams with synthetic display IDs. Six matched traces use a fixed 50 ms poll to compare timestamp eligibility. Production uses a separate settling clock. Revocation timings start at the callback, excluding device and transcription latency. The native smoke test opens fresh Preview and TextEdit instances plus a calendar fixture during an idle interval. Edits stay in temporary documents and test controls. This test does not open a microphone. See [desktop control](../../docs/desktop-control.md) for separate acoustic tests.

Preview and TextEdit trials also require `testDocumentClosed: true`. The fixture checks that the temporary document is still the only window of the dedicated process, waits for the application to quit normally, then removes the temporary directory. An additional document or unresolved save sheet fails the test and leaves the window intact for inspection.

## Reproduce the voice and background checks

Use the fixture build above and run these in order. Native checks launch temporary windows. The dictation tests feed paced synthetic audio with seeded noise. Playback and microphone capture are off. To run the same samples through an older fixture first, add `--baseline /absolute/path/to/older/helper` to each dictation command. Keep a separate fixture bundle that supports `--listen-pcm`.

```sh
python3 -B evals/desktop/dictation.py
python3 -B evals/desktop/dictation.py --transfer
python3 -B evals/desktop/dictation.py --transfer --voice 'Reed (中文（中国大陆）)'
python3 -B clients/desktop/tests/control-smoke.py local-dictation voice-entry voice-edit voice-stop
python3 -B clients/desktop/tests/control-smoke.py serial-many sequence-many drag drag-interrupt
python3 -B clients/desktop/tests/control-smoke.py background background-immediate background-scroll
python3 -B clients/desktop/tests/control-smoke.py background-many background-drift background-voice background-scroll-stop
python3 -B evals/desktop/native_smoke.py --arm background
python3 -B evals/desktop/native_smoke.py --arm response
cargo test --locked -p jeeves --lib desktop_window_responsiveness_offline -- --ignored --nocapture
JEEVES_TEST_ARENA_VIEWPORT=1 python3 -B -m unittest discover -s evals/desktop
```

Only with permission to use the microphone and speakers, separately run `JEEVES_TEST_MICROPHONE=1 "$helper" --check-room` and `JEEVES_TEST_MICROPHONE=1 "$helper" --check-acoustic`. The first measures room levels. The second plays a fictional instruction through the built-in speakers and checks built-in microphone capture, interruption and on-device transcription. Neither stores recordings or calls Terra.

## Live tests require explicit approval

Create an absolute `RUN` directory for this authorization. Use the same ledger for all pilots, corrections and follow-ups covered by that authorization. `APPROVED` is the authorized total outbound attempt count. Compile first and copy the test executable printed by the first command to a stable path, then set `BIN` to that path. The compare commands only print the plan by default. Append `--live` to an authorized command once the remaining balance and allowed inputs have been checked. Restrict the selection with e.g. `--only stop that`. Keep scripts and binaries fixed for a batch.

```sh
cargo test --locked -p jeeves --lib desktop_benchmark --no-run
export JEEVES_LIVE_DESKTOP_SESSION=default
export JEEVES_LIVE_DESKTOP_MODEL=gpt-6.1-terra
export JEEVES_LIVE_DESKTOP_BUDGET="$RUN/attempts.json"
export JEEVES_LIVE_DESKTOP_LIMIT="$APPROVED"
python3 -B evals/desktop/compare.py arena "$RUN/arena" --binary "$BIN" --arena "$ARENA"
python3 -B evals/desktop/compare.py mac "$RUN/mac" --binary "$BIN"
python3 -B evals/desktop/compare.py response "$RUN/response" --binary "$BIN" --count-handshake --only voice-0-quick voice-0-cold voice-0-warm form-0-low form-0-none background-0 background-1
python3 -B evals/desktop/report.py "$RUN/arena"
python3 -B evals/desktop/report.py "$RUN/mac"
python3 -B evals/desktop/report.py "$RUN/response"
```

Choose individual cases with `voice-{0..5}-{quick,cold,warm}`, `form-{0,1}-{low,none}` or `background-{0..5}`. Voice and form trials allow up to three attempts. Even background cases edit in TextEdit with up to three attempts. Odd ones read in Preview with up to two. Response trials count every WebSocket upgrade attempt. Use `--count-handshake` for the same accounting within the other suites' existing caps. Give each build a distinct results directory while keeping one ledger per authorization. Reports separate counted `upgrades` from `model_requests`.

- Arena uses a fresh offline Chromium context, Chinese, agent role, official public set, level one. Cups uses a five-round drill. The other games use single mode, default editions and default robot controls. The runner uses setup and result controls to get the public prompt, detect the end screen and download JSON. The model decides when to start, act and submit. The game clock runs normally. Decisions have no access to game internals, answer keys or event logs.
- Images and pointer come from the isolated viewport. The final page mix feeds the same Mac recognizer in memory. Without captions, the adapter can report rough zero-crossing rates. Page audio is untrusted evidence. The model receives no raw audio. Input is delivered directly to the offline page, so this exercises a different boundary from native Mac permissions and approvals.
- Mac trials cover four reads in Preview, three TextEdit tasks and three calendar tasks, each repeated three times with paired seeds and alternating order. Reads require an exact answer. Edits require a verified process, window, field value, one applied operation and a correct visible code. The only allowed write is the expected temporary field value. Taking over interrupts the trial. There is no automatic replay.
- Each trial has its own `spec.json`, model metrics log, `trial.json` and any available `official.json`. Request bodies and audio are never recorded. Each outbound attempt reserves one slot first, even if usage never arrives. Reporting checks pairing, seeds, prompt digests and program hashes. Missing usage is explicit and reported tokens are then lower bounds. At the per-trial cap the adapter only waits for automatic settlement. Unscored outcomes stay blank. Cups has its own point scale and hit count.

## Reproduction and metrics

Mac reads have a one-request ceiling. Edits have two. Only submitted images count toward transfer. If an edit first succeeds on the second request with no budget left for the answer, field verification is recorded and the task fails. Each trial waits for an idle interval.

Add `--onset-only` to reproduce the initial Arena configuration. The default also looks back two seconds for a distinct preceding image. Report them in separate directories.

`first_decision_ms` and `followup_ms` cover the first and subsequent completed decisions. `first_ms` times the first applied action. `source_age_ms` measures the age of the source image at dispatch, and `post_input_ms` measures dispatch to the fresh sample. The [standard Terra price](https://developers.openai.com/api/docs/models/gpt-6.1-terra) uses $1, $0.05 and $5 per million input, cached input and output tokens respectively. The estimate excludes cache writes, missing usage and plan discounts. `usd_per_pass` divides the entire arm’s known token estimate by its successes and stays empty at zero passes. Actual charges depend on the account.
