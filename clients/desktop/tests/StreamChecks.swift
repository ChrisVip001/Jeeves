#if DESKTOP_FIXTURE
  import AppKit
  import AVFoundation
  import ScreenCaptureKit

  private func checkEndpointing() {
    let format = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1)!
    let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
    pcm.frameLength = 480
    var detector = VoiceActivity()
    func feed(_ level: Float, open: Bool) -> VoiceActivity.Decision {
      for i in 0..<480 { pcm.floatChannelData![0][i] = sin(Float(i) * 0.2) * level * 1.414 }
      return detector.analyze(VoiceActivity.Block(pcm)!, open: open)
    }
    // Typical fan levels with occasional near-zero dropouts and isolated
    // bumps. The previous minimum-based floor never released here.
    func room(_ n: Int) -> Float {
      if n % 17 == 0 { return 0.0001 }
      if n % 19 == 0 { return 0.005 }
      return 0.0018 + 0.0002 * Float(n % 7)
    }
    for n in 0..<160 { precondition(!feed(room(n), open: false).begin) }
    precondition(feed(0.018, open: false).begin)
    for n in 0..<43 { precondition(!feed(room(n), open: true).end) }
    for _ in 0..<20 { precondition(!feed(0.011, open: true).end) }
    let end = (1...100).first { feed(room($0), open: true).end }
    precondition((59...64).contains(end ?? 0))
    for _ in 0..<130 { _ = feed(0.0002, open: false) }
    precondition(!feed(0.0028, open: false).begin)
    precondition(feed(0.0028, open: false).begin)
    detector.release = 0.88
    for _ in 0..<76 { precondition(!feed(0.0002, open: true).end) }
    print("PASS fan noise, gain dropouts, mid-sentence pause, quiet speech and long release")
  }

  // Inject events at the real callbacks. No events are posted and no mic is
  // opened. These measure callback cost, not human-to-device or ASR latency.
  func checkRevocations() {
    checkEndpointing()
    let gate = InputGate()
    let speech = Speech(gate)
    let key = CGEvent(keyboardEventSource: nil, virtualKey: 12, keyDown: true)!
    let moved = CGEvent(
      mouseEventSource: nil, mouseType: .mouseMoved,
      mouseCursorPosition: CGPoint(x: 15, y: 15), mouseButton: .left)!
    let format = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1)!
    let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
    pcm.frameLength = 480
    for i in 0..<480 { pcm.floatChannelData![0][i] = sin(Float(i) * 0.2) * 0.08 }
    for kind in ["key", "pointer", "pcm"] {
      var durations: [Double] = []
      for _ in 0..<100 {
        let version = gate.begin()!
        let start = HostTime.now
        switch kind {
        case "key": gate.handle(.keyDown, key)
        case "pointer": gate.handle(.mouseMoved, moved)
        default: speech.checkRevocation(pcm)
        }
        precondition(!gate.current(version))
        durations.append((HostTime.now - start) * 1000)
        precondition(!gate.submit(version) { fatalError("Stale input") })
      }
      durations.sort()
      print("REVOKE_MS", kind, durations.count, durations[49], durations[94], durations[99])
    }
  }

  // Real ScreenCaptureKit streams, synthetic display IDs. Both are our
  // disposable children, so no other window or physical desktop is read.
  @MainActor func checkWindowStreams(audio: Bool = false) async throws {
    let children = [Process(), Process()]
    let pipes = [Pipe(), Pipe()]
    let streams = [Capture(), Capture()]
    defer {
      for i in 0...1 {
        streams[i].stop()
        try? pipes[i].fileHandleForWriting.close()
        if children[i].isRunning { children[i].terminate() }
      }
    }
    for i in 0...1 {
      let child = children[i]
      child.executableURL = Bundle.main.executableURL
      child.arguments = ["--playground", "--frame-stream"] + (i == 0 ? [] : ["--secondary"])
      if audio && i == 0 { child.arguments?.append("--sound-card") }
      child.standardInput = pipes[i]
      child.standardOutput = FileHandle.nullDevice
      try child.run()
      var identified = false
      for _ in 0..<60 {
        if let front = Capture.frontWindow(child.processIdentifier) {
          let content = try await SCShareableContent.excludingDesktopWindows(
            false,
            onScreenWindowsOnly: true)
          if content.windows.contains(where: {
            $0.owningApplication?.processID == child.processIdentifier && $0.windowID == front.id
              && $0.frame == front.frame
          }) {
            identified = true
            break
          }
        }
        try await Task.sleep(for: .milliseconds(80))
      }
      guard identified else { throw ControlError("No stable window for stream \(i)") }
      let expected = Capture.frontWindow(child.processIdentifier)?.id
      try await streams[i].start(nil, windowOf: child.processIdentifier, expected: expected,
        appAudio: audio && i == 0)
    }
    func latest() -> Scene? {
      let frames = streams.enumerated().compactMap { i, source -> Frame? in
        guard let f = source.scene()?.frames.first else { return nil }
        return Frame(
          display: UInt32(i + 1), rect: f.rect, image: f.image, time: f.time,
          received: f.received, sequence: f.sequence)
      }
      return frames.count == 2 ? Scene(frames: frames, pointer: .zero) : nil
    }
    try await Task.sleep(for: .milliseconds(850))
    guard let base = latest(), base.frames.allSatisfy({ $0.time > 0 }) else {
      throw ControlError("Two timestamped streams required")
    }
    func paint(_ slot: Int, _ value: Int) {
      pipes[slot].fileHandleForWriting.write(Data("\(value)\n".utf8))
    }
    if audio {
      guard let playback = streams[0].playback, streams[1].playback == nil else {
        throw ControlError("Unexpected audio scope")
      }
      var info: Object = [:]
      let grant = HostTime.now
      _ = playback.observe(7, at: grant, info: &info)
      paint(0, 99)
      var hits: [Int] = []
      for _ in 0..<400 {
        try await Task.sleep(for: .milliseconds(20))
        guard latest() != nil else { throw ControlError("No live test window") }
        let now = HostTime.now
        _ = playback.observe(7, at: now, info: &info)
        if hits.isEmpty, let at = playback.notes.match([62, 67, 65], transposed: false, after: grant) {
          hits.append(Int((now - at) * 1000))
        }
        #if LOCAL_SPEECH
          let correct = (info["speech_ms"] as? [Object])?.contains { item in
            (item["text"] as? String)?.filter { $0.isLetter || $0.isNumber } == "请把星期填成周五"
              && item["final"] as? Bool == true
          } == true
        #else
          let correct = true
        #endif
        if correct && !hits.isEmpty {
          playback.clear()
          var empty: Object = [:]
          let next = playback.observe(8, at: HostTime.now, info: &empty)
          precondition(next.isEmpty && playback.notes.events.isEmpty)
          print("PASS app audio scope, timing, playback reset, last note to match ms", hits)
          return
        }
      }
      throw ControlError("Test audio missing or unmatched. Notes \(playback.notes.events.count), matches \(hits.count), revisions \(playback.revision).")
    }
    let secondaryOnly = Readback(submitted: HostTime.now, display: 1)
    func changed(_ frame: Frame) -> Bool? {
      !frame.sameWindow(as: base.frames[0], in: base.frames[0].rect)
    }
    let noise = Task { @MainActor in
      for i in 0..<5 {
        paint(1, i)
        try? await Task.sleep(for: .milliseconds(105))
      }
    }
    let unchanged = await secondaryOnly.settle(in: latest, changed: changed, while: { true })
    let timeout = HostTime.now - secondaryOnly.submitted
    await noise.value
    guard let next = latest() else { throw ControlError("Stream went blank") }
    for i in 0...1 {
      print(
        "CHANNEL", i, "samples", base.frames[i].sequence, next.frames[i].sequence,
        "lastMs", Int((next.frames[i].time - secondaryOnly.submitted) * 1000), "samePixels",
        next.frames[i].sameWindow(as: base.frames[i], in: base.frames[i].rect))
    }
    guard next.frames[1].sequence >= base.frames[1].sequence + 2,
      next.frames[1].time > secondaryOnly.submitted,
      !next.frames[1].sameWindow(as: base.frames[1], in: base.frames[1].rect),
      timeout >= 0.41, unchanged.flatMap(changed) != true, changed(next.frames[0]) == false
    else { throw ControlError("A redraw reached the wrong stream or the surface was disturbed") }
    let issued = HostTime.now
    let read = Readback(submitted: issued, display: 1)
    let animation = Task { @MainActor in
      for i in 5..<12 {
        if Task.isCancelled { return }
        paint(1, i)
        if i == 6 { paint(0, 1) }
        try? await Task.sleep(for: .milliseconds(85))
      }
    }
    defer { animation.cancel() }
    let fresh = await read.settle(in: latest, changed: changed, while: { true })
    let elapsed = HostTime.now - issued
    guard let result = fresh, let after = latest(), result.display == 1,
      result.time > issued, result.received >= result.time,
      after.frames[1].sequence > next.frames[1].sequence,
      !result.sameWindow(as: base.frames[0], in: base.frames[0].rect)
    else { throw ControlError("No post-input change on the target window") }
    let evidence: Object = [
      "secondaryOnlyFrames": next.frames[1].sequence - base.frames[1].sequence,
      "unchangedMs": Int(timeout * 1000),
      "unrelatedFramesDuringReadback": after.frames[1].sequence - next.frames[1].sequence,
      "targetCaptureMs": Int((result.time - issued) * 1000),
      "targetArrivalMs": Int((result.received - issued) * 1000),
      "returnMs": Int(elapsed * 1000), "physicalScreens": NSScreen.screens.count,
    ]
    print(
      "TWO_STREAMS",
      String(decoding: try JSONSerialization.data(withJSONObject: evidence), as: UTF8.self))
  }

  // Compare the old global counter and the new eligibility rule under
  // identical synthetic 50 ms polling. Production settling has its own clock.
  func checkTraceReplay(_ base: Frame) {
    typealias Event = (arrived: Int, display: UInt32, sampled: Int)
    let traces: [([Event], Int, Int)] = [
      ([(80, 1, 80)], 250, 250),
      ([(80, 1, 80)] + stride(from: 45, through: 600, by: 50).map { ($0, 2, $0) }, 600, 250),
      ([(45, 2, 45), (410, 1, 410)], 200, 600),
      ([(40, 1, -10), (370, 1, 370)], 200, 550),
      ([], 600, 600),
      ([(80, 1, 80), (180, 1, 180)], 350, 350),
    ]
    let read = Readback(submitted: 1, display: 1)
    func poll(_ input: [Event], targeted: Bool) -> Int {
      var last: Int?
      for t in stride(from: 50, through: 600, by: 50) {
        for event in input where event.arrived > t - 50 && event.arrived <= t {
          let f = Frame(
            display: event.display, rect: base.rect, image: base.image,
            time: 1 + Double(event.sampled) / 1000, received: 1 + Double(event.arrived) / 1000)
          if !targeted || read.newer(in: Scene(frames: [f], pointer: .zero)) != nil { last = t }
        }
        if let last, t - last >= 150 { return t }
      }
      return 600
    }
    for (events, old, current) in traces {
      precondition(poll(events, targeted: false) == old && poll(events, targeted: true) == current)
    }
    print("PASS six matched traces (ms) 250/250 600/250 200/600 200/550 600/600 350/350")
  }
#endif
