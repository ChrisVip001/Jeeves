#if DESKTOP_FIXTURE
  import AppKit

  private final class CueCard: NSView {
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) {
      // Ignore all human keystrokes. Only report a timestamp to the parent.
      guard let key = [49: "space", 0: "a", 11: "b"][Int(event.keyCode)],
        event.cgEvent?.getIntegerValueField(.eventSourceUserData) == InputGate.signature
      else { return }
      FileHandle.standardOutput.write(Data("\(key) \(Int(HostTime.now * 1000))\n".utf8))
    }
  }

  func installCueCard(_ window: NSWindow) {
    window.title = "Jeeves · 色彩反应测试"
    let target = CueCard(frame: window.contentView!.bounds.insetBy(dx: 20, dy: 20))
    target.setAccessibilityElement(true)
    target.setAccessibilityRole(.group)
    target.setAccessibilityLabel("测试画布")
    target.wantsLayer = true
    let light = CALayer()
    light.frame = CGRect(x: target.bounds.midX - 36, y: target.bounds.midY - 36, width: 72, height: 72)
    light.backgroundColor = NSColor.blue.cgColor
    target.layer?.addSublayer(light)
    window.contentView!.addSubview(target)
    window.makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)
    window.makeFirstResponder(target)
    func display(_ color: String) {
      let colors = ["blue": NSColor.blue, "green": NSColor.green]
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      light.backgroundColor = (colors[color] ?? NSColor.red).cgColor
      CATransaction.commit()
      window.display()
    }
    DispatchQueue.global().async {
      while let next = readLine() {
        DispatchQueue.main.async {
          // Use the child process clock. A busy controller cannot slow the
          // stimulus and make it easier to react.
          if let ms = Int(next), (90...300).contains(ms) {
            let start = DispatchTime.now() + .milliseconds(200)
            for i in 0..<6 {
              DispatchQueue.main.asyncAfter(deadline: start + .milliseconds(ms * i)) {
                let color = i.isMultiple(of: 2) ? "green" : "red"
                display(color)
                FileHandle.standardOutput.write(Data("\(color) \(Int(HostTime.now * 1000))\n".utf8))
              }
            }
          } else {
            if next == "rename" { window.title += " 已换页" }
            display(next)
          }
        }
      }
      DispatchQueue.main.async { NSApp.terminate(nil) }
    }
  }

  // Exercise the real per-window capture, approval reason, focus checks,
  // cue, key-down/up and delivery to a dedicated AppKit child. The fixture
  // substitutes a process-specific sink for global keyboard input.
  @MainActor func checkCues() async throws {
    let host = Control()
    let input = Pipe()
    let output = Pipe()
    let child = Process()
    child.executableURL = Bundle.main.executableURL
    child.arguments = ["--playground", "--cue-card"]
    child.standardInput = input
    child.standardOutput = output
    try child.run()
    host.gate.receiver = child
    defer {
      host.gate.stop()
      host.motion.clear()
      host.capture.stop()
      try? input.fileHandleForWriting.close()
      if child.isRunning { child.terminate() }
    }
    let pid = child.processIdentifier
    host.restrictedPID = pid
    for _ in 0..<80 {
      if NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
        Capture.frontWindow(pid) != nil { break }
      try await Task.sleep(for: .milliseconds(50))
    }
    guard let window = Capture.frontWindow(pid) else { throw ControlError("Test window absent") }
    try await host.capture.start(nil, windowOf: pid, expected: window.id)
    try host.gate.monitor()
    let version = host.gate.begin()!
    host.version = version
    func paint(_ color: String) {
      input.fileHandleForWriting.write(Data((color + "\n").utf8))
    }
    func deliveries() -> [(key: String, time: Int)] {
      let pipe = output.fileHandleForReading
      var item = pollfd(fd: pipe.fileDescriptor, events: Int16(POLLIN), revents: 0)
      guard poll(&item, 1, 0) > 0 else { return [] }
      let data = pipe.availableData
      return String(decoding: data, as: UTF8.self).split(separator: "\n").map {
        let pair = $0.split(separator: " ")
        return (String(pair[0]), Int(pair[1])!)
      }
    }
    func received() -> Int? {
      let times = deliveries()
      precondition(times.count <= 1 && times.allSatisfy { $0.key == "space" })
      return times.first?.time
    }
    func blue() async throws -> (Scene, Focus) {
      paint("blue")
      for _ in 0..<80 {
        try await Task.sleep(for: .milliseconds(30))
        guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
          let scene = host.capture.scene(), let frame = scene.frames.first,
          let focus = Focus(), focus.app.processIdentifier == pid else { continue }
        let blue = InputCue.color(frame.image.width / 2, frame.image.height / 2, 240)
        if blue.lit(frame) == true { return (scene, focus) }
      }
      throw ControlError("No live blue frame from the isolated card")
    }
    // The child emits one timestamp per received key. The second run
    // holds the light on, the third changes the target before a new edge.
    for mode in ["repeat", "expiry", "rename"] {
      let (scene, focus) = try await blue()
      let frame = scene.frames[0]
      guard host.motion.clip(host, scene: scene, focus: focus, token: version) != nil else {
        throw ControlError("No stream for repeated keys")
      }
      let count = mode == "repeat" ? 6 : 2
      let condition: [Any] = ["color", frame.image.width / 2, frame.image.height / 2, 0]
      func make(_ count: Int) throws -> Proposal {
        let args: Object = ["op": "key", "key": "space", "cue": condition, "occurrences": count]
        return try Proposal(["data": args, "version": version], scene, focus,
          allowedApps: [], wholeDesktop: false)
      }
      let action = try make(count)
      guard action.reviewReason?.contains("\(count) 次") == true, !action.permitsPartial,
        (try? make(7)) == nil, (try? make(1)) == nil else {
        throw ControlError("No specific review for the number of occurrences")
      }
      let origin = HostTime.now
      let lamp = Task { @MainActor in
        for i in 0..<count {
          try await Task.sleep(for: .milliseconds(200))
          paint(mode == "rename" && i > 0 ? "rename" : "red")
          if mode == "expiry" { break }
          try await Task.sleep(for: .milliseconds(180))
          paint("blue")
        }
      }
      defer { lamp.cancel() }
      let end = origin + (mode == "expiry" ? 0.85 : 8)
      let result = await host.executePlan(action, cueDeadline: end)
      try await lamp.value
      try await Task.sleep(for: .milliseconds(60))
      let ack = deliveries()
      let expected = mode == "repeat" ? count : 1
      guard let (status, evidence) = result, status.status == "applied",
        let steps = evidence["steps"] as? [Object], steps.count == expected,
        ack.count == expected, HostTime.now - origin < 4
      else { throw ControlError("Wrong number of distinct events in \(mode): \(ack)") }
      var last = Int(origin * 1000)
      for (step, event) in zip(steps, ack) {
        let delivered = event.time
        guard let sampled = step["cue_ms"] as? Int, let sent = step["first_submitted_ms"] as? Int,
          step["cue_index"] as? Int == 0, step["cue_key"] as? String == "space", event.key == "space",
          step["reviewed"] as? Bool == true, last <= sampled, sampled <= sent,
          sent - sampled <= 200, sent <= delivered, sent <= Int(end * 1000)
        else { throw ControlError("Out-of-order key receipt") }
        last = delivered
        print("REPEAT_MS", mode, sampled, sent, delivered)
      }
    }
    print("PASS confirmed cue count, no repeat on held color, shared deadline and target drift")
    // The app and screen capture are real. Supply synthetic mono PCM at
    // the input to the local detector without opening an audio device.
    var runs = [("alternate", 220), ("mixed", 380), ("ambiguous", 220)]
    if ProcessInfo.processInfo.environment["JEEVES_TEST_CUE_LOAD"] == "1" {
      let gaps = [100, 140, 180, 220, 280]
      for round in 0..<4 {
        runs += (round.isMultiple(of: 2) ? gaps : gaps.reversed()).map { ("sweep", $0) }
        runs.append(("mixed", 340))
      }
    }
    for (mode, gap) in runs {
      let (scene, focus) = try await blue()
      guard host.motion.clip(host, scene: scene, focus: focus, token: version) != nil else {
        throw ControlError("No stream for switching keys")
      }
      let x = scene.frames[0].image.width / 2, y = scene.frames[0].image.height / 2
      let speaker = mode == "mixed" ? WindowAudio() : nil
      host.capture.simulatedPlayback(speaker)
      defer { speaker?.clear(); host.capture.simulatedPlayback(nil) }
      var info: Object = [:]
      _ = speaker?.observe(version, at: HostTime.now, info: &info)
      var options: [[Any]] = [["b", "color", x, y, 120]]
      if mode == "mixed" { options.append(["a", "tune", 62, 67]) }
      if mode == "ambiguous" { options.append(["a", "color", x + 10, y, 0]) }
      let data: Object = ["op": "key", "key": "space", "cue": ["color", x, y, 0] as [Any],
        "occurrences": 6, "other_cues": options]
      let action = try Proposal(["data": data, "version": version], scene, focus,
        allowedApps: [], wholeDesktop: false)
      guard action.reviewReason != nil, action.preview.contains("→ space"), action.preview.contains("→ b"),
        action.cue?.available(fullImage: false, audio: true) == false,
        action.cue?.available(fullImage: true, audio: false) == (speaker == nil),
        action.cue?.available(fullImage: true, audio: true) == true else {
        throw ControlError("Unreviewable or unauthorized key mapping")
      }
      let colors = mode == "mixed" ? ["red","green","sound","red","sound","green"]
        : mode == "ambiguous" ? ["red"] : ["green","red","green","red","green","red"]
      let keys = colors.map { ["green": "b", "red": "space", "sound": "a"][$0]! }
      func tone(_ midi: Double) -> [Float] {
        let w = 2 * Double.pi * 440 * pow(2, (midi - 69) / 12) / 16000
        return (0..<1280).map { Float(0.1 * sin(w * Double($0))) }
      }
      let wave = tone(62) + [Float](repeating: 0, count: 320) + tone(67)
      let started = HostTime.now
      let events = Task { @MainActor in
        if mode == "sweep" {
          paint(String(gap))
          try await Task.sleep(for: .milliseconds(300 + 5 * gap))
          return
        }
        for color in colors {
          try await Task.sleep(for: .milliseconds(gap))
          if color == "sound" {
            speaker?.simulatedBlock(wave, ending: HostTime.now)
          } else { paint(color) }
        }
      }
      defer { events.cancel() }
      let duration = mode == "sweep" ? 0.9 + 0.005 * Double(gap) : 4
      let result = await host.executePlan(action, cueDeadline: started + duration)
      try await events.value
      try await Task.sleep(for: .milliseconds(60))
      let reports = deliveries()
      let ack = reports.filter { !["red","green"].contains($0.key) }
      let steps = result?.1["steps"] as? [Object] ?? []
      guard result?.0.status != "unknown", steps.count == ack.count, ack.count <= 6 else {
        throw ControlError("Unconfirmed or excess key")
      }
      if mode == "sweep" {
        let updates = reports.filter { ["red","green"].contains($0.key) }
        guard updates.map(\.key) == colors else { throw ControlError("Missing test stimulus") }
        print("SWEEP", gap, updates.map { String($0.time) }.joined(separator: ","))
      }
      if mode == "ambiguous" {
        guard ack.isEmpty, result?.0.status == "rejected" else {
          throw ControlError("Simultaneous conditions must not choose a key")
        }
        continue
      }
      var earliest = Int(started * 1000)
      for (step, event) in zip(steps, ack) {
        guard let sampled = step["cue_ms"] as? Int, let sent = step["first_submitted_ms"] as? Int,
          sampled >= earliest, let submitted = step["submitted_ms"] as? Int, submitted >= sent,
          let fresh = step["frame_ms"] as? Int, fresh >= submitted,
          step["reviewed"] as? Bool == true, (0...200).contains(sent - sampled), sent <= event.time,
          let index = step["cue_index"] as? Int, (0..<3).contains(index),
          ["space", "b", "a"][index] == event.key, step["cue_key"] as? String == event.key
        else {
          throw ControlError(
            "Wrong receipt for condition \(mode): step=\(step) event=\(event) earliest=\(earliest)")
        }
        earliest = fresh
        print("SWITCH_MS", mode, event.key, sampled, sent, event.time)
      }
      guard mode == "sweep" || ack.map(\.key) == keys else {
        throw ControlError("Signal to key mapping failed in \(mode) \(ack.map(\.key))")
      }
    }
    print("PASS changing keys, interleaved audio and video, simultaneous match rejected")
    for round in 0..<8 {
      let (scene, focus) = try await blue()
      let frame = scene.frames[0]
      guard host.motion.clip(host, scene: scene, focus: focus, token: version) != nil else {
        throw ControlError("No live stream for test surface")
      }
      let condition: [Any] = ["color", frame.image.width / 2, frame.image.height / 2, 0]
      let args: Object = ["op": "key", "key": "space", "cue": condition]
      let proposal = try Proposal(["data": args, "version": version], scene, focus,
        allowedApps: [], wholeDesktop: false)
      guard proposal.reviewReason != nil, proposal.rejection(scene, host.gate) == nil else {
        throw ControlError("Test key must require review and a stable focus")
      }
      let unset = await proposal.perform(host.gate)
      guard unset == .changed, received() == nil else { throw ControlError("Unarmed cue sent") }
      let hit = CuePlan.Hit(index: 0, time: HostTime.now)
      let lost = await proposal.perform(host.gate, trigger: hit, cueDeadline: hit.time + 1)
      let dark = await proposal.perform(host.gate, trigger: hit, cueDeadline: hit.time + 1, cueScene: scene)
      guard lost == .changed, dark.status == "rejected", received() == nil
      else { throw ControlError("Key escaped a missing scene or changed colour") }
      let nonce = round
      Task { @MainActor in
        try? await Task.sleep(for: .milliseconds(220))
        if nonce == 7 { host.gate.pause("Test manual takeover", force: true) }
        paint(nonce == 6 ? "rename" : "red")
      }
      let (_, evidence) = await host.execute(proposal, independent: false)
      try await Task.sleep(for: .milliseconds(60))
      let ack = received()
      if round >= 6 {
        guard ack == nil, evidence["first_submitted_ms"] == nil else {
          throw ControlError("Key escaped a changed title or revocation")
        }
        continue
      }
      guard let sample = evidence["cue_ms"] as? Int,
        let sent = evidence["first_submitted_ms"] as? Int, let ack,
        sample <= sent, (sent...sent + 500).contains(ack), received() == nil else {
        throw ControlError("No delivery to the cue card. \(String(describing: evidence))")
      }
      print("CUE_MS", sent - sample, ack - sample)
    }
    print("PASS isolated color changes, AppKit delivery, different title and takeover")
  }
#endif
