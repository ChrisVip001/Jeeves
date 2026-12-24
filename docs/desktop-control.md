# Work on your Mac

**English** · [简体中文](desktop-control.zh.md) · [Run locally](local-execution.md) · [Architecture](architecture.md)

Open a disposable draft on your Mac and press **⌘⇧Space**. In the bar at the top of the screen ask “Can you point to the date field?” Check the scope and select **Allow this session** when you submit your first request. Once you see the marker, try “Change it to Friday at 3:30 pm and leave it unsaved.” Guidance and edits work in the same session.

## Start and stop

The Mac bar currently uses Chinese labels.

1. Use a ChatGPT login or Responses connection with access to **GPT-6.1 Terra**, or a **DeepSeek** connection, in the Jeeves desktop app. Select **Work on my computer** at the bottom of the sidebar, or press **⌘⇧Space** in another app while the Jeeves window is open. Drag the bar aside as needed. Change the global binding in **Settings → Shortcuts** or press Delete while recording it to disable it.
2. Type and press Return or select the microphone. The first request asks for permission. Opening the bar alone starts no capture. Check the recipient and model. The bar uses the current connection in a temporary conversation: `gpt-6.1-terra` on a Responses connection, or the selected model on a DeepSeek connection. Chat keeps its original model and reasoning effort. When a ChatGPT login renews, the next request uses the updated credentials for the same account. Reopen the bar after switching accounts or models. The chat draft stays in place.
3. The default scope allows viewing and controlling **the entire Mac** (整台 Mac). Use the menu at the lower left of the permission request to select a display, the **front window** (前台窗口), a **background window** (后台窗口) or **view only** (只看不操作). For a delayed selection, bring the window forward within three seconds. Moving, resizing or switching the target window invalidates the old view. Your grant covers the selected scope for this session.
4. **Allow this session** (允许本次) starts the submitted request. Jeeves can point, navigate, scroll, fill fields and save drafts. Jeeves can replace the focused field or insert a single line at a known caret. Insertion refuses to overwrite a selection. Whole-Mac control also allows switching apps, opening installed apps and selecting another visible window. For the built-in macOS Terminal, Jeeves can switch to the app and move its native vertical scroll bar to inspect output. The panel blocks text, keystrokes, clicks and wheel events in Terminal. Each decision gets a fresh view. Speak or type a correction while it works.
5. Dictation folds the bar into a small listening indicator. Select the keyboard to type again. When the field has focus, **⌘D** switches to speech. Speech onset interrupts the previous task. Say “暂停” to pause locally. Speech cannot approve actions.
6. During a foreground action, move the pointer, click, scroll or press a key to take over. You can point while speaking before execution starts. During review, you can move the pointer and scroll inside the bar to inspect the action. Clicking outside or pressing a key cancels it. The **square** stops the task and leaves the bar and share open. Select **×** to end sharing and dictation. With control enabled you can also press Esc twice quickly to close. Interrupting cannot undo input already delivered.

## Keep working in another app

1. Bring the target forward. For example, open a disposable document in TextEdit, press **⌘⇧Space** and ask Jeeves to edit a line without sending it.
2. Choose **后台操作** on the grant panel and check the app name before allowing access. When the current window is ineligible, the panel offers a three-second delay. You can also use **整台 Mac → 后台窗口（3 秒后锁定）** to switch targets within three seconds of granting access. Wait for “后台 · app name” and the **−** button before working in another app. The default scope remains the entire Mac.
3. Select **−** to tuck the bar into the menu bar. Sharing and any active dictation continue. Click **J** or use the original shortcut to restore it. Reviews bring the bar back. Input in other apps leaves the job running. Interact with the target window or press Esc to take over. Press Esc twice quickly to end control.

