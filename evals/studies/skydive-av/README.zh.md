# Jeeves 的听写、首个操作和音视频协同

[English](README.md) · [操作指南](../../../docs/desktop-control.zh.md) · [上一轮](../skydive-paired/README.zh.md)

## 同条件主赛和独立复测

**13 项公开阶梯赛平均分为 Jeeves 297.8、MiniSkydive 86.8。** Jeeves 9 胜、2 平、2 负。去掉任一方传输超时的整对成绩后，剩余 9 对的平均分为 327.0 和 97.9。Jeeves 音视频表现领先，但综合均分低于上轮自己的 320.0。两边的响应速度都比上轮慢。[全部成绩和用量](suite.zh.md)包括逐项上限、回执、停止原因与取舍。

| 音视频任务 | 主赛 Jeeves | 主赛 MiniSkydive | 复测 Jeeves | 复测 MiniSkydive |
| --- | ---: | ---: | ---: | ---: |
| That · 按指代选图 | 770 | 248 | 831 | 188 |
| Chorus · 认旋律 | 394 | 0 | 312 | 0 |
| Foley · 实时配音 | 0 | 0 | 22 | 0 |
| **三项平均** | **388.0** | **82.7** | **388.3** | **62.7** |

[主赛](scores.json)和[独立复测](followup.json)的两边构建摘要、每项种子、题面与任务指纹相同。全部局次均保留。两局 That 中的 15 句英文字幕每次都逐句吻合，Jeeves 都做完了 15 次选择，分别选对 12 和 13 次。两局 Chorus 分别命中 6/17 和 5/17，没有误按。11 次末音开始到按键提交均在 61–64 毫秒内，游戏实际判定偏差为 117–142 毫秒。

Foley 复测只命中 3/54。提前设定的五次颜色触发均在 31–44 毫秒内提交，只有一次选对了音效和时机。另两次命中来自直接按键。Duet 的 157 个节拍只命中 1 个。只要目标不断切换，提前决定一次按键就无法解决整段任务。

## 相同任务改用 DeepSeek Flash

获授权的 Terra 额度用完后，**2026-12-24** 用两边同一 `deepseek-flash`（Chat Completions，HTTP/SSE，无预连接）重跑了全部 13 项公开阶梯赛。任务集、题面、85 毫秒采样、1280 × 800、官方种子、思考档位和逐项上限与上面的同条件主赛相同。[审计结果](deepseek-flash.json)保留全部局次：**Jeeves 平均 51.0，MiniSkydive 29.8**（6 胜、4 平、3 负）。

| 项目 | MiniSkydive | Jeeves |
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

Jeeves 13 局里有 11 局以最终答复结束（8 局触及单局上限）、2 局正常完成；MiniSkydive 正常完成 11 局，另有 1 局传输停止、1 局触顶。首个决定中位数 Jeeves 2,798 毫秒、MiniSkydive 2,352 毫秒，后续决定分别 2,906 和 6,629 毫秒。正式对局共 920 次尝试（Jeeves 489、MiniSkydive 431），沿用相同 1,304 次上限；校准 20 次，校准前调试 8 次，本次自设 1,400 次上限内合计用掉 948 次。日志中 9 到 948 的入站编号连续且唯一。本轮为 DeepSeek Chat 补充了图片输入，并在 `none` 档关闭思考；上面的 Terra 结果单列保留，不用本次替换。

## 为什么同一个模型、同一套听写会差这么多

上一轮 B 组落后 195 分。三个项目原始分差相加为 585 分，其中 That 占 577 分，Foley 占 8 分，Chorus 双方都是 0 分。That 中 Jeeves 在测试页开始计时后的 66.969 秒把进度写成最终答复，控制循环结束。前四次选图都正确，之后的 11 条字幕虽然被测量程序记录，却再没有人消费。MiniSkydive 选对了 13 次。按字母和数字归一化后，两边 [15 句字幕逐句相同](previous-audio.json)。语音开始到字幕可用的中位数分别为 1,584 和 1,594 毫秒。这个差距主要发生在听写之后。[上一轮主结果与独立复测](../skydive-paired/README.zh.md)还显示，旧版单独重跑 That 也能得 711 分。不能把单次回升全部归给代码。

