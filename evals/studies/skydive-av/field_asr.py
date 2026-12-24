"""Compare offline decoders on identical single-utterance PCM. No desktop or model service."""
import argparse
import array
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import wave

import field_voice
from mandarin import d


def pcm(folder, voice, text):
    """Match the field fixture's AIFF voice and rate, then crop and pad once."""
    import numpy as np
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        speech = Path(tmp) / "test.aiff"
        decoded = Path(tmp) / "test.wav"
        name = voice if voice == "Tingting" else voice + " (中文（中国大陆）)"
        subprocess.run(["/usr/bin/say", "-v", name, "-r", "188", "-o", speech, text],
                       check=True, timeout=15)
        subprocess.run(["/usr/bin/afconvert", "-f", "WAVE", "-d", "LEI16", speech, decoded],
                       check=True, timeout=15)
        with wave.open(str(decoded), "rb") as wav:
            if wav.getnchannels() != 1 or wav.getsampwidth() != 2:
                raise ValueError("Expected mono 16-bit PCM")
            raw = np.frombuffer(wav.readframes(wav.getnframes()), dtype="<i2")
            src = raw.astype("float32") / 32768
            rate = wav.getframerate()
        active = np.where(abs(src) > .002)[0]
        src = src[max(0, int(active[0] - .26 * rate)):int(active[-1] + .015 * rate)]
        y = np.interp(np.arange(0, len(src), rate / 16000), np.arange(len(src)), src)
        return np.pad(y.astype("float32"), (0, 3840))


def decoder(name, folder):
    import sherpa_onnx as sherpa
    if sherpa.__version__ != "2.0.4":
        raise ValueError("Use the same sherpa-onnx version as the signed fixture")
    root = folder / "Speech"
    if name == "sense":
        return sherpa.OfflineRecognizer.from_sense_voice(
            model=str(root / "sensevoice.onnx"), tokens=str(root / "sensevoice.txt"),
            num_threads=3, language="zh")
    if name == "nano":
        return sherpa.OfflineRecognizer.from_funasr_nano(
            encoder_adaptor=str(folder / "encoder_adaptor.int8.onnx"),
            llm=str(folder / "llm.int8.onnx"), embedding=str(folder / "embedding.int8.onnx"),
            tokenizer=str(folder / "Qwen3-0.6B"), num_threads=5, max_new_tokens=96)
    if name == "big":
        root = folder
    return sherpa.OfflineRecognizer.from_qwen3_asr(
        conv_frontend=str(root / "conv_frontend.onnx"),
        encoder=str(root / "encoder.int8.onnx"), decoder=str(root / "decoder.int8.onnx"),
        tokenizer=str(root / "tokenizer"), num_threads=5, max_new_tokens=96)


def score(samples, readings, cases):
    ids = [(v, i) for v in field_voice.VOICES for i in range(len(cases))]
    if list(samples) != ids or not readings or any(list(values) != ids for values in readings.values()):
        raise ValueError("Incomplete or reordered inputs")

    def stats(values, positive):
        errors, chars, exact = 0, 0, 0
        for (_, i), heard in values.items():
            _, text, target = cases[i]
            if bool(target) != positive:
                continue
            ref = d.normalize(text)
            distance = d.edits(ref, d.normalize(heard))
            errors += distance
            chars += len(ref)
            exact += distance == 0
        return dict(exact=exact, edits=errors, characters=chars, cer=round(100 * errors / chars, 2))

    manifest = hashlib.sha256()
    for signal in samples.values():
        manifest.update(hashlib.sha256(array.array("f", signal)).digest())
    return dict(pcm_sha256=manifest.hexdigest(), utterances=len(ids),
                models={k: dict(direct=stats(v, True), other=stats(v, False)) for k, v in readings.items()})


def compare(args, samples, cases):
    setups = [("sense", args.assets, [""]), ("qwen", args.assets, ["", "lang", "field", "form"])]
    if args.nano:
        setups.append(("nano", args.nano, ["", "form"]))
    if args.large:
        setups.append(("big", args.large, [""]))
    readings = {}
    for name, path, options in setups:
        model = decoder(name, path)
        for option in options:
            values = {}
            for (voice, index), samples16 in samples.items():
                stream = model.create_stream()
                field = cases[index][0]
                if option == "lang":
                    stream.set_option("language", "Chinese")
                if option in ("field", "form"):
                    prefix = "表单,输入框,字段,填写,填入,设为,修改," if option == "form" else ""
                    stream.set_option("hotwords", prefix + field)
                stream.accept_waveform(16000, samples16)
                model.decode_stream(stream)
                values[voice, index] = stream.result.text.replace("<asr_text>", "")
            readings[name + ("-" + option if option else "")] = values
        del model
    return score(samples, readings, cases)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--assets", type=Path, default=Path("target/desktop-speech"))
    parser.add_argument("--large", type=Path)
    parser.add_argument("--nano", type=Path)
    args = parser.parse_args()
    cases = field_voice.commands()
    with tempfile.TemporaryDirectory() as tmp:
        signals = {(v, i): pcm(tmp, v, text) for v in field_voice.VOICES
                   for i, (_, text, _) in enumerate(cases)}
    print(json.dumps(compare(args, signals, cases), indent=2))