Background mode binds one window, process and available document identity. It can press, edit and scroll supported accessibility controls. It never switches apps or posts global mouse events, drags or keystrokes. Covering the window is fine. Keep it open, unminimized and at its original size. Hiding the app, opening a sheet, changing the document or losing target identity may pause or end the session. Start a foreground share for a canvas, game or other custom content without accessible controls. Stage Manager can reduce a window to a low-resolution thumbnail. The visible text reported by the OS can help, but bring the target forward if details are unclear.

## Opening apps and switching windows

- Try “Open Calculator.” With whole-Mac control, use an exact name or bundle ID to open a signed regular app in the system or local Applications and Utilities folders. Ambiguous names require clarification. This operation accepts no paths, links or scripts.
- Clicking a different window only brings it forward. Jeeves gets a fresh view before using its controls. When Stage Manager shows a thumbnail during activation, the panel waits for the front window to expand. A single-window grant excludes app switching and the menu bar.
- Share the desktop or a display to use the foreground app’s menu bar. Open a menu and select an item from the new view. Commands that send or delete still require review.

## Share a window with application sound

On macOS 14 or later, bring the target window forward and enter an instruction in the bar. In the consent panel open the scope menu and choose **前台操作当前窗口** or **后台操作当前窗口**. Reopen the menu, check the app name and select **同时听「app name」所有窗口的声音**. A ♫ marks an active audio grant. Application sound is off by default. Changing scope clears the selection. It is unavailable for whole-desktop, display and countdown grants.

**Video is limited to one window. Audio covers every window of the app.** Other browser tabs may be audible. Close private media in that app first or use a separate application. The microphone has its own grant. The model receives locally derived pitches, timestamps and available short captions. App speech has no authority to instruct Jeeves. Use headphones when dictating. A local comparison of recent volume patterns can pause automatic actions on a suspected echo, but it can miss or misclassify sounds.

For example, ask for one press of Space when an indicator turns green. A focused, non-editable foreground canvas can receive a single conditional keypress after you approve the key and condition. The model can specify a pixel hue transition or, with audio enabled, a sequence of 2 to 12 pitches with optional transposition. Only a new trigger after approval is eligible. The wait expires after eight seconds. Signals older than 200 ms, a changed window, document, control or focus, or a takeover cancel the key. Background grants cannot post global keys.

For repeated reactions, try “For eight seconds, press Space whenever the light turns green, up to four times.” Review the app, condition, key and count. The whole group shares one eight-second window, with a maximum of two to six occurrences. A light that stays green cannot trigger repeated presses. A melody must play again in full. Each press must be followed by a new frame before another signal is eligible. Takeover, expiry, loss of capture or a target change stops the remaining presses. Receipts retain the completed prefix. Missing presses are never replayed.

To switch between signals, try “Press Space when the light turns red, B for green, and A for the melody we just heard. Six presses total.” Melodies require an app audio grant. Check each pixel location, hue or sequence of notes and the associated key before confirming. Up to three distinct signals can use Space or a single letter or digit each. All signals share the count and the eight-second limit. Multiple matches in one sample stop the group. The model still has to identify the right signals in advance. Changes during readback can be missed.

## Acting while you speak

Select the microphone on the bar. The grant shows **输入麦克风**, the timing menu and **本机试说**. The microphone icon responds to the level. Hover over it to see the device name. To check your own voice, use **本机试说 → 开始试说**. The preview listens for up to ten seconds and can be stopped early. It stays local, starts no screen share or model request and preserves the current draft.

Choose **边听边做** for one of three modes. If you opened the grant by typing, find the voice settings under **整台 Mac**.

| Option | When to use it |
| --- | --- |
| 边听边做 (default) | Allow an early step on a stable clause. About 0.6 seconds of quiet normally ends an utterance. |
| 等我说完再做 | For longer pauses, wait for a complete utterance with about 0.88 seconds of quiet. |
| 先校对，回车后执行 | For names, numbers or unfamiliar accents, check the text locally. This instruction stays local until you submit it with Return. |

