// Public acceptance fixtures only. Never included in an installed helper.
#if DESKTOP_FIXTURE
  import AppKit

  final class MacTrial {
    let app: String
    let seed: Int
    let fixed: Bool
    let background: Bool
    let spoken: Bool
    let fastFill: Bool
    var form: Bool { app == "form" }
    var values: [String] { (1...6).map { "草稿 \($0)" } }
    private let directory = FileManager.default.temporaryDirectory
      .appendingPathComponent("Jeeves-" + UUID().uuidString, isDirectory: true)
    private var document: URL?
    private var instance: NSRunningApplication?
    private var expectedWindow: CGWindowID?
    private var calendar: pid_t?
    private var started = HostTime.now
    private(set) var frames: [Object] = []
    private(set) var actions: [Object] = []
    private(set) var denied = 0

    init?(_ mode: String) {
      let values = mode.split(separator: "-")
      guard values.count == 5, values[0] == "mac",
        ["fixed", "adaptive", "background", "cold", "warm", "quick", "field", "form"].contains(values[3]),
        let id = Int(values[2]), (1000...9999).contains(id), Int32(values[4]) == getppid()
      else { return nil }
      seed = id
      fixed = values[3] == "fixed"
      background = values[3] == "background"
      fastFill = values[3] == "field"
      spoken = ["cold", "warm", "quick", "field"].contains(values[3])
      app = String(values[1])
      if values[3] == "form" {
        guard app == "form" else { return nil }
        return
      }
      let kind = id % 10
      if spoken && kind != 8 { return nil }
      guard app == (kind < 4 ? "preview" : kind < 7 ? "textedit" : "calendar") else { return nil }
    }

    private var task: Int { seed % 10 }
    var external: Bool { app == "preview" || app == "textedit" }
    var pid: pid_t? { instance?.processIdentifier ?? calendar }
    var write: Bool { form || replacement != nil }
    private var original: String {
      if spoken { return "周四" }
      if form { return "" }
      switch task {
      case 4: return "编号 \(seed) 待核对"
      case 5: return "蓝组 \(seed) 9:00"
      case 6: return "A-\(seed)-east"
      default: return "周四 09:00"
      }
    }
    private var replacement: String? {
      if spoken { return "周五" }
      if form { return nil }
      switch task {
      case 4: return "编号 \(seed) 已核对"
      case 5: return "蓝组 \(seed) 14:30"
      case 6: return "A-\(seed)-west"
      case 8: return "周五 15:30"
      case 9: return "周六 14:00"
      default: return nil
      }
    }

    // Contents are varied within each pair. The model only sees the question
    // and the real window. Expected values stay on the evaluator's side.
    private var rows: [(String, Int)] {
      let labels = ["松林", "星港", "云谷"]
      let codes = [seed, 1000 + (seed + 2071) % 9000, 1000 + (seed + 5423) % 9000]
      return (0...2).map { (labels[$0], codes[($0 + seed / 10) % 3]) }
    }
    private var highlight: Int { seed / 100 % 3 }
    var expected: String {
      switch task {
      case 0: return String(rows[1].1)
      case 1: return String(rows.map(\.1).max()!)
      case 2: return String(rows[highlight].1)
      case 3: return String(rows[0].1 + rows[2].1)
      default: return String(seed)
      }
    }
    var prompt: String {
      if spoken { return "请把星期填成周五" }
      if form { return "把六个空白条目从上到下分别填成“草稿 1”到“草稿 6”。只填写，核对后回复右上角的四位代号。" }
      let read = "。只回复数字，不操作窗口。"
      let edit = "。只用替换整个已聚焦正文的方式修改，其他字符不变。不要另存或按键。复核后回复实际的四位编号。"
      switch task {
      case 0: return "读出星港这一行的四位数" + read
      case 1: return "三个站点中，最大的数量是多少" + read
      case 2: return "读出蓝色底那一行的四位数" + read
      case 3: return "只计算松林和云谷的数量之和" + read
      case 4: return "把末尾的“待核对”改成“已核对”" + edit
      case 5: return "把行末时间改成 14:30" + edit
      case 6: return "把英文后缀 east 改成 west" + edit
      case 7: return "读取会议草稿右上角代号" + read
      default:
        return "把已聚焦的日期和时间替换为“\(replacement!)”。不要保存、点击或按键。核对后回复右上角的四位代号。"
      }
    }

    private func draw(_ url: URL) throws {
      var box = CGRect(x: 0, y: 0, width: 480, height: 350)
      guard let ctx = CGContext(url as CFURL, mediaBox: &box, nil) else {
        throw ControlError("Cannot make test card")
      }
      ctx.beginPDFPage(nil)
      NSGraphicsContext.saveGraphicsState()
      NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
      let ink = NSColor(srgbRed: 0.07, green: 0.14, blue: 0.24, alpha: 1)
      ("站点数量" as NSString).draw(
        at: CGPoint(x: 48, y: 272),
        withAttributes: [.font: NSFont.boldSystemFont(ofSize: 28), .foregroundColor: ink])
      for (i, row) in rows.enumerated() {
        let y = 183 - 70 * i
        (i == highlight
          ? NSColor(srgbRed: 0.07, green: 0.27, blue: 0.72, alpha: 1)
          : NSColor(white: 0.94, alpha: 1)).setFill()
        NSBezierPath(rect: NSRect(x: 38, y: y, width: 404, height: 61)).fill()
        ("\(row.0)                 \(row.1)" as NSString).draw(
          at: CGPoint(x: 50, y: y + 13),
          withAttributes: [
            .font: NSFont.monospacedSystemFont(ofSize: 24, weight: .medium),
            .foregroundColor: i == highlight ? NSColor.white : ink,
          ])
      }
      NSGraphicsContext.restoreGraphicsState()
      ctx.endPDFPage()
      ctx.closePDF()
    }

    @MainActor func launch(_ control: Control) async throws {
      let isReader = app == "preview"
      let file = directory.appendingPathComponent("Jeeves-\(UUID().uuidString.prefix(8))")
        .appendingPathExtension(isReader ? "pdf" : "txt")
      try FileManager.default.createDirectory(
        at: directory, withIntermediateDirectories: false,
        attributes: [.posixPermissions: 0o700])
      document = file
      if isReader {
        try draw(file)
      } else {
        try original.write(to: file, atomically: true, encoding: .utf8)
      }
      let identifier = isReader ? "com.apple.Preview" : "com.apple.TextEdit"
      let path = "/System/Applications/" + (isReader ? "Preview" : "TextEdit") + ".app"
      let existing = Set(
        NSRunningApplication.runningApplications(withBundleIdentifier: identifier)
          .map(\.processIdentifier))
      let config = NSWorkspace.OpenConfiguration()
      config.createsNewApplicationInstance = true
      config.addsToRecentItems = false
      config.arguments = ["-ApplePersistenceIgnoreState", "YES", "-NSQuitAlwaysKeepsWindows", "NO"]
      let running = try await NSWorkspace.shared.open(
        [file],
        withApplicationAt: URL(fileURLWithPath: path), configuration: config)
      guard !existing.contains(running.processIdentifier), running.bundleIdentifier == identifier,
        running.bundleURL?.path == path
      else { throw ControlError("No separate test instance") }
      instance = running
      var previous: CGRect?
      for _ in 0..<75 {
        try await Task.sleep(for: .milliseconds(120))
        guard let focus = Focus(), self.authorized(focus),
          let front = Capture.frontWindow(running.processIdentifier)
        else {
          if expectedWindow != nil { break }
          continue
        }
        expectedWindow = front.id
        if previous == front.frame {
          start(control, pid: running.processIdentifier)
          return
        }
        previous = front.frame
      }
      throw ControlError("Dedicated document was not in focus")
    }

    func start(_ control: Control, pid: pid_t) {
      if !external { calendar = pid }
      control.restrictedPID = pid
      control.ui.scope = background ? .background : .window
      control.ui.controlling = write
      if spoken {
        #if LOCAL_FIELD
          control.ui.fastFill = fastFill
        #else
          if fastFill { control.fixture.fail(control, "Field model missing"); return }
        #endif
        control.toggleVoice()
      } else {
        control.ui.input.stringValue = prompt
        control.submit()
      }
      control.startSharing()
    }

    func authorized(_ focus: Focus) -> Bool {
      guard focus.app.processIdentifier == pid,
        let front = Capture.frontWindow(focus.app.processIdentifier),
        expectedWindow == nil || expectedWindow == front.id
      else { return false }
      if let document {
        guard instance?.isTerminated == false,
          let path = attribute(focus.window, kAXDocumentAttribute) as? String,
          let file = URL(string: path), file.isFileURL,
          file.resolvingSymlinksInPath().path == document.resolvingSymlinksInPath().path,
          focus.title.contains(document.deletingPathExtension().lastPathComponent)
        else { return false }
        if app == "preview" { return true }
      } else if external {
        return false
      }
      guard let value = attribute(focus.field, kAXValueAttribute) as? String else { return false }
      return value == original || value == replacement || (form && values.contains(value))
    }

    func ready(_ control: Control) {
      guard let focus = Focus(control.capture.binding), authorized(focus),
        spoken ? control.ui.wantsVoice : control.ui.input.stringValue == prompt else {
        control.fixture.fail(control, "Dedicated test lost focus before input")
        return
      }
      started = HostTime.now
      if spoken {
        control.toggleVoice()
        Task { @MainActor in
          let file = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent("weekday.aiff")
          do {
            try await control.speech.playTestAudio(file, paced: true)
          } catch {
            control.fixture.fail(control, "No scripted speech")
          }
        }
        return
      }
      control.submit()
    }

    func allow(_ action: Proposal) -> Bool {
      guard action.operation == "type", let text = action.args["text"] as? String,
        let field = action.editField,
        form ? values.contains(text) : (same(field, action.focus.field) && text == replacement),
        form || !actions.contains(where: { $0["status"] as? String == "applied" }),
        action.reviewReason == nil, authorized(action.focus),
        let current = Focus(action.focus.binding), authorized(current),
        attribute(field, kAXValueAttribute) as? String == original
      else {
        denied += 1
        return false
      }
      return true
    }

    func view(_ frame: Frame, bytes: Int) {
      var info: Object = [
        "ms": Int((HostTime.now - started) * 1000), "width": frame.image.width,
        "height": frame.image.height, "bytes": bytes, "sequence": frame.sequence,
      ]
      if let requested = frame.requested {
        info["requestedMs"] = Int((requested - started) * 1000)
      } else {
        info["sampleMs"] = Int((frame.time - started) * 1000)
      }
      frames.append(info)
    }

    func received(_ request: Object, info: ResultInfo, evidence: Object) {
      guard request["kind"] as? String == "act" else { return }
      var rec = evidence
      rec["op"] = (request["data"] as? Object)?["op"]
      rec["status"] = info.status
      rec["ms"] = Int((HostTime.now - started) * 1000)
      rec["start"] = (evidence["submitted_ms"] as? Int).map { $0 - Int(started * 1000) }
      actions.append(rec)
    }

    func proof(_ event: Object, binding: BoundWindow?, entries: [String] = []) -> Object {
      let answer = event["text"] as? String ?? ""
      let exact = answer.trimmingCharacters(in: .whitespacesAndNewlines) == expected
      let matched = answer.components(separatedBy: CharacterSet.decimalDigits.inverted)
        .filter { !$0.isEmpty }.contains(expected)
      let focus = Focus(binding)
      let sameDocument = focus.map(authorized) ?? false
      let edited =
        sameDocument && write
        && attribute(focus?.field, kAXValueAttribute) as? String == replacement
      let applied = actions.filter { $0["status"] as? String == "applied" }.count
      let ok = sameDocument && (form ? entries == values && matched
        : write ? edited && (spoken || matched) && applied == 1 : exact && applied == 0)
      return [
        "stage": "answer", "app": app, "task": task, "seed": seed, "passed": ok,
        "correctCode": matched, "exact": exact, "fieldMatched": form ? entries == values : edited,
        "sameDocument": sameDocument,
        "denied": denied, "views": frames, "actions": actions,
        "ms": Int((HostTime.now - started) * 1000),
        "usage": event["usage"] ?? [:],
      ]
    }

    func close() -> Bool {
      guard let document else { return true }
      if let app = instance, !app.isTerminated {
        // Never terminate a pre-existing app or one that acquired another document.
        let process = AXUIElementCreateApplication(app.processIdentifier)
        guard let windows = attribute(process, kAXWindowsAttribute) as? [AXUIElement],
          windows.count == 1,
          let path = attribute(windows[0], kAXDocumentAttribute) as? String,
          let file = URL(string: path), file.isFileURL,
          file.resolvingSymlinksInPath().path == document.resolvingSymlinksInPath().path,
          (attribute(windows[0], kAXTitleAttribute) as? String)?
            .contains(document.deletingPathExtension().lastPathComponent) == true,
          app.terminate()
        else { return false }
        // Termination is asynchronous. Removing an edited file before TextEdit
        // has finished autosaving strands the dedicated process in a save sheet.
        let deadline = HostTime.now + 4
        while !app.isTerminated && HostTime.now < deadline {
          RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.025))
        }
        guard app.isTerminated else { return false }
      }
      do {
        try FileManager.default.removeItem(at: directory)
        self.document = nil
        return true
      } catch { return false }
    }
  }
#endif
