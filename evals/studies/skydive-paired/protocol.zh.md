# 同一模型下的两套实时控制程序

[English](protocol.md) · [桌面对照实验](../../desktop/README.zh.md) · [原生控制条](../../../docs/desktop-control.zh.md)

## 如何理解开源实现和论文

这次比较的是固定到 `fb156f9` 的公开 MiniSkydive 控制程序和 Jeeves 的桌面决策循环。两边都在同一个隔离浏览器接口上工作。论文里的 **453.0** 来自另一套运行配置，不能直接当成 Terra 上的预期分数。

| 环节 | MiniSkydive 源码 | Jeeves 的处理 |
| --- | --- | --- |
| 听和看 | [入口](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L583)把指令交给当次任务。[更新队列](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L769)在推理时继续收变化帧和字幕，相邻相同画面去重，最多保留 24 帧。[抽帧](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L726)向下一次判断传至多 5 帧 | [单窗口采集](../../../clients/desktop/native/WindowMotion.swift)在本机采样。[证据选择](../../../jeeves/src/workbench/desktop/motion.rs)优先保留开口前后画面，再从变化轨迹选代表帧。参考图没有操作权限 |
| 快操作 | [流式执行](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L1264)让原解析器把已完成的命令行交给并发工作队列。等待、完成、执行错误和连续操作次数会影响何时复核 | [模型](../../../jeeves/src/workbench/desktop/model.rs)与[投递](../../../jeeves/src/workbench/desktop/mod.rs)复用原有单一 `bash`。完整工具调用校验后才执行，连续操作会核对回执前缀，模型没有通用 Shell |
| 复核 | [任务循环](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L1597)在复核点等待 [reflector](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/reflector.py#L236)，可回看指定时间段。[配置](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/config.toml#L57)默认每个任务 36 步，连续快操作上限 12 步 | 下一次正常决策同时看新图和上一条回执。单窗口快操作用 `none`，写入、动作未确认或主动复核用 `low`。没有独立的第二个评审请求 |
| 历史和恢复 | [共享历史](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/context/memory.py#L81)供快慢两路追加使用，[按时间回查](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/context/history_store.py#L665)可以从本地任务历史取回细节。[空闲观察](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L795)可响应新的变化 | 将先前看到的画面放回对应动作之前，保留稳定前缀。活动指令内最多缓存 5 次决策，按 12 秒跨度或 150 万编码字节整批轮换。停用、窗口改变或新指令清空。内核恢复记录不存截图。动作结果未知时禁止重放 |

[技术报告](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/MiniSkydive_Technical_Report.pdf)第 9、16、20、24–26 页给出实验条件。论文用 DeepSeek-V4.1-Flash、Silero 和 Qwen3-ASR-1.7B。专用 GUI 测试提示要求快路输出短 JSON，慢路在主操作路径外读共享记录。公开桌面运行时走逐行命令，复核有等待点。仓库提供公开题和桌面程序，未找到可原样调用的论文专用选手。开源工程也有[本机 SenseVoice](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/audio/asr.py#L120)，常规路径无需 GPT-Live。

论文自身的消融实验中，完整方案为 453.0，去掉快路为 394.7，去掉事后复核为 396.8，去掉共享上下文为 267.7，去掉滚动记忆和回查为 280.8。数字来自同一张消融表，不可相加，也不能推算成 Jeeves 的提分。它们提示我们应优先检查跨轮证据是否还在、动作之后拿到的新画面是否有效、控制程序有没有过早结束。

## 选择模型与排查采集故障

只在公开菜单上做了三次定位，任务都是返回 Start 按钮的像素坐标。每个模型单独连接，第二、三张图的摘要相同。三者都点对 3 次。第一次包括建连，Cups 动画起始帧也有差异。取第二、三次的完整文本返回时间均值选 Terra。样本只能支持这次选型，无法给模型的综合能力排序。

| 模型 | 第一次（毫秒） | 第二次（毫秒） | 第三次（毫秒） | 后两次均值（毫秒） |
| --- | ---: | ---: | ---: | ---: |
| GPT-5.6 Luna | 3,056 | 1,806 | 1,395 | 1,600.5 |
| GPT-6 Luna | 3,744 | 1,668 | 1,875 | 1,771.5 |
| GPT-6.1 Terra | 3,769 | 1,504 | 1,532 | 1,518 |

在 Studio 的两轮限时校准中，每边最多 10 次出站，均收到 9 次模型结果。Jeeves 把图像放回对应动作之前后，报告的输入从 27,463 增至 49,586 个 token，缓存从 0 增至 27,346，未缓存从 27,463 降至 22,240。去掉第一轮建连，耗时中位数从 2,138.5 增至 2,255 毫秒。两次生成和动作不同，不能据此说提速了。这项试验后又加了画面去重。

正式对照前一共用了 100 次出站。定位 12 次，限时校准 40 次，另有两次未形成有效对局的启动记录。旧采集器一次给声音源重复挂回调，Cups 的动作后取帧超时，该场没有官方导出，用了 46 次。修正为每个音频输出只挂一个混音回调，并关闭 Cups 的声音采集。另一次在第一条回复前断线，没有任何输入，用了 2 次。两次都保留扣数。正式赛另锁版本，完整计入有官方导出的每一局。

## 固定条件

- 使用[公开关卡](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/skydive-arena/README.md)的英文 Agent 指令，1280 × 800 像素，前台离线 Chromium，时钟持续走。每局独立浏览器上下文。模型自己点 Start。Cups 用 `A1-official-v1` 十轮加权总分，其余用 `live-01`，从 L1 顺序升至 L5，失败也继续。总分取 13 项等权平均。没有封存题。
- 两边由同一 Rust 进程实现发起各自的模型请求，复用同一个账户和 GPT-6.1 Terra 型号。每场使用新连接，优先 Responses WebSocket，握手不可用时允许 HTTP 流式传输。按任务交替先后顺序。两边快慢强度相同，各自选择切换时机。系统指令和动作表达保留各自的设计。
- [采集](../../desktop/viewport.py)按 85 毫秒目标周期取 JPEG。对 96 × 60 的亮度图比较，至少 0.35% 像素变化达到 16 才记为明显变化。屏幕和页面声音在推理期间继续采样。游戏时钟不会为推理、截图或队列停下，实际帧间隔见每场记录。
- [音频](../../desktop/playback.py)只读离线标签页输出的混音，不开物理麦克风，不播放到扬声器。两边共用 Silero VAD 和本机 SenseVoice Small int8 的英文增量识别。最近有语音时提供带时间的字幕，其他时段可给过零频率摘要。过零频率只能粗略描述声音，不等价于旋律或原始音频。Cups 按公开规则只读屏幕。
- [Mini 适配](../../desktop/mini.py)保留上游的任务循环、动作解析、记忆、复核和空闲观察。网络端把原消息翻译到同一 Responses 连接。禁用持久跨局记忆、系统桌面采集、覆盖层和慢路 Bash。局内历史单独存放，退出后清理。任务步数上限取上游默认和共同出站上限中的较大值，避免提前截断一方。
- [Jeeves 适配](../../desktop/player.py)接入正式的 `serve_with`、模型、动作回执和中断路径。[测试专用输入](../../../jeeves/src/workbench/desktop/tests/matched/keys.rs)只支持隔离页内的有限鼠标键盘命令，不能打开应用、使用通用 Shell 或控制其他窗口。两边经过[同一执行器](../../desktop/controls.py)。原生 Mac 面板另测，后台授权不因此获得像素注入能力。
- 设置和下载阶段使用浏览器控件。运行中测试框架只检查开始按钮消失与结果下载按钮出现，选手看不到这些判断。选手不读 DOM、脚本、答案、计时器或评分事件，不注入游戏策略。模型停止或达到上限后，页面自己运行到结束，未操作的关卡照计。结果只读[官方导出](../../desktop/score.py)。
- [对照编排](../../desktop/tournament.py)按题固定预算，包括连接升级、失败及到终点被打断的请求。上限按选手分别为 46、42、62、38、36、40、56、60、58、40、74、42、58，共 1,304 次。仅在无任何成功决策、动作、开局且额度足够时可保留失败记录，再连一次。已经有分数的场次不替换。

## 先离线验证

在 Jeeves 根目录运行。`MINISKYDIVE` 指向可信的本地仓库。`SENSEVOICE` 指向已备好的[本机识别文件](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/tree/2365baeacb507f821a0c8120fcee3d484dba7a07)。示例中的 Python 包和浏览器缺失时需要下载安装。依赖文件锁定本轮 Apple Silicon 环境，Silero 只用 ONNX 资源。运行正式赛期间请保留测试二进制、脚本和上游目录原样。重新编译后应建立新组。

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

## 获得独立授权后实测

最后一条预检只打印计划。正式运行需已配置且有效的模型登录，`APPROVED` 取本轮明确允许的出站总数。每次授权使用一个绝对路径总账，同批试跑和复测共享总账及上限。不要复用历史授权。原始导出可能包含输入动作和页内文本，应保留在受限的本地目录。审计报告只写汇总、数字时序、动作类型和校验值。

~~~sh
"$py" -B evals/desktop/tournament.py "$work/complete" --binary "$work/player" \
  --mini "$mini" --model gpt-6.1-terra --approved "$APPROVED" \
  --ledger "$work/wire.json" --retry-empty --live
"$py" -B "$study/paired_report.py" "$work/complete" --ledger "$work/wire.json" \
  --ceiling "$APPROVED" --json "$work/report.json"
~~~

[复核脚本](paired_report.py)比对构建记录、题面摘要、版本、浏览器、尺寸、识别器、语言、种子、每轮洗牌摘要或关卡标识、每题上限、导出分数和动作回执。它会检查总账中是否重号、缺号或超额。`--partial` 只用于排查。输入、输出和缓存量只加总服务确实返回的部分。中途结束、握手和没有用量回报的请求仍计入出站。实际账单可能不同。

如果在同一授权里明确安排了完整赛之后的单项复测，用另外的目录保留两边的记录。复测对账会核对原场次、出站顺序、题目和相同上限。它允许测试二进制变更，禁止替换原分数或更改上游、输入适配和语音模型。下面的命令只读已有记录，不触发推理。

~~~sh
"$py" -B "$study/paired_report.py" "$work/followup" --followup-of "$work/complete" \
  --ledger "$work/wire.json" --ceiling "$APPROVED" --json "$work/followup-report.json"
~~~
