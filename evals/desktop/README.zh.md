# Jeeves 桌面对照实验

[English](README.md) · [操作电脑](../../docs/desktop-control.zh.md) · [完整题组](results.zh.md) · [语音、后台和连续操作](responsiveness.zh.md) · [与 MiniSkydive 的同模型对照](../studies/skydive-paired/README.zh.md) · [语音和音视频复测](../studies/skydive-av/README.zh.md)

本页记录早期的 Jeeves 内部固定组和快慢组。与 MiniSkydive 的 13 项英文阶梯赛使用另一套入口、任务设置和额度。下表是内部实验当时的配置，当前单窗口快慢强度见[操作指南](../../docs/desktop-control.zh.md)。

对照实验复用真实的桌面会话、Terra 连接、单一 `bash` 动作和回执处理。模型只看任务说明与获准的图文输入。两个实验组共用同一个测试二进制，分组开关仅在测试构建中启用。

| 条件 | 固定组 fixed | 快慢组 adaptive |
| --- | --- | --- |
| 模型 | GPT-6.1 Terra | GPT-6.1 Terra |
| 推理 | 每轮 medium | 普通键入和导航 low，完整语音首次动作可用 none，需要核对时 medium |
| 传输 | HTTP/SSE | 优先 WebSocket，记录实际回退 |
| Arena | 当前画面、声音特征和本机字幕 | 相同输入，有需要时另附语音对应的参考图 |
| Mac | 当前窗口全图 | 编辑后可缩小复核图，原图在本机核验 |

这是同一代码中的受控对照。它比较整套设置，无法单独证明传输、推理强度或缩图各自的因果效果。两个组都保留当前安全校验和可用的按键。

## 先离线检查

