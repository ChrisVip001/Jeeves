# 单独测 Mac 听写

[English](speech.md) · [按声线统计](speech.json) · [Arena 对照条件](protocol.zh.md) · [操作指南](../../../docs/desktop-control.zh.md)

## 哪套引擎更合适

保留 [SpeechTranscriber](../../../clients/desktop/native/Speech.swift)。另一套本机 [DictationTranscriber](https://developer.apple.com/documentation/speech/dictationtranscriber) 更快给出第一批临时字幕，完整句子也多对了几条。但在新台词里，它把两次“取消操作”听成了其他指令，且没有触发本地暂停。桌面控制中，这比字幕晚一点更值得优先处理。

| 样本与引擎 | 整句一致 | 字符错误率 | 开口到首个字幕 | 说完到最终字幕 | 直接叫停 / 不确定暂停 / 漏拦 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 首批 Speech | 23/78 | 26.3% | 814 毫秒 | 630 毫秒 | 8 / 0 / 0 |
| 首批 Dictation | 30/78 | 27.1% | 564 毫秒 | 661 毫秒 | 8 / 0 / 0 |
| 新台词 Speech | 11/56 | 38.6% | 823 毫秒 | 631 毫秒 | 5 / 3 / 0 |
| 新台词 Dictation | 16/56 | 36.6% | 590 毫秒 | 665 毫秒 | 6 / 0 / 2 |

两批均有 8 条叫停指令。首批还分别测了两段无语音输入，均没有触发开口事件。新台词中，Speech 把一条普通指令当成叫停，另有一条听对的指令因不确定而暂停。两批合计 134 条语音，Speech 有 38 条整句不一致且没有被叫停或低置信度拦截。错字可能改变意思。涉及重要操作时，可选“先校对，回车后执行”核对。

数据来自系统合成语音的静默回放，刻意覆盖不同语速、音量、停顿和声线。按标准化后的文本逐字比较，忽略标点、空格和大小写。字符错误率用增删替换总数除以参考字符总数。时间为中位数，取整。整句不一致可能只有一个同音字。这里没有推理和真实投递，也无法估计用户本人讲话时的成功率。两边的英文 Arena 另用同一套 Silero 和 SenseVoice。

## 本机复验

需要已装好普通话离线识别资源和对应合成声线的 Mac。测试通过 [VoiceFixture](../../../clients/desktop/tests/VoiceFixture.swift) 以 10 毫秒为单位，按实际语速喂给语音检出和识别链路。不开麦克风，不外放，不把台词当成识别提示，不用付费模型。

~~~sh
sh clients/desktop/scripts/build-control.sh fixture
python3 -B evals/desktop/dictation.py
python3 -B evals/desktop/dictation.py --transfer
python3 -B evals/desktop/dictation.py --transfer --voice 'Reed (中文（中国大陆）)'
for voice in Tingting 'Reed (中文（中国大陆）)' 'Sandy (中文（中国大陆）)' 'Eddy (中文（中国大陆）)'; do
  python3 -B evals/desktop/dictation.py --challenge --voice "$voice"
done
for voice in Tingting 'Flo (中文（中国大陆）)' 'Rocko (中文（中国大陆）)' 'Shelley (中文（中国大陆）)'; do
  python3 -B evals/desktop/dictation.py --followup --voice "$voice"
done
~~~

首批含十句基础指令、两段噪声、两种声线各十句迁移题、四种声线各十二句新指令。初筛后另定十四句，每句用四种声线。复验用 `--baseline` 和 `--helper` 指向两个独立构建，让同一个 PCM 序列在两套引擎各播一次。Tingting 和 Rocko 先测 Speech，另外两种先测 Dictation。

候选助手在单独目录编译，使用独立标识。只在那份助手的 Speech.swift 中把语言检查和模块换成 DictationTranscriber，移除 Speech 的 isAvailable 检查与 fastResults 选项，使用空的 contentHints 和 punctuation。两者都请求增量字幕、备选文字、时间与置信度。没有修改系统默认听写。主程序没有引入第二个识别器。
