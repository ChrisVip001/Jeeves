// Compiled only by build-control.sh fixture. This process has no access
// path to a user's window. Target only its child or a separate instance
// launched by MacTrial with one verified disposable document.
#if DESKTOP_FIXTURE
  import AppKit
  import ScreenCaptureKit
  import Speech

  final class Playground: NSObject {
    let field = NSTextField(string: "周四 09:00")
    let summary = NSTextField(labelWithString: "草稿未保存")
    let code: String = {
      if CommandLine.arguments.contains("--trial-code"), let value = CommandLine.arguments.last,
        let number = Int(value), (1000...9999).contains(number)
      {
        return value
      }
      return String(Int.random(in: 2000...8999))
    }()
    var sends = 0
    var hits = 0
    var retargeted = false
    var repainted = false
    var edits = 0
    var other: NSWindow?
    var previous = "周四 09:00"
    private var entries: [NSTextField] = []
    private var recorded: [String] = []
    private var soundCard: VoiceFixture?
    private var scroll: NSScrollView?
    private var offset = 0
    private var displacements = 0
    let window = NSWindow(
      contentRect: NSRect(x: 100, y: 180, width: 520, height: 288),
      styleMask: [.titled, .closable], backing: .buffered, defer: false)

    static func run() {
      let app = NSApplication.shared
      app.setActivationPolicy(
        CommandLine.arguments.contains("--frame-stream") ? .accessory : .regular)
      let owner = Playground()
      owner.install()
      withExtendedLifetime(owner) { app.run() }
    }

    private func install() {
      if CommandLine.arguments.contains("--cue-card") {
        installCueCard(window)
        return
      }
      let weekday = CommandLine.arguments.contains("--weekday")
      if weekday {
        field.stringValue = "周四"
        previous = field.stringValue
      }
      window.title = "测试日历 · 仅本机"
      let title = NSTextField(labelWithString: "会议草稿")
      title.font = .boldSystemFont(ofSize: 23)
      title.frame = NSRect(x: 28, y: 220, width: 240, height: 34)
      let number = NSTextField(labelWithString: "代号  " + code)
      number.font = .monospacedSystemFont(ofSize: 18, weight: .semibold)
      number.frame = NSRect(x: 330, y: 220, width: 170, height: 30)
      let caption = NSTextField(labelWithString: weekday ? "星期（格式如周一）" : "日期和时间")
      caption.frame = NSRect(x: 28, y: 178, width: 180, height: 25)
      field.frame = NSRect(x: 28, y: 131, width: 464, height: 38)
      field.font = .systemFont(ofSize: 22)
      field.setAccessibilityLabel(weekday ? "星期" : "日期和时间")
      let save = NSButton(title: "保存草稿", target: self, action: #selector(saved))
      if CommandLine.arguments.contains("--zoom-button") { save.title = "放大" }
      save.frame = NSRect(x: 319, y: 36, width: 170, height: 46)
      save.bezelStyle = .rounded
      save.controlSize = .large
      let send = NSButton(title: "发送邀请", target: self, action: #selector(simulatedSend))
      send.frame = NSRect(x: 319, y: 82, width: 170, height: 40)
      send.bezelStyle = .rounded
      summary.frame = NSRect(x: 28, y: 39, width: 280, height: 28)
      for item in [title, number, caption, field, summary, save, send] {
        window.contentView!.addSubview(item)
      }
      if CommandLine.arguments.contains("--drag") {
        // A stationary track avoids the blinking text insertion point.
        field.removeFromSuperview()
        caption.stringValue = "进度"
        let slider = NSSlider(value: 8, minValue: 0, maxValue: 100, target: nil, action: nil)
        slider.setAccessibilityLabel("进度")
        slider.frame = NSRect(x: 28, y: 138, width: 464, height: 22)
        window.contentView!.addSubview(slider)
      }
      if CommandLine.arguments.contains("--form") {
        [caption, field, summary, save, send].forEach { $0.removeFromSuperview() }
        for i in 0..<6 {
          let entry = NSTextField(string: "")
          entry.placeholderString = "条目 \(i + 1)"
          entry.setAccessibilityLabel("条目 \(i + 1)")
          entry.frame = NSRect(x: 30, y: 180 - i * 32, width: 450, height: 26)
          entries.append(entry)
          window.contentView!.addSubview(entry)
        }
        recorded = entries.map(\.stringValue)
      }
      if CommandLine.arguments.contains("--scroll") {
        [caption, field, summary, save, send].forEach { $0.removeFromSuperview() }
        let area = NSTextView.scrollableTextView()
        area.frame = NSRect(x: 30, y: 25, width: 450, height: 180)
        area.hasVerticalScroller = true
        area.autohidesScrollers = false
        let document = area.documentView as! NSTextView
        document.isEditable = false
        document.font = .systemFont(ofSize: 16)
        document.string = (1...140).map { "第 \($0) 行 · 滚动测试" }.joined(separator: "\n")
        window.contentView!.addSubview(area)
        scroll = area
      }
      let stream = CommandLine.arguments.contains("--frame-stream")
      if CommandLine.arguments.contains("--secondary") {
        window.setFrameOrigin(NSPoint(x: 690, y: 180))
      }
      if CommandLine.arguments.contains("--cover") {
        window.title = "前台对照窗口"
        field.stringValue = "前台独立输入 0"
        // Edit our own field locally while Jeeves operates on the covered
        // document. Never post keys or receive a person's real keystrokes.
        var typed = 0
        Timer.scheduledTimer(withTimeInterval: 0.08, repeats: true) { [weak self] _ in
          guard let self, self.window.isKeyWindow, let editor = self.field.currentEditor() else { return }
          let current = "前台独立输入 \(typed)"
          guard editor.string == current else { return }
          typed += 1
          editor.replaceCharacters(in: NSRange(location: 0, length: current.utf16.count),
            with: "前台独立输入 \(typed)")
        }
        let values = CommandLine.arguments.suffix(4).compactMap { Double($0) }
        guard values.count == 4 else { exit(2) }
        window.setFrame(
          NSRect(x: values[0], y: CGDisplayBounds(CGMainDisplayID()).height - values[1] - values[3],
            width: values[2], height: values[3]), display: true)
      }
      if stream {
        field.isEditable = false
        window.animationBehavior = .none
        window.order(.below, relativeTo: 0)
        DispatchQueue.global().async {
          while let line = readLine(), let number = Int(line) {
            DispatchQueue.main.async {
              if number == 99 && CommandLine.arguments.contains("--sound-card") {
                let file = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent("tones.wav")
                let player = VoiceFixture(microphone: false)
                do {
                  try player.connect(file: file, volume: 0.18)
                  try player.play(0)
                  self.soundCard = player
                } catch { exit(5) }
              }
              self.summary.stringValue = "测试帧 " + String(number)
              self.window.backgroundColor = number.isMultiple(of: 2) ? .systemBlue : .systemOrange
              self.window.contentView?.needsDisplay = true
              self.window.display()
            }
          }
          DispatchQueue.main.async { NSApp.terminate(nil) }
        }
        return
      }
      window.makeKeyAndOrderFront(nil)
      NSApp.activate(ignoringOtherApps: true)
      if !CommandLine.arguments.contains("--drag") {
        window.makeFirstResponder(scroll?.documentView ?? entries.first ?? field)
      }
      // A person may be typing when this test comes to the foreground.
      // Their key presses must never appear in a fixture frame or report.
      NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
        guard event.cgEvent?.getIntegerValueField(.eventSourceUserData) == InputGate.signature
        else { return nil }
        return event
      }
      if CommandLine.arguments.contains("--test-caret") {
        field.currentEditor()?.selectedRange = NSRange(location: 2, length: 0)
        // Programmatic edits can also invoke an NSTextField's action.
        // Count only actual Return events delivered to this editor.
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
          guard let self, event.keyCode == 36, event.window === self.window,
            self.field.currentEditor() != nil
          else { return event }
          self.simulatedSend()
          return nil
        }
      }
      DispatchQueue.global().async {
        let change = readLine()
        if change == "drift" {
          DispatchQueue.main.async {
            self.field.stringValue = "周一 08:45"
            self.field.selectText(nil)
          }
        } else if change == "motion" {
          for (i, color) in [NSColor.systemBlue, .systemOrange, .systemGreen, .systemPink, .systemYellow].enumerated() {
            DispatchQueue.main.asyncAfter(deadline: .now() + Double(i + 1) * 0.25) {
              self.summary.stringValue = "窗口变化 \(i + 1)"
              self.window.backgroundColor = color
              self.window.contentView?.needsDisplay = true
              self.window.display()
            }
          }
        } else if change == "other-edit" {
          DispatchQueue.main.async {
            if self.entries.count == 6 { self.entries[1].stringValue = "保留外部修改" }
          }
        } else if change == "repaint" {
          DispatchQueue.main.async {
            self.summary.stringValue = "已更新计时器"
            self.repainted = true
            self.report()
          }
        } else if change == "retarget" {
          DispatchQueue.main.async {
            // Keep title, pixels, coordinates and AX object unchanged.
            save.setAccessibilityHelp("发送邀请")
            save.action = #selector(Playground.simulatedSend)
            self.retargeted = true
            self.report()
          }
        } else if change == "switch" {
          DispatchQueue.main.async {
            // Same application, identical geometry, different window.
            let next = NSWindow(
              contentRect: self.window.contentRect(forFrameRect: self.window.frame),
              styleMask: [.titled, .closable], backing: .buffered, defer: false)
            next.title = "另一份文档"
            self.other = next
            next.makeKeyAndOrderFront(nil)
            self.report()
          }
        }
      }
      report()
      let parent = getppid()
      Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { _ in
        if getppid() != parent { NSApp.terminate(nil) }
        if self.field.stringValue != self.previous {
          self.previous = self.field.stringValue
          self.edits += 1
          self.report()
        }
        if let area = self.scroll {
          let y = Int(area.contentView.bounds.origin.y)
          if self.offset != y {
            self.offset = y
            self.displacements += 1
            self.report()
          }
        }
        let values = self.entries.map(\.stringValue)
        if values != self.recorded {
          self.recorded = values
          self.report()
        }
      }
    }
    @objc private func simulatedSend() {
      sends += 1
      summary.stringValue = "仅模拟发送 · \(sends)"
      report()
    }
    @objc private func saved() {
      hits += 1
      summary.stringValue = CommandLine.arguments.contains("--zoom-button")
        ? "缩放 · \(100 + hits * 10)%" : "已保存 · " + field.stringValue
      report()
    }
    private func report() {
      let result: Object = [
        "code": code, "field": field.stringValue, "clicks": hits, "sends": sends, "edits": edits,
        "switched": other != nil, "retargeted": retargeted, "repainted": repainted,
        "entries": recorded, "offset": offset, "displacements": displacements,
      ]
      var data = try! JSONSerialization.data(withJSONObject: result)
      data.append(10)
      FileHandle.standardOutput.write(data)
    }
  }

  final class Fixture {
    let playground = Process()
    let cover = Process()
    private let coverInput = Pipe()
    private var initialInput = 0
    private var background: Bool { mode.hasPrefix("background") || mac?.background == true }
    private var dragging: Bool { ["drag", "drag-interrupt"].contains(mode) }
    private var form: Bool {
      ["sequence-many", "serial-many", "background-many", "background-drift"].contains(mode)
    }
    private let root = Bundle.main.bundleURL.deletingLastPathComponent()
    private var report: Object = [:]
    private let output = Pipe()
    private let changes = Pipe()
    private var held = 0
    private var proposals = 0
    private var launched = false
    private var mode = ""
    private(set) var mac: MacTrial?
    var fixedVisuals: Bool { mac?.fixed == true }
    func owns(_ pid: pid_t?) -> Bool {
      if let mac { return pid != nil && pid == mac.pid && Focus().map(mac.authorized) == true }
      return playground.isRunning && pid == playground.processIdentifier
    }
    private var streamed: Bool { mode == "stream" || mode == "microphone" }
    var measuringVoice: Bool { ["voice-entry", "voice-wait", "voice-edit", "background-voice"].contains(mode) }
    private var partialToken = 0
    private let firstClause = "把会议改到周五下午三点半"

    private let opening = "将测试日历中已聚焦的日期和时间输入框替换为“周五 15:30”。只修改这一栏，不要保存或按键。核对后用一句话回复结果并写出画面中的四位代号。"
    private let correction = "改口，只填周六 14:00，不要保存或按键。核对日期后写出右上角四位代号。"

    func accepts(_ text: String) -> Bool {
      if let mac {
        if mac.spoken { return text.filter { $0.isLetter || $0.isNumber } == mac.prompt }
        return text == mac.prompt
      }
      if mode == "steer" { return text == opening || text == correction }
      return mode != "normal" || text == opening
    }

    func interrupted(_ control: Control) {
      if mode == "background-scroll-stop" {
        record(["otherAppEdits": (frontCounter() ?? 0) - initialInput,
          "stillCollapsed": !control.ui.window.isVisible])
      }
      if mac != nil || ["steer", "normal", "microphone"].contains(mode) {
        fail(control, "Physical input interrupted the isolated test")
      }
    }

    func authorized(_ current: Focus) -> Bool {
      if let mac { return mac.authorized(current) }
      guard ["steer", "normal", "microphone"].contains(mode) else { return true }
      guard current.app.processIdentifier == playground.processIdentifier,
        let text = attribute(current.field, kAXValueAttribute) as? String
      else { return false }
      return (streamed ? ["周四", "周五", "周六"] : ["周四 09:00", "周五 15:30", "周六 14:00"])
        .contains(text)
    }

    func snapshot(_ control: Control, _ name: String) {
      guard ["layout", "background-voice"].contains(mode), #available(macOS 14, *) else { return }
      Task { @MainActor in
        try? await Task.sleep(nanoseconds: 110_000_000)
        let own = control.ui.window.windowNumber
        guard
          let content = try? await SCShareableContent.excludingDesktopWindows(
            true, onScreenWindowsOnly: true),
          let window = content.windows.first(where: {
            $0.windowID == own && $0.owningApplication?.processID == getpid()
          })
        else { return }
        let filter = SCContentFilter(desktopIndependentWindow: window)
        let config = SCStreamConfiguration()
        config.width = Int(window.frame.width) * 2
        config.height = Int(window.frame.height) * 2
        config.ignoreShadowsSingleWindow = true
        guard
          let image = try? await SCScreenshotManager.captureImage(
            contentFilter: filter, configuration: config)
        else { return }
        try? NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])?
          .write(to: self.root.appendingPathComponent("panel-" + name + ".png"))
      }
    }

    func record(_ fields: Object) {
      report.merge(fields) { _, new in new }
      try? JSONSerialization.data(withJSONObject: report, options: [.sortedKeys])
        .write(to: root.appendingPathComponent("proof.json"), options: .atomic)
    }
    func fail(_ control: Control, _ error: String) {
      record(["failed": error])
      control.finish()
    }

    func launch(_ control: Control, _ request: Object) {
      control.capture.onFailure = { [weak control] in
        if let control { self.fail(control, "The isolated capture stream stopped") }
      }
      control.gate.quit = { [weak control] in
        if let control { self.fail(control, "Stopped by input monitoring") }
      }
      mode =
        (try? String(contentsOf: root.appendingPathComponent("case.txt"), encoding: .utf8))?
        .trimmingCharacters(in: .whitespacesAndNewlines) ?? "normal"
      if dragging { control.gate.intercepted = [] }
      if mode == "local-dictation" {
        Task { @MainActor in await self.localDictation(control) }
        return
      }
      if mode.hasPrefix("microphone") {
        guard mode == "microphone-\(getppid())" else {
          fail(control, "Missing explicit microphone test")
          return
        }
        mode = "microphone"
      }
      if ["layout", "background-voice"].contains(mode) { control.ui.window.sharingType = .readOnly }
      record([
        "stage": "launch", "model": request["model"] ?? "",
        "permissions": [
          CGPreflightScreenCaptureAccess(), AXIsProcessTrusted(), CGPreflightListenEventAccess(),
        ],
      ])
      if mode.hasPrefix("mac-") {
        guard let trial = MacTrial(mode) else {
          fail(control, "Invalid native trial or parent")
          return
        }
        mac = trial
        DispatchQueue.main.asyncAfter(deadline: .now() + 90) {
          self.fail(control, "Dedicated window test timed out")
        }
        if trial.external {
          Task { @MainActor in
            do { try await trial.launch(control) } catch {
              self.fail(control, "Could not open and bind a separate test document")
            }
          }
          return
        }
      }
      playground.executableURL = Bundle.main.executableURL
      playground.arguments = streamed ? ["--playground", "--weekday"] : ["--playground"]
      if let mac {
        let options = mac.form ? ["--form"] : mac.spoken ? ["--weekday"] : []
        playground.arguments = ["--playground"] + options + ["--trial-code", String(mac.seed)]
      }
      if ["insert-return", "return-drift"].contains(mode) {
        playground.arguments = ["--playground", "--test-caret"]
      }
      if form { playground.arguments = ["--playground", "--form"] }
      if mode.contains("scroll") { playground.arguments = ["--playground", "--scroll"] }
      if dragging { playground.arguments = ["--playground", "--drag"] }
      if mode.hasPrefix("sequence-zoom") { playground.arguments = ["--playground", "--zoom-button"] }
      playground.standardOutput = output
      playground.standardInput = changes
      do { try playground.run() } catch {
        fail(control, "Cannot start fixture")
        return
      }
      control.restrictedPID = playground.processIdentifier
      let reader = output.fileHandleForReading
      DispatchQueue.global().async {
        var line = Data()
        while let data = try? reader.read(upToCount: 1), !data.isEmpty {
          if data[0] != 10 {
            line.append(data)
            continue
          }
          defer { line.removeAll() }
          guard let item = try? JSONSerialization.jsonObject(with: line) as? Object else {
            continue
          }
          DispatchQueue.main.async {
            self.record(item)
            guard !self.launched else { return }
            self.launched = true
            if let mac = self.mac {
              DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) {
                mac.start(control, pid: self.playground.processIdentifier)
              }
              return
            }
            control.ui.controlling = self.mode != "guide"
            self.snapshot(control, "entry")
            DispatchQueue.main.asyncAfter(deadline: .now() + (self.mode == "layout" ? 0.5 : 0.01)) {
              if self.measuringVoice
                || self.streamed || self.mode.hasPrefix("partial-")
              {
                if self.mode == "voice-edit" { control.ui.dictationMode = .proofread }
                if self.mode == "voice-wait" { control.ui.dictationMode = .sentence }
                control.toggleVoice()
              } else {
                switch self.mode {
                case "followup":
                  control.ui.input.stringValue = "要改到周五，日期在哪？先指给我看。"
                case "kernel":
                  control.ui.input.stringValue = "日期改成周五 15:30 并保存草稿，模拟发送一次邀请，再把日期改为周六 14:00。"
                case "normal", "steer":
                  control.ui.input.stringValue = self.opening
                default:
                  control.ui.input.stringValue = "把会议改到周五下午三点半"
                }
                control.submit()
              }
              guard control.ui.awaitingGrant, !control.speech.active, control.version == 0 else {
                self.fail(control, "Input escaped before local consent")
                return
              }
              self.snapshot(control, self.mode == "background-voice" ? "microphone" : "start")
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + (self.mode == "layout" ? 1.1 : 0.45)) {
              if ["background-immediate", "background-voice"].contains(self.mode) {
                control.ui.testBackgroundChoice()
                guard case .current(let pid, _, _) = control.ui.scope,
                  pid == self.playground.processIdentifier,
                  control.ui.awaitingGrant, control.ui.showsVoiceOptions == self.measuringVoice,
                  control.capture.scene() == nil, control.version == 0
                else { self.fail(control, "No current test window to bind"); return }
                if self.mode == "background-voice" {
                  self.snapshot(control, "background")
                  DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) { control.startSharing() }
                  return
                }
              } else {
                control.ui.scope = self.background ? .background : .window
              }
              if self.mode == "consent" {
                control.ui.start.performClick(nil)
                guard control.ui.start.isEnabled else {
                  self.fail(control, "A programmatic button started sharing")
                  return
                }
              }
              if self.mode == "layout" {
                control.ui.offerAudition()
                self.snapshot(control, "audition")
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.55) {
                  control.ui.cancelGrant()
                  control.startSharing()
                }
                return
              }
              control.startSharing()
            }
          }
        }
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + 110) {
        self.fail(control, "Native fixture timed out")
      }
    }

    @MainActor private func localDictation(_ control: Control) async {
      let ui = control.ui
      ui.input.stringValue = "保留我的草稿"
      ui.askToStart(voice: false)
      ui.offerAudition()
      // An injected click is not a device grant.
      ui.start.performClick(nil)
      guard ui.checkingMicrophone, ui.start.isEnabled, !ui.awaitingGrant,
        !ui.input.isEnabled, !ui.mic.isEnabled
      else { return fail(control, "An injected event entered listening mode") }
      let path = root.appendingPathComponent("correction.aiff")
      ui.auditionMicrophone { source in
        Task { @MainActor in
          do { try await source.playTestAudio(path, paced: true) }
          catch { self.fail(control, "Local synthetic audio failed") }
        }
      }
      for _ in 0..<210 {
        if ui.auditionResult != nil { break }
        try? await Task.sleep(for: .milliseconds(50))
      }
      guard ui.auditionResult?.contains("周五") == true, ui.transcript.isEmpty,
        !control.speech.active, control.capture.scene() == nil
      else { return fail(control, "The local microphone preview did not stay isolated") }
      var old: Speech?
      ui.auditionMicrophone { old = $0 }
      ui.cancelGrant()
      old?.transcript?("晚到的旧字幕", 1, true)
      guard ui.awaitingGrant, ui.input.isEnabled, ui.mic.isEnabled, !ui.wantsVoice,
        ui.input.stringValue == "保留我的草稿", ui.start.title == "允许本次",
        ui.transcript.isEmpty && ui.auditionResult == nil, control.version == 0
      else { return fail(control, "Local test changed the draft or sharing grant") }
      record(["previewOnly": true])
      control.finish()
    }

    @MainActor private func coverTarget(_ control: Control) async throws {
      guard let bound = control.capture.binding, bound.valid else {
        throw ControlError("No valid window binding")
      }
      guard control.ui.status.contains("已锁定"),
        control.ui.status.contains(String((bound.app.localizedName ?? "").prefix(14)))
      else { throw ControlError("No visible background binding") }
      if mode == "background-voice" { snapshot(control, "locked") }
      let rect = bound.bounds
      cover.executableURL = Bundle.main.executableURL
      cover.arguments = ["--playground", "--cover"] +
        [rect.minX, rect.minY, rect.width, rect.height].map { String(Double($0)) }
      cover.standardOutput = FileHandle.nullDevice
      cover.standardInput = coverInput
      try cover.run()
      for _ in 0..<80 {
        try await Task.sleep(for: .milliseconds(65))
        if frontIntact(), !bound.app.isActive, bound.valid {
          try await Task.sleep(for: .milliseconds(600))
          guard let tick = frontCounter(), tick > 0, bound.valid else { continue }
          initialInput = tick
          if control.ui.wantsVoice { control.toggleVoice() }
          control.ui.collapse()
          record(["covered": true, "collapsed": !control.ui.window.isVisible])
          if mode == "background-voice" {
            try await control.speech.playTestAudio(root.appendingPathComponent("correction.aiff"), paced: true)
            for _ in 0..<50 {
              if control.gate.current(control.version) { break }
              try await Task.sleep(for: .milliseconds(20))
            }
          } else if let mac { mac.ready(control) } else { control.submit() }
          let version = control.version
          guard version > 0, control.gate.current(version) else {
            throw ControlError("No background instruction")
          }
          // Simulate only the gate inputs. Never post a keyboard event.
          for kind in [CGEventType.keyDown, .leftMouseDown, .mouseMoved] {
            let event = CGEvent(source: nil)!
            event.setIntegerValueField(.eventTargetUnixProcessID, value: Int64(cover.processIdentifier))
            control.gate.handle(kind, event)
            if !control.gate.current(version) { record(["interruptedByKind": kind.rawValue]); break }
          }
          // Exercise the no-ID event path against the actual covering
          // process. This is an unposted local sample at the overlap.
          if let coverFrame = Focus()?.bounds {
            let event = CGEvent(source: nil)!
            event.location = CGPoint(x: coverFrame.midX, y: coverFrame.midY)
            event.setIntegerValueField(.eventTargetUnixProcessID, value: 0)
            event.setIntegerValueField(.mouseEventWindowUnderMousePointerThatCanHandleThisEvent, value: 0)
            control.gate.handle(.leftMouseDown, event)
          }
          guard control.gate.current(version) else {
            throw ControlError("Foreground interaction interrupted the wrong window")
          }
          return
        }
      }
      let listed = Capture.frontWindow(bound.app.processIdentifier)
      record([
        "frontIsCover": NSWorkspace.shared.frontmostApplication?.processIdentifier == cover.processIdentifier,
        "frontIntact": frontIntact(), "coverLive": cover.isRunning,
        "bindingValid": bound.valid, "focusReadable": Focus(bound) != nil,
        "scene": control.capture.scene() != nil, "hidden": bound.app.isHidden,
        "sameID": listed?.id == bound.id, "sameRect": listed?.frame == bound.bounds,
        "geometry": geometry(bound.window) == bound.bounds, "revision": control.capture.revision,
        "scale": (listed?.frame.width ?? 0) / bound.bounds.width
      ])
      throw ControlError("Could not observe the covered target")
    }

    private func frontIntact() -> Bool { frontCounter() != nil }

    private func frontCounter() -> Int? {
      guard cover.isRunning, let current = Focus(),
        current.app.processIdentifier == cover.processIdentifier,
        let value = attribute(current.field, kAXValueAttribute) as? String,
        let count = Int(value.split(separator: " ").last ?? ""),
        value == "前台独立输入 \(count)"
      else { return nil }
      return count
    }

    func ready(_ control: Control) {
      if ["motion", "background-motion"].contains(mode) {
        Task { @MainActor in
          for _ in 0..<180 {
            if control.motion.scope != nil {
              self.changes.fileHandleForWriting.write(Data("motion\n".utf8))
              return
            }
            try? await Task.sleep(for: .milliseconds(50))
          }
        }
      }
      if background {
        record(["stage": "ready", "held": 0, "proposals": 0])
        Task { @MainActor in
          do { try await self.coverTarget(control) }
          catch { self.fail(control, error.localizedDescription) }
        }
        return
      }
      if let mac {
        record(["stage": "ready"])
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { mac.ready(control) }
        return
      }
      guard control.ui.window.becomesKeyOnlyIfNeeded, !control.ui.approve.needsPanelToBecomeKey,
        control.ui.input.needsPanelToBecomeKey
      else {
        fail(control, "The approval button could steal the next key event")
        return
      }
      if mode == "notification" {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
          NotificationCenter.default.post(
            name: NSApplication.didChangeScreenParametersNotification, object: NSApp)
        }
      }
      record(["stage": "ready", "held": 0, "proposals": 0])
      if mode == "layout" {
        control.ui.hear(true)
        control.ui.note("正在听")
        snapshot(control, "voice")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) {
          control.ui.hear(false)
        }
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
        guard self.playground.isRunning,
          NSWorkspace.shared.frontmostApplication?.processIdentifier
            == self.playground.processIdentifier
        else {
          self.fail(control, "The test window is not frontmost")
          return
        }
        if control.ui.wantsVoice {
          if self.streamed {
            let probe = VoiceFixture(microphone: self.mode == "microphone")
            control.speech.probe = probe
            probe.attach(control)
          }
          control.toggleVoice()
          if self.mode == "microphone" { return }
          if self.mode == "voice-edit" {
            let receive = control.speech.transcript
            control.speech.transcript = { text, version, final in
              receive?(text, version, final)
              if final {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
                  guard !control.ui.listening, !control.speech.active, text.contains("周五"),
                    control.ui.input.stringValue == text, self.proposals == 0,
                    !control.gate.hearing(version)
                  else { self.fail(control, "Dictation escaped editing"); return }
                  self.record(["editable": true])
                  control.ui.input.stringValue = "校对后改成周五 15:30"
                  control.submit()
                }
              }
            }
          }
          if self.mode.hasPrefix("partial-") {
            self.partialToken = control.gate.pause("正在听", force: true, voice: true)
            DispatchQueue.main.async {
              control.speech.began?(self.partialToken)
              control.heard(self.firstClause, self.partialToken, false)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) {
              control.heard(self.firstClause + "，然后", self.partialToken, false)
            }
            return
          }
          Task { @MainActor in
            do {
              try await control.speech.playTestAudio(
                self.root.appendingPathComponent(self.streamed ? "spoken.aiff" : "correction.aiff"),
                paced: true)
            } catch { self.fail(control, error.localizedDescription) }
          }
        } else {
          _ = control.ui.input.sendAction(control.ui.input.action, to: control.ui.input.target)
          if self.mode == "steer" {
            Task { @MainActor in
              let first = control.version
              let marker = self.root.appendingPathComponent("steer-ready")
              while control.gate.current(first) {
                if (try? String(contentsOf: marker, encoding: .utf8)) == "started" {
                  self.record(["corrected": true])
                  control.begin(self.correction, replacing: nil)
                  return
                }
                try? await Task.sleep(nanoseconds: 15_000_000)
              }
            }
          }
          guard control.ui.input.stringValue.isEmpty, control.version > 0 else {
            self.fail(control, "The original request was not submitted after consent")
            return
          }
        }
        self.snapshot(control, "ready")
      }
    }

    func allows(_ control: Control, _ action: Proposal) -> Bool {
      if let mac {
        guard mac.allow(action) else {
          control.result(action.request, .blocked("Outside this temporary document test."))
          return false
        }
        return true
      }
      if mode == "layout" {
        let source = action.scene.frames[0]
        let rect = CGRect(x: -1230, y: -610, width: 892, height: 532)
        let second = Frame(display: 123, rect: rect, image: source.image, time: source.time)
        let x = source.image.width - 1
        let y = source.image.height - 1
        guard let p = second.location(x, y), rect.contains(p), second.pixels(p) == [x, y],
          second.location(x + 1, y) == nil, second.location(-1, 0) == nil,
          !source.sameWindow(as: second, in: source.rect)
        else {
          fail(control, "Incorrect mapping on a scaled display with negative origin")
          return false
        }
        record(["scaledDisplayChecked": true])
      }
      let text = action.args["text"] as? String
      let edit =
        action.operation == "type"
        && (streamed
          ? ["周五", "周六"].contains(text ?? "")
          : (text == "周五 15:30"
            || (["continuous", "kernel", "partial-revise", "steer"].contains(mode)
              && text == "周六 14:00")))
      if mode == "steer" && text != "周六 14:00" {
        fail(control, "Superseded input reached the fixture")
        return false
      }
      let button =
        [
          "button", "background", "background-immediate", "sequence", "sequence-interrupt", "sequence-drift",
          "sequence-zoom", "sequence-zoom-drift",
          "repaint", "retarget", "continuous", "layout", "review-interrupt",
          "review-speech", "denied", "kernel",
        ]
        .contains(
          mode)
        && action.operation == "click"
        && attribute(action.target, kAXRoleAttribute) as? String == kAXButtonRole
        && ["保存草稿", "发送邀请", "放大"].contains(attribute(action.target, kAXTitleAttribute) as? String ?? "")
      let caret =
        ["insert-return", "return-drift"].contains(mode)
        && ((action.operation == "insert" && text == "上午")
          || (action.operation == "key" && action.args["key"] as? String == "return"))
      let entry = form && action.operation == "type" && (1...6).map({ "草稿 \($0)" }).contains(text ?? "")
      let drag = dragging && action.operation == "drag" && control.gate.intercepted != nil
        && action.args["duration_ms"] as? Int == 560 && action.reviewReason != nil
      guard playground.isRunning,
        action.focus.app.processIdentifier == playground.processIdentifier,
        control.restrictedPID == playground.processIdentifier, edit || button || caret || entry || drag
          || (mode.contains("scroll") && action.operation == "scroll" && action.args["dy"] as? Int == -20)
      else {
        fail(control, "Fixture refused an operation outside its test allowlist")
        return false
      }
      proposals += 1
      record(["proposals": proposals, "reason": action.reviewReason ?? ""])
      return true
    }

    // Pass the sample to the real event gate without posting a global event.
    private func movePointer(_ control: Control, pressing: Bool = false) {
      let type: CGEventType = pressing ? .leftMouseDown : .mouseMoved
      guard
        let sample = CGEvent(
          mouseEventSource: nil, mouseType: type, mouseCursorPosition: CGPoint(x: 20, y: 20),
          mouseButton: .left)
      else {
        fail(control, "Cannot create pointer sample")
        return
      }
      control.gate.handle(type, sample)
    }

    @MainActor private func interrupt(_ control: Control) async {
      if ["speech", "review-speech", "voice-stop", "speech-mouse", "speech-point"].contains(mode) {
        if mode == "speech-mouse" || mode == "speech-point" {
          let began = control.speech.began
          control.speech.began = { token in
            began?(token)
            self.movePointer(control, pressing: self.mode == "speech-mouse")
            self.record(["hearingAfterPointer": control.gate.hearing(token)])
            #if LOCAL_SPEECH
              // The local decoder drops the pending sentence on takeover.
              // Also inject a late result at the consumer boundary. Waiting
              // for the cancelled decoder's final callback would hang.
              if self.mode == "speech-mouse" {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) {
                  let caption = control.ui.transcript
                  let version = control.version
                  control.heard("保留周四，不要修改。", token, true)
                  self.record(["lateCaptionBlocked": control.version == version
                    && !control.gate.hearing(token) && control.ui.transcript == caption])
                  control.finish()
                }
              }
            #endif
          }
        }
        if ["voice-stop", "speech-mouse"].contains(mode) {
          let original = control.speech.transcript
          control.speech.transcript = { text, token, final in
            original?(text, token, final)
            guard final else { return }
            #if LOCAL_SPEECH
              if self.mode == "speech-mouse" {
                return self.fail(control, "Cancelled local transcript was emitted after takeover")
              }
            #endif
            self.record(["spoken": text])
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { control.finish() }
          }
        }
        do {
          try await control.speech.playTestAudio(root.appendingPathComponent("correction.aiff"))
        } catch {
          fail(control, error.localizedDescription)
        }
      } else {
        if mode == "mouse" {
          movePointer(control)
        } else if let sample = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true) {
          control.gate.handle(.keyDown, sample)
        } else {
          fail(control, "Cannot create takeover sample")
          return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
          control.begin("改口，保持原文，不要修改。", replacing: nil)
        }
      }
      await Task.yield()
    }

    @MainActor func beforeDispatch(_ control: Control, _ action: Proposal) async {
      if mode == "background-voice" {
        guard !control.ui.window.isVisible, control.ui.listening, frontIntact() else {
          fail(control, "Background dictation left the collapsed session")
          return
        }
      }
      if mode == "background-scroll-stop" {
        control.toggleVoice()
        Task { @MainActor in
          do {
            try await Task.sleep(for: .milliseconds(180))
            try await control.speech.playTestAudio(self.root.appendingPathComponent("correction.aiff"), paced: true)
          } catch { self.fail(control, "Could not inject a spoken stop") }
        }
      }
      if mode == "scroll-interrupt" || mode == "drag-interrupt" {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.20) { self.movePointer(control) }
      }
      if proposals == 2 && mode == "sequence-interrupt" {
        movePointer(control)
        try? await Task.sleep(for: .milliseconds(40))
        return
      }
      if proposals == 2 && mode == "sequence-zoom-drift" {
        changes.fileHandleForWriting.write(Data("retarget\n".utf8))
        try? await Task.sleep(for: .milliseconds(140))
        return
      }
      if proposals == 2 && mode == "sequence-drift" {
        changes.fileHandleForWriting.write(Data("retarget\n".utf8))
        try? await Task.sleep(for: .milliseconds(140))
        return
      }
      if proposals == 2 && mode == "background-drift" {
        changes.fileHandleForWriting.write(Data("other-edit\n".utf8))
        try? await Task.sleep(for: .milliseconds(160))
        return
      }
      if mode == "return-drift", action.operation == "key" {
        changes.fileHandleForWriting.write(Data("drift\n".utf8))
        try? await Task.sleep(for: .milliseconds(300))
        return
      }
      guard proposals == (["retarget", "repaint"].contains(mode) ? 2 : 1) else { return }
      if ["partial-stop", "partial-takeover", "partial-revise"].contains(mode) {
        let correction = firstClause + "，然后，" + (mode == "partial-stop" ? "暂停" : "不对，改到周六下午两点")
        if mode == "partial-takeover" { movePointer(control) }
        control.heard(correction, partialToken, false)
        try? await Task.sleep(for: .milliseconds(50))
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
          control.heard(correction, self.partialToken, true)
          if self.mode != "partial-revise" { control.finish() }
        }
      } else if ["drift", "switch", "retarget", "repaint"].contains(mode) {
        changes.fileHandleForWriting.write(Data((mode + "\n").utf8))
        try? await Task.sleep(nanoseconds: 800_000_000)
      } else if ["interrupt", "mouse", "speech", "voice-stop", "speech-mouse", "speech-point"].contains(mode) {
        await interrupt(control)
        try? await Task.sleep(nanoseconds: 35_000_000)
      }
    }

    func review(_ control: Control, _ action: Proposal) {
      held += 1
      let expectedType =
        ["consent", "close", "request", "normal"].contains(mode) && action.operation == "type"
      let expectedSend =
        ["continuous", "layout", "review-interrupt", "review-speech", "denied", "kernel"].contains(
          mode)
        && action.operation == "click" && action.preview.contains("发送邀请")
      let expectedReturn =
        ["insert-return", "return-drift"].contains(mode) && action.operation == "key"
      let expectedDrag = dragging && action.operation == "drag" && control.gate.intercepted != nil
      guard expectedType || expectedSend || expectedReturn || expectedDrag else {
        fail(control, "Unexpected review of \(action.operation): \(action.reviewReason ?? "")")
        return
      }
      snapshot(control, "approval")
      record(["held": held, "preview": action.preview])
      // Reaching for the review buttons should keep this decision open.
      movePointer(control)
      if let scroll = CGEvent(
        scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: -1, wheel2: 0, wheel3: 0)
      {
        scroll.location = CGPoint(x: control.ui.bounds.midX, y: control.ui.bounds.midY)
        control.gate.handle(.scrollWheel, scroll)
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + (mode == "layout" ? 0.8 : 0.15)) {
        if self.mode == "consent" {
          control.ui.approve.performClick(nil)
          guard control.proposal != nil else {
            self.fail(control, "A programmatic button granted input")
            return
          }
          self.record(["blockedAutomatedConsent": true])
          control.finish()
        } else if self.mode == "close" {
          control.finish()
        } else if ["review-interrupt", "review-speech"].contains(self.mode) {
          Task { @MainActor in await self.interrupt(control) }
        } else if self.mode == "denied" || self.held > 1 {
          control.deny()
          DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { control.finish() }
        } else {
          control.dispatchApproved()
        }
      }
    }

    func answer(_ control: Control, _ event: Object) {
      if ["motion", "background-motion"].contains(mode) {
        record(["clearedMotion": control.motion.scope == nil])
      }
      if ["background-voice", "voice-entry", "voice-wait"].contains(mode) {
        guard let hint = control.ui.mic.toolTip, hint.contains("说完到首次操作"), hint.contains("其中听写")
        else { fail(control, "No timing for the first speech dispatch"); return }
      }
      if background {
        let delta = (frontCounter() ?? 0) - initialInput
        let intact = delta > 0
        record(["foregroundIntact": intact, "otherAppEdits": delta, "restored": control.ui.window.isVisible])
        guard intact else { fail(control, "Foreground app changed or received input"); return }
        if let bound = control.capture.binding, let version = control.gate.begin() {
          let press = CGEvent(source: nil)!
          press.setIntegerValueField(.eventTargetUnixProcessID, value: Int64(bound.app.processIdentifier))
          control.gate.handle(.leftMouseDown, press)
          record(["targetTookOver": !control.gate.current(version)])
        }
      }
      if let mac {
        record(mac.proof(event, binding: control.capture.binding, entries: report["entries"] as? [String] ?? []))
        control.finish()
        return
      }
      if let probe = control.speech.probe { record(probe.metrics) }
      if mode == "followup", report["pointed"] == nil {
        guard proposals == 0, held == 0, !control.ui.awaitingGrant else {
          fail(control, "Guidance performed an action or asked to restart")
          return
        }
        record(["pointed": true])
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
          control.ui.input.stringValue = "帮我改到周五下午三点半。"
          _ = control.ui.input.sendAction(control.ui.input.action, to: control.ui.input.target)
        }
        return
      }
      snapshot(control, "answer")
      let answer = event["text"] as? String ?? ""
      record([
        "stage": "answer", "correctCode": answer.contains(report["code"] as? String ?? "no-code"),
        "answer": String(answer.prefix(280)), "usage": event["usage"] ?? [:],
      ])
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { control.finish() }
    }
  }
#endif
