"""Opt-in Mac speaker test. No microphone, recording, network or device changes."""
import argparse
import array
import math
import subprocess
import tempfile
import wave
from pathlib import Path

from dictation import DEFAULT, RATE, render


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--speaker", required=True, action="store_true",
                        help="Play three soft notes and a synthetic test sentence on the built-in speaker")
    args = parser.parse_args()
    if not args.speaker:
        return
    path = DEFAULT.parents[3] / "tones.wav"
    data = []
    for p in (62, 67, 65):
        f = 440 * 2 ** ((p - 69) / 12)
        length = int(0.16 * RATE)
        data.extend(0.26 * min(1, i / 120, (length - i) / 120) * math.sin(i * 2 * math.pi * f / RATE)
                    for i in range(length))
        data.extend([0.] * (RATE // 12))
    with tempfile.TemporaryDirectory() as folder:
        data.extend([0.] * (RATE // 2))
        data.extend(render("请把星期填成周五。", 188, .18, folder, "Tingting"))
    data.extend([0.] * (RATE // 2))
    with path.open("xb") as source:
        try:
            with wave.open(source, "wb") as audio:
                audio.setparams((1, 2, RATE, 0, "NONE", "raw"))
                audio.writeframes(array.array("h", (int(y * 32767) for y in data)))
            source.flush()
            subprocess.run([DEFAULT, "--check-playback"], timeout=30, check=True)
        finally:
            path.unlink()


if __name__ == "__main__":
    main()
