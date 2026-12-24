"""Use the exact same local DSP as the signed helper. No raw audio is retained."""
from collections import deque
import ctypes as c
from functools import cache
from pathlib import Path
import subprocess
import tempfile

import numpy as np

HEADER = Path(__file__).resolve().parents[2] / "clients/desktop/native/Tones.h"


@cache
def library():
    # Only repository code goes to the compiler, before the tab is opened.
    # The temporary object is unlinked once loaded by this process.
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "tones.so"
        subprocess.run(["cc", "-O3", "-shared", "-fPIC", "-x", "c",
                        "-include", str(HEADER), "-", "-o", str(path), "-lm"],
                       input=b"""
            int bytes(void) { return sizeof(JVTones); }
            int feed(JVTones *s, const float *p, int n) { return JVFeed(s, p, n); }
            int match(int32_t *w, int32_t *h, int n, int t) { return JVMatch(w, h, n, t); }
            int color(int r, int g, int b, int h) { return JVColor(r, g, b, h); }
        """, check=True)
        dll = c.CDLL(str(path))
        dll.feed.argtypes = (c.c_void_p, c.c_void_p, c.c_int)
        dll.match.argtypes = (c.POINTER(c.c_int32), c.POINTER(c.c_int32), c.c_int, c.c_int)
        dll.color.argtypes = (c.c_int,) * 4
        return dll


class Tones:
    def __init__(self):
        self.lib = library()
        self.state = c.create_string_buffer(self.lib.bytes())
        self.notes = deque(maxlen=64)
        self.last = None

    def feed(self, samples, end):
        pcm = np.ascontiguousarray(samples, dtype=np.float32)
        if not pcm.size or (self.last is not None and end <= self.last):
            return
        if self.last is not None and abs(end - len(pcm) / 16 - self.last) > 65:
            c.memset(self.state, 0, len(self.state))
            # Mirror the Mac stream. A missing block might have contained
            # another note, so no motif may straddle the gap.
            self.notes.clear()
        self.last = end
        for i in range(0, len(pcm), 320):
            chunk = pcm[i:i + 320]
            note = self.lib.feed(self.state, chunk.ctypes.data, len(chunk))
            if note:
                at = round(end - (len(pcm) - i - len(chunk)) / 16 - 60)
                self.notes.append([max(0, at), note])

    def matches(self, want, transpose):
        if not 2 <= len(want) <= min(12, len(self.notes)):
            return False
        recent = list(self.notes)[-len(want):]
        if any(b[0] - a[0] > 2000 for a, b in zip(recent, recent[1:])):
            return False
        heard = [pitch for _, pitch in recent]
        vector = c.c_int32 * len(want)
        return bool(self.lib.match(vector(*want), vector(*heard), len(want), transpose))
