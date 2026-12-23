# Mac dictation in isolation

[简体中文](speech.zh.md) · [Results by voice](speech.json) · [Arena protocol](protocol.md) · [Desktop guide](../../../docs/desktop-control.md)

## Choosing the recognizer

Keep [SpeechTranscriber](../../../clients/desktop/native/Speech.swift). The alternative on-device [DictationTranscriber](https://developer.apple.com/documentation/speech/dictationtranscriber) produced earlier provisional captions and more exact sentences. In the follow-up it transcribed two cancellation requests as different instructions that did not trigger a local pause. Catching these errors matters more for desktop control than getting earlier captions.

| Set and engine | Exact | Character error | Onset to caption | End to final | Direct stops / uncertain holds / missed stops |
| --- | ---: | ---: | ---: | ---: | ---: |
| Initial Speech | 23/78 | 26.3% | 814 ms | 630 ms | 8 / 0 / 0 |
| Initial Dictation | 30/78 | 27.1% | 564 ms | 661 ms | 8 / 0 / 0 |
| Follow-up Speech | 11/56 | 38.6% | 823 ms | 631 ms | 5 / 3 / 0 |
| Follow-up Dictation | 16/56 | 36.6% | 590 ms | 665 ms | 6 / 0 / 2 |

Each set had eight stop commands. Neither engine triggered speech onset on the two noise controls in the first set. In the follow-up Speech interpreted one ordinary instruction as a stop and withheld one correct sentence as uncertain. Across 134 utterances, 38 inexact Speech transcripts passed both local checks. A changed word can change the intent. For sensitive actions, **先校对，回车后执行** allows correction before submission.

These are silent, synthetic Mandarin replays varying rate, volume, pauses and voice. Exact match ignores case, spaces and punctuation. Character error is total edit distance divided by total normalized reference length. Times are rounded medians. One homophone can fail exact match. These tests involve no model decisions or real actions and cannot predict an individual speaker’s accuracy. The English Arena uses the same Silero and SenseVoice stack for both players.

## Local reproduction

Use a Mac with the Mandarin recognizers and the corresponding voices installed. [VoiceFixture](../../../clients/desktop/tests/VoiceFixture.swift) feeds the voice detector and recognizer paced 10 ms blocks. No microphone, speaker output, transcription hints or paid model is involved.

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

The first set contains ten standard phrases, two noise clips, ten transfer phrases in two voices and twelve challenge phrases in four voices. The follow-up adds fourteen new phrases in four voices. Point `--baseline` and `--helper` at the two independent builds to reuse the same PCM samples. Speech ran first for Tingting and Rocko. Dictation ran first for the other two voices.

The alternate build used a separate directory and identifier. Its Speech.swift substituted DictationTranscriber for locale checks and module creation, removed the Speech isAvailable check and fastResults option, and used empty contentHints with punctuation enabled. Both requested volatile results, alternatives, timing and confidence. System dictation settings stayed unchanged. Only the original engine runs in the product.