需要 Mac 图形会话、录屏与辅助功能等权限、中文离线听写。使用独立 Python 环境，验证过的版本为 Python 3.12、Playwright 1.65.0 和 Pillow 13.0.0，另需对应的 Chromium。将 `ARENA` 指向受信任的 [MiniSkydive](https://github.com/MiG-NJU/MiniSkydive/tree/5e8403d8baa7a8c7903e6c8ad14bc6c68f046970/skydive-arena) 目录。只运行公开关卡。先按上游说明执行 `build.py` 与 `check.py` 验证资源和页面导航。

```sh
sh clients/desktop/scripts/build-control.sh fixture
helper=target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl
"$helper" --check-review
"$helper" --check-streams
python3 -B -m unittest discover -s evals/desktop
python3 -B evals/desktop/native_smoke.py
python3 -B evals/desktop/arena.py --guides "$ARENA"
```

双窗口检查用两条真实 ScreenCaptureKit 流和模拟的显示器编号。六条回放固定为 50 毫秒轮询以比较资格判断，产品按自己的时钟等待。撤销计时将事件注入真实回调，不含声卡、键鼠设备或识别开销。原生检查会在键鼠空闲时打开独立的预览和文本编辑实例，以及测试日历。测试文字只写到临时文件和测试控件。无需麦克风。独立的麦克风测试见[操作电脑](../../docs/desktop-control.zh.md)。

预览和文本编辑还必须回报 `testDocumentClosed: true`。测试助手核对独立进程只剩原来的临时文档，等应用正常退出后再删除临时目录。若出现其他文档或保存提示，无法确认退出的测试会失败，保留现场供核对。

## 复测语音和后台

在上面的测试构建中依次运行。原生测试会启动临时窗口。听写脚本用系统合成声音和固定噪声，按真实速度输入，既不播放也不开麦。给听写命令加 `--baseline /绝对路径/旧测试助手` 可以把同一份音频依次交给两个版本。请保留支持 `--listen-pcm` 的独立旧测试包。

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

获得麦克风和播放授权后才可另跑 `JEEVES_TEST_MICROPHONE=1 "$helper" --check-room` 和 `JEEVES_TEST_MICROPHONE=1 "$helper" --check-acoustic`。前者只统计环境音，后者从内置扬声器播放一条虚构指令，核对内置麦克风采样、打断和本机听写。两者都不保存录音或调用 Terra。

## 获得明确授权后才跑在线对照

`RUN` 是本次授权独有的绝对路径，先建好父目录。同一授权内的试跑、改口和补测必须沿用同一总计数文件。`APPROVED` 是用户批准的总出站次数。先编译，将首行输出的测试可执行文件复制到固定路径并设置 `BIN`。以下compare 命令默认只列出规模。在获得授权、有足够余额并且允许指定内容出站后，给相应命令追加 `--live`。可以用 `--only stop that` 等选择一部分。请勿在测试期间改动二进制或脚本。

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

响应对照的 `voice-{0..5}-{quick,cold,warm}`、`form-{0,1}-{low,none}`、`background-{0..5}` 可以按名称选择。前两种每场至多 3 次出站。后台偶数场改文本编辑，至多 3 次，奇数场读预览，至多 2 次。响应组每次连接升级也扣一次。其他组可用 `--count-handshake` 采用同一口径，组内上限保持不变。不同构建另开结果目录，同一授权继续用原总账。汇总中的 `upgrades` 是计入总账的升级尝试，`model_requests` 是推理请求数。

- Arena 在全新、离线的 Chromium 上，用中文、AI 玩家、官方公开题组和第一级。三仙归洞跑单级 5 轮，其余为单局，保留默认版本和机械臂控制方式。脚本通过界面设置任务、获取官方说明、识别最终结算并下载 JSON。开始、游戏中的操作和提交由模型决定。时钟照常前进，没有读取页面内部状态、标准答案或事件日志来做决定。
- 屏幕和鼠标来自隔离浏览器。页面最终音轨在内存里送入同一个 Mac 听写模块。无字幕时可以传粗略的过零频率。音频只当作页面数据，不授权操作。测试适配器直接向这一网页投递按键和鼠标事件，不能代替原生输入权限及审批检查。模型不会收到原始音频。
- Mac 有四个预览读取任务、三个文本编辑任务、三个测试日历任务，每题三次。每对使用相同种子，交替先后顺序。预览任务按答案精确匹配。写入要独立核对进程、窗口、字段、唯一写入回执和画面代号。仅允许预定临时字段值。测试中接管会中断该场，不会自行重放。
- 结果写入每场独立目录。保留 `spec.json`、只含统计的模型日志、`trial.json` 和能下载的 `official.json`。模型请求体和录音不落盘。共享总账每次发送前扣一次，含未回报用量的请求。汇总会检查两组的题目、种子、提示文本摘要和程序摘要。缺失用量单列，已知令牌仅为下界。超过单场上限后仅等自动结算，未出分留空。三仙归洞按原始分和命中数单列。

## 复测与计量

Mac 每个读题最多一次请求，改写最多两次。只有真的发出去的图片计入传输量。若第二步才写对、没有剩余请求让模型答复，字段正确仍会记录，整题判失败。每场开始前等待键鼠空闲。

对照首轮可加 `--onset-only`，只附开口附近的参考图。默认还会寻找此前两秒内有显著差异的画面。两种模式的结果分目录汇总。

`first_decision_ms` 和 `followup_ms` 分别统计首轮和后续已完成决策。`first_ms` 记录首次动作投递。`source_age_ms` 与 `post_input_ms` 分别记录投递时依据画面的年龄和投递后新帧的等待时间。金额按 [Terra 公开标准价](https://developers.openai.com/api/docs/models/gpt-6.1-terra)折算，输入、缓存输入、输出每百万令牌分别为 1、0.05、5 美元。未计算缓存写入、缺失用量和账户优惠。`usd_per_pass` 将全组已知费用折算值除以成功数，成功数为零时留空。实际扣费以账户账单为准。