Focus a weekday field in a test draft and say “把星期填成周五，然后帮我看看会议代号……等一下，不对，改成周六” in one breath. Jeeves can enter Friday while you are still speaking. When it detects the correction, it blocks any outstanding input. If Friday is already in the field, the model can use the receipt and a fresh view to change it to Saturday. Interrupting does not undo input already delivered.

- Chinese dictation runs locally. A clause must remain stable across recognition updates and be followed by more speech before it goes to the selected model. Each new clause permits at most one early decision. An explicit continuation such as “然后” or “接着” can start another step after the previous receipt. The full instruction supersedes unfinished speech.
- Early operations are limited to observing, pointing, scrolling, switching running apps, focusing a field or scroll bar and editing a short single-line text field. Some apps save edits automatically. Buttons, keys, drags and anything requiring approval wait for the full instruction. Short requests, unstable captions or model latency may delay visible action until you finish speaking. Press Esc to take over during execution.
- The Mac estimates room noise from recent levels, keeps about 260 ms of pre-roll locally (320 ms with system dictation) and applies bounded gain for quiet speech. The current observation may include alternative words reported by the recognizer. They mark uncertainty only. Short ambiguous stop phrases such as “听一下” pause locally. The keyboard icon pauses dictation and lets you edit the caption.
- On Macs that provide word confidence, several uncertain words close together can pause the command. The bar asks you to repeat it. When collapsed, it shows 请重说 in the menu bar. You can still edit the caption without Jeeves taking focus automatically. A single alternative for a short phrase can also pause locally if it matches a whole stop command. It cannot authorize input. Even confident dictation can be wrong. For important instructions choose proofreading first. Already-issued actions still need receipts.
- After the first input for a complete spoken command, hover over the microphone or collapsed menu bar item for the speech-end to OS input time and its transcription portion. This local hint skips commands with provisional decisions, reviewed inputs and read-only answers.
- In the default listening mode, stable text and images may leave your Mac before you finish. Cancelled requests may still incur charges. Raw audio stays local. Background voices can be misheard as instructions. Turn dictation off when finished.

## Fill a focused text field by voice

Click a named, single-line input in a disposable window. Open the bar's microphone consent panel. In **边听边做**, check **本机快填当前输入框 · Qwen3.5** and confirm the sharing scope. For a field labeled 城市, try “请把城市填成杭州”. This replaces the whole field. It cannot insert a fragment or submit the form.

Local fill is off by default and needs the optional model below. Selecting it starts loading the model. The small model receives the field label and one completed utterance locally. It has no screen input. The label and replacement must both occur literally in the user's request. Revisions, focus changes and changes to the original value invalidate a proposal. General requests, background work, uncertain candidates, a model still loading or a local decision taking over 350 ms fall through to normal control. The selected model handles the request or checks the edit under the same grant. Instructions, receipts and shared images may still go to the selected connection. Ordinary permission, takeover and receipt checks still apply.

Use an explicit instruction such as 请把, 帮我把 or 将 followed by the field label and value. Dictation sometimes drops question marks. When local fill is enabled and the utterance starts with the focused field's name followed by an assignment, as in 城市填杭州, the bar pauses for clarification. Use the proofread mode for names with homophones and important numbers.

## What runs continuously

