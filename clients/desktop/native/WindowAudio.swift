import AVFoundation
import ScreenCaptureKit

// A loudspeaker can leak application speech back into the microphone.
// Compare only short power envelopes on the same host clock. This is a
// local veto, never a source of words or evidence of user authorization.
final class PlaybackLeak {
  private let lock = NSLock()
  private var mic: [Int: Double] = [:]
  private var app: [Int: Double] = [:]
  private var enabled = false

  func watch(_ value: Bool) {
    lock.withLock {
      enabled = value
      app.removeAll()
      mic.removeAll()
    }
  }

  var listening: Bool { lock.withLock { enabled } }

  func record(microphone: Bool, power: Float, start: TimeInterval, duration: TimeInterval) {
    guard power.isFinite, power >= 0, (0...1e10).contains(start),
      (0...0.5).contains(duration) else { return }
    let first = Int(start * 50)
    let last = Int((start + duration) * 50)
    let level = sqrt(Double(power))
    func add(_ bins: inout [Int: Double]) {
      if bins.count > 300 { bins = bins.filter { $0.key >= last - 250 } }
      for i in first...last { bins[i] = max(bins[i] ?? 0, level) }
    }
    lock.withLock {
      guard enabled else { return }
      if microphone { add(&mic) } else { add(&app) }
    }
  }

  func resemblesOutput(since onset: TimeInterval?) -> Bool {
    guard let onset, (0...1e10).contains(onset) else { return false }
    let (voice, reference) = lock.withLock { (mic, app) }
    guard !reference.isEmpty, let end = voice.keys.max() else { return false }
    let start = max(Int(onset * 50) - 4, end - 245)
    guard end - start >= 12 else { return false }
    // Allow different buffer lengths and a short speaker/Bluetooth delay.
    // A flat tone or silence cannot establish a correlation.
    let n = Double(end - start + 1)
    for delay in -4...20 {
      var x = 0.0, y = 0.0, xx = 0.0, yy = 0.0, xy = 0.0
      var loud = 0
      for i in start...end {
        let a = voice[i] ?? 0, b = reference[i - delay] ?? 0
        if b > 0.003 { loud += 1 }
        x += a
        y += b
        xx += a * a
        yy += b * b
        xy += a * b
      }
      let vx = xx - x * x / n, vy = yy - y * y / n
      if loud >= 8, vx > 0.00001, vy > 0.00001, xy - x * y / n >= 0.74 * sqrt(vx * vy) {
        return true
      }
    }
    return false
  }
}

// A bounded stream of observations. The app audio path cannot call Speech,
// create a user instruction or grant any input authority.
struct HeardNotes {
  private var filter = JVTones()
  private var through: TimeInterval?
  private(set) var events: [[Int]] = []

  mutating func append(_ samples: [Float], ending end: TimeInterval) {
    guard end.isFinite, end > 0, !samples.isEmpty, samples.count <= 16000 else { return }
    if let through {
      guard end > through else { return }
      if abs(end - Double(samples.count) / 16000 - through) > 0.065 {
        filter = JVTones()
        events.removeAll()
      }
    }
    through = end
    events.removeAll { $0[0] < Int((end - 15) * 1000) }
    samples.withUnsafeBufferPointer { buffer in
      guard let data = buffer.baseAddress else { return }
      for start in stride(from: 0, to: samples.count, by: 320) {
        let size = min(320, samples.count - start)
        let note = JVFeed(&filter, data + start, Int32(size))
        if note != 0 {
          let at = end - Double(samples.count - start - size) / 16000 - 0.060
          events.append([max(0, Int((at * 1000).rounded())), Int(note)])
          if events.count > 32 { events.removeFirst() }
        }
      }
    }
  }

  func match(_ pitches: [Int32], transposed: Bool, after start: TimeInterval,
    entirePhrase: Bool = false) -> TimeInterval? {
    guard (2...12).contains(pitches.count), events.count >= pitches.count,
      let at = events.last?.first, Double(at) / 1000 > start else { return nil }
    let tail = events.suffix(pitches.count)
    if entirePhrase, let first = tail.first, Double(first[0]) / 1000 <= start { return nil }
    guard zip(tail, tail.dropFirst()).allSatisfy({ $1[0] - $0[0] <= 2000 }),
      JVMatch(pitches, tail.map { Int32($0[1]) }, Int32(pitches.count), transposed ? 1 : 0) != 0
    else { return nil }
    return Double(at) / 1000
  }
}

// ScreenCaptureKit mixes all windows of the selected application. Register
// only on its dedicated filter, after the local application-wide audio grant.
final class WindowAudio: NSObject, SCStreamOutput {
  let leak = PlaybackLeak()
  private let lock = NSLock()
  private var active: UUID?
  private var queued = 0
  private var since: TimeInterval = 0
  private var token: Int?
  private var converter: MonoInput?
  private(set) var notes = HeardNotes()
  private(set) var revision = 0
  #if LOCAL_SPEECH
    private let model = Task.detached { LocalDecoder(.sensevoice, language: "") }
    private var decoding: Task<Void, Never>?
    private var pending: (pcm: [Float], stamp: Int)?
    private var utterance: [Float] = []
    private var silence = 0
    private var next = 9600
    private var onset: TimeInterval?
    private var captions: [Object] = []
  #endif

