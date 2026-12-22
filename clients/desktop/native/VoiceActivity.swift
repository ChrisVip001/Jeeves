import AVFoundation

// All durations use PCM time. Bluetooth, the built-in microphone and file
// replay need not use the same number of frames per callback.
struct VoiceActivity {
    struct Block {
        let duration: Double
        let power: Float
        let peak: Float
        let impulse: Bool
        let broadband: Bool
        var rms: Float { sqrt(power) }

        init?(_ buffer: AVAudioPCMBuffer) {
            let n = Int(buffer.frameLength)
            guard let data = buffer.floatChannelData?[0], n > 0, buffer.format.sampleRate > 0
            else { return nil }
            duration = Double(n) / buffer.format.sampleRate
            var squares: Float = 0
            var maximum: Float = 0
            var early: Float = 0
            var crossings = 0
            for i in 0..<n {
                let x = data[i]
                squares += x * x
                maximum = max(maximum, abs(x))
                if i == n / 2 { early = squares }
                if i > 0 && (x < 0) != (data[i - 1] < 0) { crossings += 1 }
            }
            guard squares.isFinite else { return nil }
            power = squares / Float(n)
            peak = maximum
            impulse = min(early, squares - early) < squares * 0.015
                || maximum * maximum > power * 90
            broadband = crossings * 5 > n * 2
        }
    }

    // A microphone can deliver a few nearly silent blocks every time its
    // gain changes. A minimum estimator mistakes those for the room level,
    // then even the fan keeps the recognizer open indefinitely. Use a
    // recent lower percentile and don't learn speech peaks as room noise.
    private var floor: Float = 0.00085
    private var levels: [(time: Double, rms: Float)] = []
    private var elapsed = 0.0
    private var sampledAt = 0.0
    private var attack = 0.0
    private var silence = 0.0
    // Include weak consonants on both sides of a short thinking pause.
    var release = 0.60
    private var gain: Float = 1
    private var meterElapsed = 0.0

    struct Decision {
        var voiced: Bool
        var begin: Bool
        var end: Bool
        var level: Float?
    }

    private mutating func learn(_ block: Block, open: Bool) {
        elapsed += block.duration
        levels.append((elapsed, block.rms))
        if levels.count > 256 { levels.removeFirst() }
        guard elapsed - sampledAt >= 0.08 else { return }
        sampledAt = elapsed
        levels.removeAll { $0.time < elapsed - 1 }
        let sorted = levels.map(\.rms).sorted()
        let low = sorted[sorted.count / 4]
        let high = sorted[sorted.count * 9 / 10]
        let target = max(0.00012, min(0.02, low))
        if !open || target < floor {
            floor = target
        } else if high < target * 2 {
            // A loud syllable can dominate the entire rolling window.
            // Only a steady floor may rise in speech, and only gradually.
            floor = min(target, floor * 1.12)
        }
    }

    mutating func analyze(_ block: Block, open: Bool) -> Decision {
        let rms = block.rms
        let dt = block.duration
        learn(block, open: open)
        // A sibilant can be broadband. Count it only while already speaking
        // and clearly above the background. This preserves soft word joins.
        let above = !block.impulse && (!block.broadband || (open && rms > floor * 4))
            && rms > max(open ? 0.00048 : 0.00085, floor * (open ? 2.1 : 2.8))
        attack = above ? attack + dt : 0
        // An isolated weak spike must not restart the silence timer.
        // A clear interruption still revokes input on its very first block.
        let voiced = above && (rms >= 0.012 || (attack >= 0.018 && elapsed >= 0.20))
        let begin = !open && voiced
        silence = voiced || !open ? 0 : silence + dt
        meterElapsed += dt
        let meter = meterElapsed >= 0.10
        if meter { meterElapsed = 0 }
        return Decision(voiced: voiced, begin: begin, end: silence >= release, level: meter ? rms : nil)
    }

    // Never change device settings. Apply bounded gain only to our private,
    // mono PCM copy and ramp between blocks to avoid transient edges.
    mutating func normalize(_ block: Block, _ pcm: AVAudioPCMBuffer, voiced: Bool) {
        guard let samples = pcm.floatChannelData?[0] else { return }
        let ceiling = max(1, 0.95 / max(0.001, block.peak))
        let desired = voiced ? min(12, max(1, 0.032 / block.rms)) : gain
        let old = min(ceiling, gain)
        gain = min(ceiling, gain + (desired - gain) * Float(min(1, block.duration / 0.05)))
        guard gain != 1 || old != 1 else { return }
        let step = (gain - old) / Float(pcm.frameLength)
        for i in 0..<Int(pcm.frameLength) { samples[i] *= old + Float(i + 1) * step }
    }
}