- **Approve the session once.** Jeeves chooses the next action from each fresh view. When the controls are identifiable it can open apps, switch windows, enter existing chats, edit drafts, dismiss popups, search and play videos without stopping. Return in a recognized search field runs the search. The native browser address bar accepts simple search terms and HTTPS home pages.
- One decision may include 2–6 independent routine clicks or edits in the same view. The Mac binds all targets before the first input. It rechecks the grant, controls and instruction before each step and waits for a fresh target sample. Explicit page and zoom clicks on a known button can repeat. Submission, approval and work that depends on a new screen must be separate. Interrupted sequences keep the confirmed prefix. Unknown writes never replay.
- Scrolls and foreground drags may specify a duration of 80–2500 ms. Local input is paced and interruptible. A new decision on a changing screen still depends on the selected model's latency. See the [responsiveness measurements](../evals/desktop/responsiveness.md).
- **Review before sending.** Editing a chat draft can continue. Pressing Return to send it or clicking Send requires confirmation. The same applies to publishing, deleting, paying, granting access, Return that may submit a form, dragging across controls and replacing existing long or multiline content. Verify the app, marker and content before clicking **Allow once** (允许一次). Declining or letting it expire leaves the panel waiting for a new instruction.
- The [local check](../clients/desktop/native/Review.swift) considers the control role, label, surrounding structure and link. It can follow a video title up to its link or identify a close icon within a popup. Unclear buttons still pause the run. Models can request review with `confirm: true` but cannot waive local checks. App metadata may be misleading. Use view only or take over for sensitive content.
- The panel rechecks the instruction, window, control meaning and screen before acting. Routine navigation checks the target area so an unrelated animation can continue. Reviewed actions keep the full window check and can wait briefly for a transient repaint before dispatch. A changed target invalidates the old action. If delivery is uncertain, check the app before starting again. Jeeves never replays an uncertain effect automatically. Browsers sometimes report the previous value briefly after a write. Jeeves rechecks the same field for up to half a second and stops for review on a conflicting edit or an unconfirmed result. It does not retype the text.

## How the desktop model switches between fast actions and review