  func clear() {
    lock.withLock { active = nil }
    token = nil
    notes = HeardNotes()
    converter = nil
    #if LOCAL_SPEECH
      decoding?.cancel()
      decoding = nil
      pending = nil
      resetUtterance()
      captions.removeAll()
    #endif
  }

  func observe(_ version: Int, at now: TimeInterval, info: inout Object) -> [Int] {
    if token != version {
      clear()
      since = now
      token = version
      lock.withLock { active = UUID() }
    }
    let recent = Int((now - 15) * 1000)
    info["notes_ms_midi"] = notes.events.filter { $0[0] >= recent }
    #if LOCAL_SPEECH
      captions.removeAll { ($0["at"] as? Int ?? 0) < recent }
      if !captions.isEmpty { info["speech_ms"] = captions }
      return captions.compactMap { $0["at"] as? Int }
    #else
      return []
    #endif
  }

  func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer,
    of type: SCStreamOutputType) {
    let id = lock.withLock { queued < 16 ? active : nil }
    guard type == .audio, id != nil || leak.listening, sample.isValid,
      let description = sample.formatDescription, (1...48000).contains(sample.numSamples)
    else { return }
    let format = AVAudioFormat(cmAudioFormatDescription: description)
    let start = sample.presentationTimeStamp.seconds
    guard start.isFinite, format.commonFormat == .pcmFormatFloat32,
      format.channelCount == 1, (16000...96000).contains(format.sampleRate),
      let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(sample.numSamples))
    else { return }
    pcm.frameLength = AVAudioFrameCount(sample.numSamples)
    guard CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0,
      frameCount: Int32(sample.numSamples), into: pcm.mutableAudioBufferList) == noErr else { return }
    let end = start + Double(sample.numSamples) / format.sampleRate
    if leak.listening, let block = VoiceActivity.Block(pcm) {
      leak.record(microphone: false, power: block.power, start: start, duration: block.duration)
    }
    guard let id else { return }
    lock.withLock { queued += 1 }
    DispatchQueue.main.asyncAfter(deadline: .now() + max(0, min(0.12, end - HostTime.now))) { [weak self] in
      guard let self else { return }
      let current = self.lock.withLock {
        self.queued -= 1
        return self.active == id
      }
      guard current, start >= self.since,
        (0...0.5).contains(HostTime.now - end) else { return }
      if self.converter == nil { self.converter = try? MonoInput(pcm.format) }
      guard let data = try? self.converter?.convert(pcm) else { self.converter = nil; return }
      self.feed(data, end: end, id: id)
    }
  }

  #if DESKTOP_FIXTURE
    @MainActor func simulatedBlock(_ data: [Float], ending end: TimeInterval) {
      guard let id = lock.withLock({ active }) else { preconditionFailure("Missing playback token") }
      feed(data, end: end, id: id)
    }
  #endif

  private func feed(_ data: [Float], end: TimeInterval, id: UUID) {
    guard !data.isEmpty else { return }
    let old = notes.events.last
    notes.append(data, ending: end)
    if notes.events.last != old { revision &+= 1 }
    #if LOCAL_SPEECH
      let sound = data.reduce(Float(0)) { $0 + $1 * $1 } > Float(data.count) * 0.0001
      if onset == nil && sound { onset = end - Double(data.count) / 16000 }
      guard let onset else { return }
      utterance += data
      silence = sound ? 0 : silence + data.count
      let final = silence >= 5120 || utterance.count >= 128000
      guard final || utterance.count >= next else { return }
      let input = utterance
      next = input.count + 7680
      if final { resetUtterance() }
      guard input.count >= 3200 else { return }
      let stamp = Int(onset * 1000)
      // At most one in-flight decode and one waiting final. Never build a
      // backlog of stale captions if the local decoder falls behind.
      if decoding != nil {
        if final { pending = (input, stamp) }
        return
      }
      decode(input, stamp: stamp, final: final, id: id)
    #endif
  }

  #if LOCAL_SPEECH
    private func decode(_ input: [Float], stamp: Int, final: Bool, id: UUID) {
      decoding = Task { @MainActor [weak self, model] in
        guard !Task.isCancelled, let self, self.lock.withLock({ self.active == id }) else { return }
        let decoder = await model.value
        let result = try? await decoder?.read(input, origin: nil)
        guard self.lock.withLock({ self.active == id }), !Task.isCancelled else { return }
        self.decoding = nil
        if let pending = self.pending {
          self.pending = nil
          self.decode(pending.pcm, stamp: pending.stamp, final: true, id: id)
        }
        if final { self.captions.removeAll { $0["at"] as? Int == stamp } }
        guard let result, result.speech, !result.text.isEmpty else { return }
        self.captions.removeAll { $0["at"] as? Int == stamp }
        self.captions.append(["at": stamp, "text": String(result.text.prefix(500)),
          "final": final, "decoded": Int(HostTime.now * 1000)])
        if self.captions.count > 5 { self.captions.removeFirst() }
        self.revision &+= 1
      }
    }

    private func resetUtterance() {
      utterance = []
      next = 9600
      silence = 0
      onset = nil
    }
  #endif
}
