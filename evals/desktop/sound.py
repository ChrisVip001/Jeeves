"""Observe audible page output only. No network, files, microphone or source cues."""
import collections
import json
import os
import select
import subprocess
from pathlib import Path


# Tap only the node connected to the destination. The original graph, gain,
# clock and playback speed are untouched. The monitor's output stays silent.
MIX = """
(() => {
  const original = AudioNode.prototype.connect;
  const seen = new WeakSet();
  // Mix into one silent observer per output. A separate processor per
  // short-lived sound keeps posting silence long after a voice has stopped.
  const meters = new WeakMap();
  AudioNode.prototype.connect = function(dest, ...args) {
    const value = original.call(this, dest, ...args);
    if (dest !== this.context.destination || seen.has(this)) return value;
    seen.add(this);
    let meter = meters.get(dest);
    if (meter) {
      original.call(this, meter);
      return value;
    }
    meter = this.context.createScriptProcessor(1024, 1, 1);
    meters.set(dest, meter);
    original.call(this, meter);
    original.call(meter, dest);
    meter.onaudioprocess = event => {
      const samples = event.inputBuffer.getChannelData(0);
      const rate = event.inputBuffer.sampleRate;
      let power = 0, changes = 0;
      for (let i = 0; i < samples.length; i++) {
        power += samples[i] ** 2;
        if (i && samples[i-1] <= 0 && samples[i] > 0) changes++;
      }
      const data = btoa(String.fromCharCode(...new Uint8Array(
        samples.buffer, samples.byteOffset, samples.byteLength)));
      // The input ends one buffer before the processor's output. Convert
      // that audio sample to the same performance clock used for the tab.
      const stamp = meter.context.getOutputTimestamp();
      const end = event.playbackTime - samples.length / rate;
      const playedAt = stamp.performanceTime > 0 ?
        stamp.performanceTime + 1000 * (end - stamp.contextTime) : performance.now();
      window.playbackBlock({data, rate, playedAt, rms: Math.sqrt(power / samples.length),
        crossingHz: Math.round(changes * rate / samples.length)});
    };
    return value;
  };
})();
"""


class Sound:
    def __init__(self, page, clock):
        self.clock = clock
        self.blocks = self.voiced = 0
        self.onsets = []
        self.starts = {}
        self.tones = collections.deque(maxlen=60)
        self.captions = {}
        self.last = -1000
        helper = Path(__file__).resolve().parents[2] / (
            "target/desktop-fixture/JeevesControl.app/Contents/MacOS/JeevesControl")
        self.child = subprocess.Popen([helper, "--listen-pcm"], bufsize=0,
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        if not self.readable(12) or not json.loads(self.child.stdout.readline())["ready"]:
            self.close()
            raise RuntimeError("No on-device Chinese recognition")
        page.expose_function("playbackBlock", self.mix)
        page.add_init_script(script=MIX)

    def readable(self, seconds=0):
        return bool(select.select([self.child.stdout], [], [], seconds)[0])

    def mix(self, block):
        now = self.clock()
        self.blocks += 1
        if block["rms"] > 0.01265:
            self.voiced += 1
            self.last = now
            # Coarse pitch proxy, deliberately not a classifier or note decoder.
            self.tones.append([now, block["crossingHz"]])
        raw = (json.dumps({"rate": block["rate"], "data": block["data"], "end_ms": now}) + "\n").encode()
        while raw:
            raw = raw[os.write(self.child.stdin.fileno(), raw):]
        self.drain()

    def drain(self):
        while self.readable():
            line = self.child.stdout.readline()
            if not line:
                raise RuntimeError("The offline recognizer stopped")
            msg = json.loads(line)
            if "onset_ms" in msg:
                self.starts[msg["id"]] = msg["onset_ms"]
                self.onsets.append(msg["onset_ms"])
                continue
            onset = self.starts.get(msg["id"])
            self.captions[msg["id"]] = {
                "onset_ms": onset, "text": msg["text"][-350:], "final": msg["final"]
            }

    def info(self):
        self.drain()
        if self.captions:
            return {"page_audio_zh": list(self.captions.values())[-3:]}
        recent = [item for item in self.tones if self.clock() - item[0] < 5000]
        if not recent:
            return {}
        return {"sound_ms_approx_crossings_hz": recent[::2]}

    def close(self):
        self.child.stdin.close()
        try:
            self.child.wait(timeout=2)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait()
        self.child.stdout.close()