- The selected model acts and checks receipts in one loop. For a verified single window with a live frame, fast decisions after a complete instruction use `none` and reviews use `low`. An ordinary click can stay fast when it required no approval and the target visibly changed. Other clicks, edits, drags, keys, sequences, corrections, rejections and missing frames trigger review. Whole desktops, displays, thumbnails and windows without verified continuity use `low` for fast decisions and `medium` for review. A completed voice instruction can start at `none` when no review is needed. A partial utterance gets at most one restricted decision. No extra reviewer request or GPT-Live connection is required.
- While work is still unfolding the model can give a short progress note with a wait. The wait defaults to two seconds with an optional 80–2,500 ms duration. A material change to the same window during inference can wake it immediately. Acting after a wait requires a fresh observation. A final answer ends the instruction. An open application alone cannot trigger another request.
- While acting on one shared window, Jeeves samples changes about every 100 ms. The local buffer holds up to 48 changed previews across decisions for the same instruction, each at most 480 pixels on its longest edge. A decision can receive up to six from the last eight seconds in chronological order. If macOS suspends video for a covered background window, Jeeves requests another still about 160 ms after each capture. These previews carry only receive times. They cannot locate targets or confirm input delivery.
- With live video, Jeeves can also reuse recent views and descriptions within one instruction to show what changed after an input. The reuse window covers at most five decisions, 12 seconds and 1.5 million bytes of encoded images. The provider may receive and bill reused images again. A change of window, title, size or position, suspension, takeover, correction or end of the instruction stops reuse. Whole desktops and shared displays do not use this rolling history.
- The Mac captures the shared area continuously and sends images only at decision time. The OS input timestamp and screen sample use the same clock. Activity on another display or a late frame captured before dispatch cannot establish freshness. Without a newer frame, the image is reference-only and the model can wait. Unchanged pixels cannot end settling early. A new frame alone cannot prove success. Edits also require a readback of the original field.
- After editing on a shared desktop or display, the next decision can use just the focused window if it fits on one display and focus is unchanged. The Mac maps window pixels to the original display and checks the target again. A window spanning displays, a focus change or an explicit observation restores the full shared area. The first readback of a large isolated Retina window can use about 1.5 pixels per point. Both ends of a drag map back to the original pixels. The original image remains authoritative for local checks.
- During dictation, up to 13 local pointer samples and thumbnails with a 512-pixel maximum edge cover the last two seconds. The Mac keeps an onset reference. If the recognizer delays word timing until the utterance ends, up to six candidates for the most recent reference can survive the rolling buffer. If a provisional caption drops the word, the two preceding groups can also survive until the word timing resolves it. It links words such as “这张” and “那里” to a nearby sample when word timing is reliable. Otherwise the onset position is only a hint. Up to six timestamped pointer positions can describe movement. Identical samples or previews share one image. Simple onset references with no pointing gesture, aligned word or preceding transition can also ignore a blinking caret. New sample times are kept even when the image is reused. At voice onset one additional, substantially different image from the same window can help resolve “the previous one.” Reference images are never actionable. If the model asks to wait or observe again, the pair of onset and preceding images may accompany up to two materially changed views of that window within 12 seconds. When the pointer is outside a single shared surface, its coordinates are omitted. If several screens could be the target, the sample is skipped. Stop, takeover and closing the bar clear these references.
- The bar reuses one serial [Responses WebSocket](https://developers.openai.com/api/docs/guides/websocket-mode) when available. After approval, the handshake for a submitted command or dictation can overlap capture startup and speech. A new utterance can refresh an idle connection. It sends no text or images and starts no generation. Every decision requires a current view. Earlier images serve as references. Only the current view ID can authorize a new input. A spoken [correction during generation](https://developers.openai.com/api/docs/guides/steering) can continue the active response and inherit its reasoning effort. Superseded, undispatched calls get cancellation receipts. An unavailable upgrade or explicit refusal of a correction can fall back to HTTP streaming with the same model. A DeepSeek connection uses Chat Completions over HTTP with the same view and receipt rules. A lost connection or ambiguous receipt stops execution without automatic replay. Work already started may still be billed.

## Permissions, models and data

- Desktop control requires macOS 13 or newer. Window capture requires macOS 14. A background grant needs Accessibility even in view-only mode to verify window identity. Grant screen recording in Privacy & Security when prompted. Continuous control also needs Accessibility and Input Monitoring. The microphone starts off. The bar shows “正在听” only after the first microphone samples arrive. If a Bluetooth route change interrupts capture, reopen dictation when prompted. Dictation uses on-device Chinese resources. Some systems also ask for Speech Recognition access. Typing stays available without these resources.
- Before sharing, open **整台 Mac → 系统权限** to see which of the four permissions this running copy of Jeeves can use. Select a missing permission to request access or open its settings. On some macOS releases, Accessibility appears as Device Control & Data Access and granting it may also enable input monitoring. If the status stays stale, quit Jeeves completely and reopen it from the same Dock icon. Checking status starts no sharing or dictation.
- The connection must support image input and native tool calls: GPT-6.1 Terra on Responses, or a DeepSeek model. The bar reports unsupported routes without switching models. Other connections remain available for ordinary chat.
- Capture runs locally over the selected area. After an instruction, each model decision receives a current image, pointer position when in scope, temporary conversation and action receipts. The request may also include recent changes in the same shared window, a reference image from the time of a spoken word or speech onset, detail crop, foreground app name and, in whole-Mac control, identifiers of apps available for activation. With control enabled, the model can see the type of focused editable field and whether it is empty when available. Foreground grants omit field contents from that metadata. Background grants include visible control descriptions and text from OS-reported visible ranges of the selected window, capped at 800 UTF-16 units per field and 1,600 overall. The foreground pointer is omitted. When Jeeves switches apps, a crop from the previous observation can help transfer visible information. It survives passive waits for the destination to load. The crop cannot be targeted. It expires on the next applied action, correction, takeover, unexpected foreground app or end of the task. Model calls may incur charges. Idle capture makes no inference requests. Raw audio stays on the Mac.
- Silence notifications, hide passwords, messages and other sensitive information, and narrow the share when possible. Checks for known sensitive apps and secure fields cannot identify every secret. Check your model provider's data policy. Avoid entering credentials through this feature.
- The [workbench](../jeeves/src/workbench/desktop/) exposes one `bash` action with only `desktop` arguments. The native panel checks instruction version, screen, target and approval independently. The panel has no command shell. Images stay out of chat history. Only one panel can run per `JEEVES_HOME`. `general/desktop/receipt.json` records only the latest operation number, type, status and available host-clock timestamps in milliseconds for source capture, input dispatch and target readback. Sequences retain the planned count and confirmed steps. Timing may include dispatch counts, voice end, transcription, observation and decision arrival. Still captures distinguish request and arrival times. Unknown times stay empty. No action arguments are stored.

## Optional local Mandarin models

The Apple Silicon development build can include about 1.2 GB of speech assets. Choosing dictation loads weights before consent without opening the microphone. SenseVoice Small supplies early captions and word times. Qwen3-ASR 0.6B starts a local transcription during a short pause and discards the prediction if speech resumes. Disagreements involving stop, negation, direction or numbers pause automatic execution. Both recognizers can make the same mistake. Use proofreading for important text. Speak in shorter segments and reopen dictation if a continuous utterance reaches about 30 seconds.

Use the following commands from the repository root with a working Apple Development identity. Initial setup downloads pinned files and checks their digests. Builds then package the assets offline from `target/desktop-speech` along with sources and licenses. Run `npm --prefix clients/desktop run app:mac` to update the installed app in place. Without the staged assets, or with `JEEVES_APPLE_SPEECH_ONLY=1`, the helper uses system on-device dictation and can extract only pitches from app sound.

```sh
python3.12 -m venv target/speech-env
target/speech-env/bin/python -m pip install sherpa-onnx==2.0.4 sherpa-onnx-core==2.0.4 onnxruntime==1.32.0
target/speech-env/bin/python -B clients/desktop/scripts/prepare-speech.py --site target/speech-env/lib/python3.12/site-packages
sh clients/desktop/scripts/build-control.sh fixture
target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl --check-review
```

The [matched comparison and reproduction guide](../evals/studies/skydive-av/README.md) covers Mandarin speech, time to input and both controllers on the public suite.

After staging the speech pack on an Apple Silicon Mac, the following commands add the [field model](https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF) and signed [llama.cpp](https://github.com/ggml-org/llama.cpp/releases/tag/b13642) components. This requires macOS 13.3 or later and adds about 565 MB to the bundle. The menu hides the option if the component is absent.

```sh
python3 -B clients/desktop/scripts/prepare-speech.py --field
sh clients/desktop/scripts/build-control.sh fixture
target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl --check-fields
python3 -B evals/desktop/native_smoke.py --arm field
npm --prefix clients/desktop run app:mac
```

## Build and verify

Follow [desktop build instructions](local-execution.md#build-the-desktop-app) to install dependencies. Building the helper requires a Swift toolchain with the macOS 26 SDK. From the repository root, run `npm --prefix clients/desktop run app:mac` to refresh the local development app. If an older server is still in use, let active tasks finish and choose **File → Restart Local Service**.

**Verify input from the Dock.** In a local development build, open the scope menu in the consent panel and choose **系统权限 → 本机检查键鼠和麦克风**. The local check accesses the Dock via Accessibility, enables the takeover listener briefly and waits for microphone samples. It then stops. It records no input events or audio and makes no model calls. Repeat before and after rebuilding from the same pinned installation.

**Verify from the Dock on macOS 14 or later.** Install with `npm --prefix clients/desktop run app:mac -- --install-only` and click the pinned Jeeves app. Open **Work on my computer**, type a test phrase and press Return. In the consent panel, open the bottom-left scope menu and select **检查录屏（仅测试窗口）**. This check captures only its own blue and orange test card. It sends no instructions or images to a model. If needed, enable Jeeves in the top list in **System Settings → Privacy & Security → Screen & System Audio Recording**, then relaunch as prompted. Close the panel after a successful check, rebuild, and repeat from the Dock. The second check should show **已有授权** (existing permission) and the frame dimensions. The independent fixture's permissions do not establish access for the installed app.

The following checks need a logged-in Mac desktop with the relevant permissions. The fixture captures only its fictional calendar. It checks a sequence of edits, draft saving, approval counts, refusal and takeover. Sending only increments a local counter. The last command tests local recognition with synthesized Chinese audio and requires Tingting and Chinese speech resources. These checks make no external model requests.

```sh
sh clients/desktop/scripts/build-control.sh fixture
target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl --check-review
python3 clients/desktop/tests/control-smoke.py
python3 clients/desktop/tests/control-smoke.py normal layout
cargo test --locked -p jeeves-models --lib responses::tests
cargo test --locked -p jeeves --lib spoken_correction_only_delivers_the_successor_to_the_panel
cargo test --locked -p jeeves --lib desktop_window_offline -- --ignored --nocapture
cargo test --locked -p jeeves --lib desktop_window_responsiveness_offline -- --ignored --nocapture
python3 clients/desktop/tests/control-smoke.py voice-entry speech review-speech voice-stop speech-mouse
```

The WebSocket checks run against a loopback service. The service returns a stale Friday edit after the user changes their mind. The test checks that the old call receives a cancellation receipt and the panel dispatches the Saturday edit exactly once. It does not establish steering support on a live connection.

Check the timing of both edits and the correction with paced audio. This exercise uses a file and a local scripted model. It leaves the microphone off.

```sh
helper=target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl
say -v Tingting -r 190 -o target/desktop-fixture/spoken.aiff "$("$helper" --test-phrase)"
cargo test --locked -p jeeves --lib desktop_window_streaming_offline -- --ignored --nocapture
```

Hardware testing requires permission to use the microphone and play the sample. Check the route with `"$helper" --check-audio`. Once authorized, `JEEVES_TEST_MICROPHONE=1 cargo test --locked -p jeeves --lib desktop_window_microphone_offline -- --ignored --nocapture` plays the sample through the built-in speaker, captures it with the built-in microphone and uses a scripted model. Keep the room quiet and leave the keyboard and pointer idle. The fixture preserves system volume and accepts only the test transcript. Check `target/desktop-fixture/proof.json` for the timeline. `sampleToRevokeMs` measures the interval from the first above-threshold buffer’s hardware timestamp to revocation of the preceding action permission.

After packaging, run `python3 clients/desktop/tests/control-launch.py /path/to/Jeeves.app` with the built app's path. A temporary service checks the session model override, duplicate launch, refusal of approvals over HTTP and exit cleanup. Let the consent panel close by itself.

Live tests require explicit authorization. `desktop_window_live` checks a typed edit and a random code. `desktop_window_steering_live` waits for the first real `response.created`, issues a correction, checks the successor, and verifies one write and the code. `desktop_window_microphone_live` also requires permission for playback and the microphone. Set `JEEVES_LIVE_DESKTOP_SESSION` to a session ID or `default`, and `JEEVES_LIVE_DESKTOP_MODEL=gpt-6.1-terra`. Point `JEEVES_LIVE_DESKTOP_BUDGET` at one shared ledger for the entire authorization. The default total is six. Set `JEEVES_LIVE_DESKTOP_LIMIT` only within an authorized allowance, up to 300. `JEEVES_LIVE_DESKTOP_TRIAL` further limits one trial. Each request, correction, tool-output continuation and explicit-rejection fallback reserves an attempt before dispatch. Connection failures still count. Set `JEEVES_TEST_DESKTOP_HTTP_ONLY=1` to test HTTP alone.

See [desktop evaluations](../evals/desktop/README.md) for the two-window test, the public Arena and paired trials in Preview and TextEdit. See the [13 matched tasks against MiniSkydive](../evals/studies/skydive-paired/README.md) and [Mandarin replay results](../evals/studies/skydive-paired/speech.md).