[MiniSkydive](https://github.com/MiG-NJU/MiniSkydive/blob/fb156f9b5de4496dca87da8ec197e66aebf77530/src/skydive_agent/agent/runtime.py#L726-L795)会保留多帧和声音事件，在新证据出现后继续决策。Jeeves 现在把声音开始时间与当时和此前的画面一起传给模型，指令还在进行时可以在等待动作里附进度。明确的最终回答仍会结束控制，用户接管仍会使旧指令失效。

Chorus 是听旋律，Foley 是看画面在合适时点配音。只把声音变成文字会丢掉音高，等网络回答又容易错过一秒以内的按键窗口。Jeeves 在本机提取音符和颜色变化。模型可提前提出一次条件按键。Mac 需要用户核对并确认，限定前台非编辑区域，最多等 8 秒。测试浏览器只操作隔离页面，不弹 Mac 确认框。这个机制只解决已指定信号后的反应速度，找准信号、位置、旋律和按键仍由模型负责。

### 借鉴的做法

- [OpenSkydive](https://github.com/nafisfaysal/OpenSkydive/blob/cbc92f4fd0fa374b2f54f3bee4c431bd94816120/Sources/OpenSkydive/LivePreparation.swift#L65-L110)在字幕稳定后提前准备，等待终稿吻合。Jeeves 把本机句末识别放到静音等待期，继续说话会作废上一次猜测。
- [Freefall](https://github.com/walidboulanouar/freefall/blob/c7435af74fcb071677eed4f248e99be0df3bfd54/src/freefall/capture/ring.py#L114-L163)分开处理采集时刻和到达时刻。Jeeves 让字幕指向声音开始的画面，音符以实际播放为准。延迟到达的信号不能回头触发输入。
- [DeskDive](https://github.com/lymvista/DeskDive/blob/c1702349ab7a44d4620791fa909a64d99befdc9c/src/control/owner/authority.rs#L85-L156)以控制权的代次隔离旧动作。Jeeves 在麦克风接管、画面更新、文字定稿和实际输入前检查同一个指令版本。

## 从说完话到第一次输入

用同一份合成普通话和六个隔离日历窗口做了两组交错对照。每次只把「星期」从「周四」改成「周五」，回读核对同一份文档、只改一次、没有发送。旧版与每个新版各跑六次。表格取各列中位数，分段中位数不一定能加成总中位数。取系统提交时刻为终点，后续复核耗时另计。

| 版本及配对 | 听写 | 观察 | 首个决定 | 投递 | 说完至输入 | 出站尝试 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 第一组旧版 | 807 ms | 44 ms | 2,861 ms | 24 ms | 3,698 ms | 18 |
| [第一组新版，仅 Terra 决策](latency.json) | 640 ms | 48 ms | 3,367 ms | 22 ms | 4,067 ms | 18 |
| 第二组旧版 | 798 ms | 48 ms | 2,622 ms | 26 ms | 3,466 ms | 18 |
| [第二组新版，启用快填](field.json) | 633 ms | 52 ms | 107 ms | 19 ms | 805 ms | 12 |

第一组只靠听写和缩短动作格式，六对里两次更快。第二组用本机 Qwen3.5 0.8B 提议一个文字值，沿用单个 `bash` 动作和原有回执，再让 Terra 看结果。六对均更快，范围 791–943 毫秒。两边各六次全部成功。第二组远程输入从 19,902 降到 9,780 个 token，输出从 322 降到 76 个。这不包括本机推理成本。只测了一句话，结论限于该操作。

在独立的 40 条文字测试中，20 条直接要求填表的指令有 17 条给出准确候选，其余 3 条保留给正常处理。20 条不该快填的请求没有错误放行。此项不包含语音识别、真实写入或网络。开发时发现小模型单独看句子会把假设当命令，现要求字段、可替换范围和原文片段同时吻合。第一次加载和预热曾用 7.85 秒，后两次分别为 0.67 秒和 0.85 秒。未就绪时不会等它。用户需主动勾选[本机快填](../../../docs/desktop-control.zh.md#用语音快速填一个输入框)，其他请求仍可能需要数秒。

## 开场为什么要看好几遍才点

主赛里 Jeeves 的页面就绪到首次输入中位数为 6.73 秒，MiniSkydive 为 2.36 秒。在控制器收到动作前就花掉的时间占了大头。为分清网络等待和协议拒绝，另做了[首轮诊断](opening.json)。每个版本用全部 13 个公开菜单，每个菜单只允许一次建连和一次决策。成功须有点击回执且控制器停止后页面已退出开始菜单。失败全计入分母。表中最后一列只含成功样本。

| 浏览器测试接口 | 第一轮就启动 | 首次决策中位数 | 就绪到输入中位数 |
| --- | ---: | ---: | ---: |
| 将画面编号和坐标放在同一数组 | 2/13 | 2,780 ms | 2,125 ms（2 项） |
| 单独的画面编号和动作列表 | 7/13 | 2,755 ms | 2,937 ms（7 项） |
| 再支持末步只等新画面 | 13/13 | 2,627 ms | 2,692 ms（13 项） |

前两种交错测试。第一种有 9 次把字符串编号写成整数，另 2 次给了其他字符串，宿主都没有执行。第二种余下 6 次都有点击和一个带数值的后续步骤，结构校验未通过。日志只保留参数类型，无法还原具体内容。第三种是后做的单独验证，12 次最后一步为等待，1 次为观察。现在末步等待只决定何时取回读画面，不多计一次输入。过期编号、超限和夹在两次写入之间的等待仍会让整组失效。没有放宽生产环境对窗口和权限的检查。

本轮沿用已测的完整对照。开场诊断不参与计分，无法从中推算重跑整场的分数。Mac 使用不同的动作字段，不能把开场数字当作语音延迟。

## 复核失败局和总用量

[传输故障复测](transport.json)中，Cups 为 105 比 45，Courier 为 691 比 447，Festival 为 498 比 20。三对都没有传输故障。Courier 的 Jeeves 和 Festival 的双方都触及单局上限。Robot 整对的上限为 116 次，当时余额只剩 97 次，保留主赛双方 0 分。主赛、音视频复测、故障复测均使用相同的控制器构建，未拿高分重算主赛。

共 1,481 次出站尝试，上限 1,500 次。主赛 829 次，音视频复测 207 次，故障复测 281 次，开场诊断 78 次，两组 Mac 首响对照 66 次，预试 20 次。所有阶段共用一份计数器，核验了从 1 到 1,481 的连续唯一编号。

## 听到信号和选对按键是两个问题

[离线浏览器测试](reaction.json)先指定要等的信号，再让测试页记录实际收到按键的时间。12 次旋律和 12 次颜色变化全部收到。末音到按键中位数为 63.5 毫秒，P90 为 78.9 毫秒。颜色变化到按键中位数为 84.7 毫秒，P90 为 87.3 毫秒。这个计时不含识别任务、选择目标和请求模型的时间。

[旋律回放](rhythm.json)用固定随机种子合成了 32 组短曲，各有 8 种条件。独奏时严格匹配命中 32/32。在两拍之间加入低音后，检测器每次都听到了全部主音，严格匹配却降到 0/32。改为容许低音插拍可找回 32/32，也可在主赛 Chorus 保留的末段再匹配一次。这只是赛后分析。若插音本身属于另一段旋律，同一波形会被宽松规则全部误认。另取 32 段随机位置、随机音高的插音，宽松规则误报 14 次。改音程、丢主音和无关旋律均为 0 次。实际按键保留严格匹配。

## Mac 隔离接收端的连续信号

[Mac 接收端日志](mac-cues.json)用已签名 AppKit 测试应用驱动合成画面变化与播放。单次颜色信号在采样后 27–33 毫秒送达。把颜色变化间隔设为 100、140、180、220、280 毫秒时，各四批都按时送达 24/24 次按键；100 毫秒组从采样到收键中位数为 46.5 毫秒（最大 71 毫秒）。混合序列里红灯按空格、绿灯按 B、旋律按 A 均按序到达。每 200 毫秒重复一次、共六次的按键全部到达（首次间隔 118 毫秒，之后 28–47 毫秒）。灯保持常亮或窗口标题变化后停止剩余按键；同一次采样同时命中颜色和旋律时不发送按键。这些数字只覆盖本机接收端和输入闸门。

## 普通话听写与本机字段候选

[七声线探针](field-voice-probe.json)用本机已安装的普通话声线重放 40 条文字字段请求。140 条直接指令中，47 句整句听对，23 句通过听写复核，13 句给出正确的本机快填候选。140 条反例中有 4 条给出了候选，全部来自同一句丢失问号的话。该探针只输出或提议文字，没有写入任何文档。句末到最终本机字幕的中位数为 642.5 毫秒。

[解码器对比](field-asr.json)将 280 条音频（七声线 × 40 条指令）各生成一次后离线解码。默认 Qwen3-ASR 的整句听对数是 SenseVoice 的两倍（140 条直接指令中 50 对 25），直接指令字错率略低（31.79% 对 32.59%）。只把字段名作为热词时，直接指令字错率降到 27.68%；把整串表单热词加进去后，虽然整句听对升到 62 条，字错率反而升到 35.36%。只有字段名热词也同时降低了反例字错率；整串公式没有改变“多听对几句但引入更多错字”的结论。生产仍使用不加任何热词的默认 Qwen3-ASR 解码器。本轮未提供更大的 Qwen3-ASR 与 Fun-ASR Nano 模型。

## 在看新比赛成绩之前确定的规则

- 主结果用 13 项公开英文阶梯赛的官方导出总分，逐项等权平均。每项每边只计一局，交替先后顺序。同局的画面会随双方的操作而分叉，不能要求每个像素和播放时刻都相同。
- 复测独立列出，不替换任何主结果。主赛结束后，按 That、Chorus、Foley 的顺序，余额能覆盖整对上限才开始一对。某项额度不足时可以跑后面较短的项目。即使其中一边成绩更差，也保留原始结果。
- 在第一场 Cups 出现连接超时、首对还没有成绩时，追加一条故障复核规则。完成上述复测后仍有额度时，按主赛顺序选取因传输故障退出且未复测的项目。只有整对上限都能覆盖时才重跑，仍然单列。
- 两边都用 GPT-6.1 Terra、Silero 和 SenseVoice Small int8 英文，目标截图间隔 85 毫秒，1280 × 800，官方种子。都在授权后与页面准备并行建连。握手、失败和未完成请求一起计数。只有尚无决策、未点开始、无输入且只观察一次的连接故障能重试一次。
- 比赛使用各自的控制循环和统一的浏览器接口。只允许画面、公开指令、播放时钟上的本地识别结果和输入回执。运行中不读取题库、网页内部状态或评分数据，禁止封存题。主赛分数只衡量这套接口下的表现。
- 普通话测试和比赛分开。Mac 用 Qwen3-ASR 句末识别和 SenseVoice 短字幕。离线回放、真实模型操作、已经设好触发条件的本地响应各自计时，不能互相替代。

## 复现

主赛从 `0749c65ad685dc3377ae357412bfce12e70201be` 加当时改动构建。本机原始结果根目录下的 `source/tournament` 保留改动文件和清单。先在独立目录检出基线，按清单覆盖源文件。三次开场测试分别保存在 `source/first-positional`、`source/first-named` 和 `source/first-settle`。浏览器适配器、音符提取代码和构建标识均可逐项核对。后续界面、语音和多次条件按键的验证单列。直接编译当前工作区会得到更新后的程序。

先用[上一轮的离线准备方法](../skydive-paired/protocol.zh.md#先离线验证)创建环境、固定上游源码并编译当前测试程序。按[桌面操作指南](../../../docs/desktop-control.zh.md)准备本机听写包。可选的七声线快填复测需要快填包，需在 Mac 上安装这些普通话声音。它只把本机识别的结果传给本机提议器，不操作窗口。旧程序与旧测试应用来自 `0749c65ad685dc3377ae357412bfce12e70201be`。保留两套二进制和同一份语料。另装 NumPy、PyArrow 和 SoundFile 读取[公开普通话样本](https://huggingface.co/datasets/knoveleng/aishell1-mandarin/tree/c6dde006238091dc7c81cf5888208140bba33cba/data)，依次使用 test 数据的前两个分片，各取 64 条等距样本。校验摘要后才解码。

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

以上最后两行命令只列出计划。在独立授权的范围内实测才可加 `--live`。两个程序须使用同一份独立总账的绝对路径 `--ledger`。首响测试还需给出 `--before`、`--old-app`、`--after` 和总账绝对上限 `--limit`（首响程序上限为 300）。第二组在新目录 `$work/field` 添加 `--field`，需要已装好快填模型的测试应用。比赛使用 `--approved` 指定本轮总额度，另加 `--retry-empty`。复测放在单独目录，使用 `--only` 指定项目。保留完整日志，用以下命令核验。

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

接收端与解码器检查同样离线：

~~~sh
JEEVES_TEST_CUE_LOAD=1 "$helper" --check-cues > "$work/cues.log"
"$py" -B "$study/mac_cues.py" "$work/cues.log" --out "$work/mac-cues.json"
"$py" -B "$study/field_asr.py" --assets target/desktop-speech > "$work/field-asr.json"
~~~
