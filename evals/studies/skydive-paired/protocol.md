# Two real-time controllers on one model

[中文](protocol.zh.md) · [Desktop experiments](../../desktop/README.md) · [Mac controls](../../../docs/desktop-control.md)

## Reading the code and the paper

The comparison runs the public MiniSkydive controller at `fb156f9` and the Jeeves desktop decision loop on one isolated browser interface. The paper's **453.0** was obtained with a different setup. It does not predict the score of this controller on Terra.

| Stage | MiniSkydive code | Jeeves implementation |
| --- | --- | --- |
| Listening and watching | [Task entry](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L583) hands the request to the current goal. The [update queue](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L769) takes captions and changed frames during inference, removes consecutive duplicates and retains up to 24 frames. The [sampler](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L726) selects up to five for the next step | [Single-window capture](../../../clients/desktop/native/WindowMotion.swift) samples locally. [Evidence selection](../../../jeeves/src/workbench/desktop/motion.rs) prioritizes frames around speech onset, then samples the remaining changes. Only the latest view authorizes inputs |
| Acting quickly | The [streaming loop](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L1264) sends complete command lines to a concurrent execution queue. Wait, completion, errors and burst length affect when it reviews | The [model](../../../jeeves/src/workbench/desktop/model.rs) and [dispatcher](../../../jeeves/src/workbench/desktop/mod.rs) use one restricted `bash` tool. They validate complete calls and track the confirmed prefix of a sequence. There is no shell access |
| Review | At review points the [runtime](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L1597) awaits the [reflector](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/reflector.py#L236), with recall by time range. [Defaults](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/config.toml#L57) allow 36 steps per task and 12 per burst | The next decision reads the new image and preceding receipt together. A scoped live window uses `none` for speed and `low` for edits, uncertain feedback and deliberate inspection. There is no extra critic request |
| Memory and recovery | Both modes append to [shared history](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/context/memory.py#L81). [Recall](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/context/history_store.py#L665) retrieves local details. The [idle watcher](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L795) can react to later activity | Prior images go before their corresponding actions, keeping a stable prefix. During the active instruction, the cache rotates after five decisions, a 12-second span or 1.5 million encoded bytes. A stop, scope change or new instruction clears it. Kernel recovery records omit images. Uncertain effects cannot be replayed |

The [technical report](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/MiniSkydive_Technical_Report.pdf), pages 9, 16, 20 and 24–26, uses DeepSeek-V4.1-Flash, Silero and Qwen3-ASR-1.7B. Its dedicated GUI protocol uses short JSON on the fast path and moves slow verification off that path. The published desktop runtime emits line commands and awaits review. The checkout includes the tasks and desktop runtime. We did not find a runnable copy of the paper's separate contestant. The project also supplies [local SenseVoice](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/audio/asr.py#L120). The ordinary path works without GPT-Live.

In the paper's own ablations the full score is 453.0. Removing the fast mode gives 394.7, removing post-action review gives 396.8, removing shared context gives 267.7 and removing rolling memory and recall gives 280.8. The effects are not additive or transferable point estimates for Jeeves. They motivate checking whether the agent still has earlier evidence, sees an actual post-action change and stays active for the requested duration.

## Model selection and capture diagnostics

Each model had its own connection and located Start on three public menus. All three returned coordinates inside the button on all three screens. The first response includes connection setup and the animated Cups frame differed slightly. The second and third screens matched across models by digest. Terra had the lowest mean completion time on these two warm requests. These few observations only explain the choice for this experiment.

| Model | First (ms) | Second (ms) | Third (ms) | Last two mean (ms) |
| --- | ---: | ---: | ---: | ---: |
| GPT-5.6 Luna | 3,056 | 1,806 | 1,395 | 1,600.5 |
| GPT-6 Luna | 3,744 | 1,668 | 1,875 | 1,771.5 |
| GPT-6.1 Terra | 3,769 | 1,504 | 1,532 | 1,518 |

Two timed Studio calibrations allowed 10 attempts per arm each. Each trial produced nine model responses. When Jeeves placed earlier views before their corresponding actions, reported input increased from 27,463 to 49,586 tokens. Cached input rose from 0 to 27,346 and uncached input fell from 27,463 to 22,240. Excluding the first request, median completion time went from 2,138.5 to 2,255 ms. Different outputs and actions preclude attributing a speedup to this change. The scored build also deduplicates images.

Before the full comparison, 100 attempts were debited. The menu probes used 12 and the timed calibrations used 40. An earlier audio tap accumulated callbacks and a post-action capture timed out in Cups. That trial used 46 attempts and produced no official export. The fix shares one mix callback per audio destination and disables audio capture for Cups. Another connection closed before the first reply or input, consuming two attempts. Both remain in the ledger. The full series locks a separate build and includes every scored trial.

## Matched conditions

- Use the English Agent guides in the [public suite](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/skydive-arena/README.md) at 1280 × 800 in a foreground, offline Chromium tab. Each trial uses a fresh context with a running clock. The model clicks Start. Cups uses ten weighted rounds under `A1-official-v1`. The other tasks use `live-01`, progressing from L1 to L5 even after failures. The suite mean weights the 13 tasks equally. No sealed tasks.
- Both arms use identical Rust transport code, the same account and GPT-6.1 Terra. Each trial starts with a fresh connection. Responses WebSocket is preferred, with HTTP streaming available on upgrade failure. The first player alternates by game. Both use the same fast and review effort levels, with their own switching policy, instructions and action representation.
- The [sampler](../../desktop/viewport.py) targets one JPEG every 85 ms. A change means at least 0.35% of the 96 × 60 luminance pixels changed by 16 or more. The screen and audio loops continue while the model is busy. Capture, inference and input queues do not stop the world clock. Each record includes the observed maximum frame gap.
- [Audio](../../desktop/playback.py) comes only from the offline page mix. It uses neither physical microphone nor speaker playback. Both players use the same Silero VAD and local English partial transcription with SenseVoice Small int8. The feed favors recent timestamped captions and otherwise reports approximate zero-crossing frequencies. That summary cannot represent the full waveform or melody. Cups is screen only.
- The [Mini adapter](../../desktop/mini.py) keeps the upstream goal loop, decoder, memory, reflector and idle watcher. The transport translates its messages into the shared Responses connection. Cross-trial memory, OS capture, overlays and slow-mode Bash are disabled. History is local to a trial and removed afterwards. The step limit is the larger of the upstream default and the common attempt cap to avoid cutting one player off early.
- The [Jeeves adapter](../../desktop/player.py) uses the real `serve_with` loop, model, receipts and interruption path. [Test-only controls](../../../jeeves/src/workbench/desktop/tests/matched/keys.rs) have a restricted pointer and keyboard inside the tab. They cannot open apps, run shell commands or act in other windows. Both players use the [same actuator](../../desktop/controls.py). Separate Mac tests cover the native panel. This fixture does not add pixel injection privileges to background control.
- The fixture uses page controls for setup and export. During play it checks only the disappearance of Start and appearance of the final export button. The players cannot see those checks, inspect DOM state, source, clocks, scoring events or answer keys, or access game-specific automation. If a controller stops or exhausts its allowance, the clock runs to the end and missed levels count. [Scoring](../../desktop/score.py) uses only the official download.
- The [runner](../../desktop/tournament.py) caps every player at 46, 42, 62, 38, 36, 40, 56, 60, 58, 40, 74, 42 and 58 attempts respectively. The 1,304 total includes upgrades, failures and requests cut off at the finish. A single new connection is allowed only after no successful decision, input or start, with enough budget and the failed record preserved. Scored trials are never replaced.

## Check offline first

Run from the Jeeves root. Set `MINISKYDIVE` to a trusted local checkout and `SENSEVOICE` to the prepared [recognizer files](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/tree/2365baeacb507f821a0c8120fcee3d484dba7a07). Missing Python packages and browsers require installation. The versions match the Apple Silicon test environment. Only the ONNX asset is needed from Silero. Keep the binary, scripts and upstream archive unchanged during a series. Start a separate series for a rebuilt contestant.

~~~sh
set -eu
study=evals/studies/skydive-paired
work=$(mktemp -d)
mini="$work/upstream"
mkdir -p "$mini/voice"
git -C "$MINISKYDIVE" archive fb156f9b5de4496dca87da8ec197e66aebf77530 > "$work/upstream.tar"
tar -xf "$work/upstream.tar" -C "$mini"
cp "$SENSEVOICE/model.int8.onnx" "$SENSEVOICE/tokens.txt" "$mini/voice/"
(
  cd "$mini/voice"
  shasum -a 256 -c - <<'HASH'
c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51  model.int8.onnx
f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc  tokens.txt
HASH
)
uv venv "$work/env" --python 3.12.13
py="$work/env/bin/python"
uv pip install --python "$py" --no-deps -r "$study/requirements.txt"
"$py" -B -m playwright install chromium
"$py" -B "$mini/skydive-arena/build.py"
"$py" -B "$mini/skydive-arena/check.py"
JEEVES_TEST_ARENA_VIEWPORT=1 "$py" -B -m unittest discover -s evals/desktop
"$py" -B -m unittest discover -s "$study"
cargo test --locked -p jeeves --lib --no-run --message-format=json > "$work/cargo.jsonl"
"$py" -B - "$work" <<'PY'
import json, pathlib, shutil, sys
work = pathlib.Path(sys.argv[1])
binaries = [row["executable"] for line in (work / "cargo.jsonl").read_text().splitlines()
            if (row := json.loads(line)).get("executable") and row["target"]["name"] == "jeeves"]
assert len(binaries) == 1
shutil.copy2(binaries[0], work / "player")
PY
"$py" -B evals/desktop/tournament.py "$work/complete" --binary "$work/player" \
  --mini "$mini" --model gpt-6.1-terra
~~~

## Run with separate approval

The last preflight command only prints a plan. A live series needs a working model login and an explicit outbound allowance in `APPROVED`. Use one absolute ledger path per authorization, sharing that path and ceiling across probes, calibrations and retests covered by the same approval. Historical approvals cannot be reused. Keep raw exports containing input details and on-page text in a private local directory. The report includes summaries, numeric timing, control types and checksums.

~~~sh
"$py" -B evals/desktop/tournament.py "$work/complete" --binary "$work/player" \
  --mini "$mini" --model gpt-6.1-terra --approved "$APPROVED" \
  --ledger "$work/wire.json" --retry-empty --live
"$py" -B "$study/paired_report.py" "$work/complete" --ledger "$work/wire.json" \
  --ceiling "$APPROVED" --json "$work/report.json"
~~~

The [auditor](paired_report.py) compares build records, guide hashes, versions, browser, resolution, recognizers, language, seeds, round shuffle hashes or task keys, attempt limits, exported scores and receipts. It checks for duplicate or missing debits and overruns. Reserve `--partial` for diagnostics. Token totals cover only known provider usage. Upgrades, interruptions and missing usage still count against the outbound allowance. Billing can differ.

For a paired retest explicitly covered by the same approval, keep the new trials in a separate directory. The auditor checks the original suite, later attempt numbers, task fingerprints and common limits. A new binary is allowed. The upstream code, input adapter and speech model must match. Original scores stay in the primary report. This command reads existing records offline.

~~~sh
"$py" -B "$study/paired_report.py" "$work/followup" --followup-of "$work/complete" \
  --ledger "$work/wire.json" --ceiling "$APPROVED" --json "$work/followup-report.json"
~~~
