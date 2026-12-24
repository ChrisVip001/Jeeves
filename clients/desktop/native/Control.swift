import AppKit
import ApplicationServices

@main
enum Main {
  static func main() {
    #if DESKTOP_DEVELOPMENT
      if CommandLine.arguments.dropFirst() == ["--screen-test-card"] {
        ScreenCheck.showCard()
        return
      }
    #endif
    #if DESKTOP_FIXTURE
      #if LOCAL_FIELD
        if CommandLine.arguments.dropFirst() == ["--check-fields"] {
          Task { @MainActor in
            await checkSpokenFields()
            exit(0)
          }
          RunLoop.main.run()
          exit(1)
        }
      #endif
      if CommandLine.arguments.dropFirst() == ["--check-streams"]
        || CommandLine.arguments.dropFirst() == ["--check-cues"]
        || CommandLine.arguments.dropFirst() == ["--check-playback"] {
        NSApplication.shared.setActivationPolicy(.accessory)
        Task { @MainActor in
          do {
            if CommandLine.arguments.last == "--check-cues" { try await checkCues() }
            else { try await checkWindowStreams(audio: CommandLine.arguments.last == "--check-playback") }
          } catch {
            print(error.localizedDescription)
            exit(1)
          }
          exit(0)
        }
        RunLoop.main.run()
        exit(1)
      }
      if CommandLine.arguments.dropFirst() == ["--listen-pcm"] {
        Task { @MainActor in await VoiceFixture.listenPCM() }
        RunLoop.main.run()
        exit(1)
      }
      if CommandLine.arguments.dropFirst() == ["--check-acoustic"]
        || CommandLine.arguments.dropFirst() == ["--check-room"] {
        Task { @MainActor in
          do {
            if CommandLine.arguments.last == "--check-room" { try await VoiceFixture.checkRoom() }
            else { try await VoiceFixture.checkAcoustic() }
          } catch {
            print(error.localizedDescription)
            exit(1)
          }
          exit(0)
        }
        RunLoop.main.run()
        exit(1)
      }
      if CommandLine.arguments.contains("--check-audio") {
        do { try VoiceFixture.preflight() } catch {
          print(error.localizedDescription)
          exit(1)
        }
        return
      }
      if CommandLine.arguments.contains("--check-input") {
        Task { @MainActor in
          do { try await VoiceFixture.checkInput() } catch {
            print(error.localizedDescription)
            exit(1)
          }
          exit(0)
        }
        RunLoop.main.run()
        exit(1)
      }
      if CommandLine.arguments.contains("--test-phrase") {
        print(VoiceFixture.sentence)
        return
      }
      if CommandLine.arguments.contains("--check-review") {
        checkDesktopReview()
        Task { @MainActor in
          await checkTextConfirmation()
          exit(0)
        }
        RunLoop.main.run()
        exit(1)
      }
      if CommandLine.arguments.contains("--playground") {
        Playground.run()
        return
      }
    #endif
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let control = Control()
    app.delegate = control
    withExtendedLifetime(control) { app.run() }
  }
}

final class Control: NSObject, NSApplicationDelegate {
  let ui = Controls()
  let capture = Capture()
  let motion = WindowMotion()
  let gate = InputGate()
  lazy var speech = Speech(gate)
  private let writer = DispatchQueue(label: "jeeves.control.output")
  private var open: Object?
  private var started = false
  private var starting = false
  private var closing = false
  private var lastVersion = 0
  private var sequence = 0
  private var spoken = SpokenTurn()
  private var timeline: SpeechTimeline?
  private var lead = PointerHistory()
  private var leadFocus: Focus?
  private var sampling: Task<Void, Never>?
  private(set) var partial = false
  private var expires: Timer?
  var version = 0
  var viewID = ""
  var snapshot: Scene?
  var pendingFrame: Readback?
  var edited = false
  var windowView: WindowView?
  var reference: ViewReference?
  var dictation: Object?
  #if LOCAL_FIELD
    var fieldReader = FieldReader()
    var initialField: SpokenField?
  #endif
  struct SpokenDispatch {
    let version: Int
    let end: TimeInterval
    let transcription = HostTime.now
    var view: TimeInterval?
    var decision: TimeInterval?
  }
  var firstSpokenAction: SpokenDispatch?
  var zoom: (Int, CGPoint)?
  var focus: Focus?
  var apps: [NSRunningApplication] = []
  var controls: [WindowControl] = []
  var returningFocus = false
  var proposal: Proposal?
  var restrictedPID: pid_t?
  var control = false
  var wholeDesktop = false
  #if DESKTOP_FIXTURE
    let fixture = Fixture()
  #endif

  func applicationDidFinishLaunching(_ notification: Notification) {
    for (button, action) in [
      (ui.start, #selector(start)), (ui.send, #selector(submit)),
      (ui.pause, #selector(pause)), (ui.stop, #selector(finish)), (ui.mic, #selector(listen)),
      (ui.approve, #selector(approve)), (ui.deny, #selector(deny)),
    ] {
      button.target = self
      button.action = action
    }
    ui.exit = { [weak self] in self?.finish() }
    ui.onVoice = { [weak self] in self?.toggleVoice() }
    #if LOCAL_FIELD
      ui.onFastFill = { [weak self] enabled in
        guard let self else { return }
        if enabled {
          self.fieldReader.prepare()
        } else {
          self.fieldReader.stop()
          self.fieldReader = FieldReader()
        }
      }
    #endif
    ui.input.target = self
    ui.input.action = #selector(submit)
    ui.editing = { [weak self] in self?.gate.pause("键入时已暂停") }
    gate.quit = { [weak self] in self?.finish() }
    gate.changed = { [weak self] id, reason, reset in self?.interrupted(id, reason, reset: reset) }
    capture.onFailure = { [weak self] in self?.finish() }
    capture.onSuspension = { [weak self] in self?.motion.clear() }
    capture.onBlank = { [weak self] in
      self?.motion.clear()
      self?.gate.pause("共享画面不可见，已暂停")
      self?.reference = nil
      self?.timeline = nil
      self?.discardLead()
    }
    speech.began = { [weak self] token in
      self?.trackSpeech(token)
    }
    speech.transcript = { [weak self] text, token, final in self?.heard(text, token, final) }
    speech.level = { [weak self] value in self?.ui.level(value) }
    speech.ready = { [weak self] in
      self?.ui.receiving(self?.speech.inputDescription ?? "")
      self?.ui.note("正在听")
      self?.followWhileListening()
    }
    speech.unavailable = { [weak self] reason in
      self?.ui.hear(false)
      self?.discardLead()
      self?.ui.note(reason)
      self?.gate.pause(reason)
    }
    let center = NSWorkspace.shared.notificationCenter
    for event in [
      NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.willSleepNotification,
      NSWorkspace.screensDidSleepNotification,
    ] {
      center.addObserver(self, selector: #selector(finish), name: event, object: nil)
    }
    center.addObserver(
      self, selector: #selector(appClosed(_:)),
      name: NSWorkspace.didTerminateApplicationNotification, object: nil
    )
    center.addObserver(
      self, selector: #selector(appLaunched(_:)),
      name: NSWorkspace.didLaunchApplicationNotification, object: nil)
    DistributedNotificationCenter.default().addObserver(
      self, selector: #selector(finish),
      name: Notification.Name("com.apple.screenIsLocked"), object: nil)
    NotificationCenter.default.addObserver(
      self, selector: #selector(layoutChanged),
      name: NSApplication.didChangeScreenParametersNotification, object: nil)
    DispatchQueue.global(qos: .userInitiated).async {
      while let line = readLine(), line.utf8.count <= 131072,
        let item = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? Object
      {
        DispatchQueue.main.async { self.receive(item) }
      }
      DispatchQueue.main.async { self.finish() }
    }
  }

  @objc private func layoutChanged() {
    // AppKit can post a notification with no change to the displays.
    // End sharing only when the original screen mapping no longer holds.
    if !ui.layoutMatches { finish() }
  }
  @objc private func appLaunched(_ notification: Notification) {
    guard started, restrictedPID == nil,
      let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
    else { return }
    // Apps opened after capture started are outside the initial exclusion list.
    if Capture.protectedApp(app.bundleIdentifier ?? "") { finish() }
  }
  @objc private func appClosed(_ notification: Notification) {
    guard
      let application = notification.userInfo?[NSWorkspace.applicationUserInfoKey]
        as? NSRunningApplication
    else { return }
    if application.bundleIdentifier == "com.jeeves.general"
      || application.processIdentifier == restrictedPID
    {
      finish()
    }
  }

  func emit(_ message: Object) {
    writer.async {
      do {
        var data = try JSONSerialization.data(
          withJSONObject: message, options: [.withoutEscapingSlashes])
        data.append(10)
        try FileHandle.standardOutput.write(contentsOf: data)
      } catch { DispatchQueue.main.async { self.finish() } }
    }
  }

  private func receive(_ request: Object) {
    guard !closing else { return }
    guard let kind = request["kind"] as? String else {
      finish()
      return
    }
    if kind == "open" && open == nil && request["protocol"] as? Int == 1,
      let model = request["model"] as? String, let destination = request["destination"] as? String
    {
      open = request
      ui.show(model, destination, request["pending"] as? Object)
      #if DESKTOP_FIXTURE
        fixture.launch(self, request)
      #endif
      return
    }
    if kind == "reveal", open != nil {
      ui.restore()
      return
    }
    guard started else {
      finish()
      return
    }
    if kind == "unknown" {
      gate.stop()
      #if LOCAL_FIELD
        initialField = nil
        fieldReader.stop()
      #endif
      timeline = nil
      speech.stop()
      capture.stop()
      clear()
      reference = nil
      ui.stopped("已停止共享。请到目标应用核对上一步的结果，再关闭并重新打开。Jeeves 不会自动重做。")
      return
    }
    if kind == "answer" {
      guard request["version"] as? Int == version, gate.current(version) else { return }
      // A tentative answer cannot dismiss the microphone or the stop button.
      guard !partial else { return }
      gate.finish(version)
      dropView()
      reference = nil
      ui.answer(request["text"] as? String ?? "")
      #if DESKTOP_FIXTURE
        fixture.answer(self, request)
      #endif
      return
    }
    guard let id = request["id"] as? Int, id > sequence else {
      finish()
      return
    }
    sequence = id
    guard request["version"] as? Int == version, gate.current(version) else {
      result(request, .changed)
      return
    }
    if kind == "observe" {
      if !partial, let pace = (request["data"] as? Object)?["pace"] as? String {
        ui.active(pace == "review" ? "Terra 正在核对" : "Terra 正在查看屏幕")
      }
      Task { @MainActor in await self.observe(request) }
    } else if kind == "act" {
      Task { @MainActor in await self.act(request) }
    } else {
      finish()
    }
  }

  // A programmatic action, keystroke or posted event cannot grant sharing
  // or approve a held action. The user must click the visible button.
  private func localClick(_ button: NSButton) -> Bool {
    guard button.isEnabled, !button.isHiddenOrHasHiddenAncestor,
      let event = NSApp.currentEvent, event.window === ui.window,
      event.type == .leftMouseUp || event.type == .leftMouseDown,
      event.cgEvent?.getIntegerValueField(.eventSourceUnixProcessID) == 0
    else { return false }
    return button.bounds.contains(button.convert(event.locationInWindow, from: nil))
  }

  @objc private func start() {
    if ui.checkingMicrophone {
      guard localClick(ui.start) else { return }
      ui.auditionMicrophone { $0.start() }
      return
    }
    guard ui.awaitingGrant else { return }
    guard localClick(ui.start) else {
      ui.askToStart(voice: ui.wantsVoice, issue: "请在这台 Mac 上亲自点击允许。")
      return
    }
    startSharing()
  }

  func startSharing() {
    guard let open, !started, !starting, !closing, ui.layoutMatches, ui.awaitingGrant,
      ui.start.isEnabled
    else {
      return
    }
    #if DESKTOP_FIXTURE
      guard fixture.owns(restrictedPID),
        CGPreflightScreenCaptureAccess(), AXIsProcessTrusted(), CGPreflightListenEventAccess()
      else {
        fixture.fail(self, "Test helper lacks screen recording, accessibility or input monitoring")
        return
      }
    #endif
    control = ui.controlling
    wholeDesktop = !ui.windowOnly && ui.selection == nil
    guard Capture.requestAccess() else {
      ui.askToStart(voice: ui.wantsVoice, issue: Capture.accessHint)
      return
    }
    if control {
      for permission in [DevicePermission.accessibility, .input] where !permission.requestControl()
      {
        ui.askToStart(voice: ui.wantsVoice, issue: "请在左下角的「系统权限」中允许\(permission.name)，或选择「只看不操作」。")
        return
      }
    } else if ui.background && !DevicePermission.accessibility.requestControl() {
      ui.askToStart(voice: ui.wantsVoice, issue: "后台窗口需要辅助功能来核对窗口身份。")
      return
    }
    var expected: CGWindowID?
    if case .current(let pid, let id, _) = ui.scope.pinned {
      guard Controls.foregroundChoice()?.scope == ui.scope.pinned else {
        ui.askToStart(voice: ui.wantsVoice, issue: "当前窗口已变化，请在共享范围中重新选择。")
        return
      }
      restrictedPID = pid
      expected = id
    }
    starting = true
    if open["preconnect"] as? Bool == true,
      ui.wantsVoice || !ui.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    {
      // Overlap the handshake with capture and the start of dictation.
      // No pixels or words leave until we have an actual instruction.
      emit(["kind": "granted", "protocol": 1])
    }
    ui.starting(ui.delayed ? "请切到目标窗口，3 秒后锁定" : "正在连接屏幕")
    Task { @MainActor in
      do {
        #if LOCAL_FIELD
          if self.ui.localField && !self.closing { self.fieldReader.prepare() } else { self.fieldReader.stop() }
        #endif
        if self.ui.delayed && self.restrictedPID == nil {
          try await Task.sleep(nanoseconds: 3_000_000_000)
          guard let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier,
            pid != getpid()
          else { throw ControlError("没有可共享的前台窗口") }
          self.restrictedPID = pid
        }
        if self.restrictedPID != nil { self.wholeDesktop = false }
        guard !self.closing else { return }
        try await self.capture.start(
          self.ui.selection, windowOf: self.restrictedPID, background: self.ui.background,
          expected: expected, appAudio: self.ui.appAudio)
        guard !self.closing else {
          self.capture.stop()
          return
        }
        if self.control { try self.gate.monitor(bound: self.capture.binding) }
        #if DESKTOP_FIXTURE
          if !self.control && self.fixture.mac != nil { try self.gate.monitor(bound: self.capture.binding) }
        #endif
        self.starting = false
        self.started = true
        self.ui.started(boundTo: self.capture.binding?.app.localizedName)
        var ready: Object = [
          "kind": "ready", "protocol": 1, "control": self.control,
          "background": self.capture.binding != nil,
          "reviewed": (open["pending"] as? Object)?["number"] ?? 0,
        ]
        if self.restrictedPID != nil && self.capture.binding == nil {
          ready["window_audio"] = self.capture.playback != nil
        }
        #if LOCAL_FIELD
          if self.ui.localField { ready["field_model"] = "qwen3.5-0.8b" }
        #endif
        self.emit(ready)
        #if DESKTOP_FIXTURE
          self.fixture.ready(self)
        #else
          if self.ui.wantsVoice { self.toggleVoice() } else { self.submit() }
        #endif
      } catch {
        self.capture.stop()
        self.ui.stopped("还没有开始共享。\(error.localizedDescription) 请关闭后重新打开。")
        #if DESKTOP_FIXTURE
          self.fixture.fail(self, error.localizedDescription)
        #endif
      }
    }
  }

  @objc private func listen() {
    guard localClick(ui.mic) else { return }
    toggleVoice()
  }

  func toggleVoice() {
    guard !closing, !starting, ui.mic.isEnabled else { return }
    guard started else {
      speech.prepareDictation()
      ui.askToStart(voice: true)
      return
    }
    if ui.listening {
      speech.stop()
      discardLead()
      ui.hear(false)
      gate.pause("听写已关闭", force: true)
    } else {
      ui.hear(true)
      speech.watchPlayback(capture.playback?.leak)
      speech.deviceID = ui.deviceID
      speech.waitForSentence = ui.dictationMode != .live
      ui.note("正在开启听写")
      #if DESKTOP_FIXTURE
        if speech.probe?.microphone == true { speech.start() } else { ui.note("正在听") }
      #else
        speech.start()
      #endif
    }
  }

  @objc func submit() {
    guard !starting, !closing, ui.input.isEnabled else { return }
    let text = ui.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.isEmpty, text.utf8.count <= 32768 else { return }
    guard started else {
      ui.askToStart(voice: false)
      return
    }
    ui.input.stringValue = ""
    returningFocus = ui.window.isKeyWindow
    ui.window.makeFirstResponder(nil)
    ui.window.resignKey()
    begin(text, replacing: nil)
  }

  private func discardLead() {
    lead = PointerHistory()
    leadFocus = nil
  }

  private func followWhileListening() {
    sampling?.cancel()
    sampling = Task { @MainActor [weak self] in
      while !Task.isCancelled, let self, self.started, self.speech.active, self.ui.listening {
        if self.timeline == nil, let (scene, current) = self.observation(), current.window != nil {
          if self.leadFocus?.sameWindow(current) != true { self.discardLead() }
          self.leadFocus = current
          self.lead.record(scene, at: scene.time)
        } else {
          self.discardLead()
        }
        try? await Task.sleep(nanoseconds: 160_000_000)
      }
      if !Task.isCancelled { self?.discardLead() }
    }
  }

  private func trackSpeech(_ token: Int) {
    guard gate.hearing(token) else { return }
    ui.clearCaption()
    spoken = SpokenTurn()
    let window = Focus(capture.binding)
    #if LOCAL_FIELD
      initialField = ui.localField && control ? window.flatMap(SpokenField.init) : nil
    #endif
    if window.map({ leadFocus?.sameWindow($0) == true }) != true { discardLead() }
    timeline = SpeechTimeline(lead: lead, at: speech.onset, focus: window)
    discardLead()
    Task { @MainActor [weak self] in
      while let self, self.gate.hearing(token), self.timeline != nil {
        guard let (scene, current) = self.observation(), window?.sameWindow(current) == true else {
          self.timeline = nil
          self.reference = nil
          return
        }
        #if DESKTOP_FIXTURE
          if let probe = self.speech.probe, !probe.microphone, let frame = scene.frames.first {
            // Deterministic test pointer inside the isolated calendar. Never
            // move the hardware mouse or depend on the user's cursor position.
            let point = CGPoint(x: frame.rect.midX, y: frame.rect.midY)
            self.timeline?.record(Scene(frames: [frame], pointer: point), at: scene.time)
          } else {
            self.timeline?.record(scene, at: scene.time)
          }
        #else
          self.timeline?.record(scene, at: scene.time)
        #endif
        try? await Task.sleep(nanoseconds: 160_000_000)
      }
    }
  }

  func heard(_ text: String, _ token: Int, _ final: Bool) {
    guard started, gate.hearing(token) else { return }
    if !text.isEmpty { ui.caption(text) }
    timeline?.align(text, times: speech.wordTimes)
    if !final && ui.dictationMode != .live { return }
    let echo = capture.playback?.leak.resemblesOutput(since: speech.onset) == true
    #if LOCAL_FIELD
      let ambiguous = initialField.map { FieldRequest.ambiguous($0.target.label, text) } ?? false
    #else
      let ambiguous = false
    #endif
    let change =
      text.utf8.count > 32768
      ? SpokenTurn.Change.stop
      : spoken.update(
        text, final: final, now: ProcessInfo.processInfo.systemUptime,
        unclear: (echo || speech.unclear || ambiguous) && ui.dictationMode != .proofread,
        alternatives: ui.dictationMode == .proofread ? [] : speech.alternatives)
    switch change {
    case .caption:
      break
    case .start(let clause):
      begin(clause, replacing: token, partial: true)
    case .retract, .stop, .unclear:
      let end = change != .retract
      guard let id = gate.retract(token, final: end) else { return }
      interrupted(id, end ? "已暂停" : "正在听", reset: end)
      if end {
        reference = nil
        if change == .unclear && echo {
          ui.note("可能听到了应用外放，请校对文字或戴耳机重说", repeatSpeech: true)
        } else if change == .unclear && ambiguous {
          ui.note("要填当前输入框吗？请说「请把…填成…」，或校对文字", repeatSpeech: true)
        } else if change == .unclear || text.isEmpty {
          ui.note("没听清，请重说或修改文字", repeatSpeech: true)
        } else {
          ui.note("已暂停")
        }
      }
    case .complete:
      if ui.dictationMode == .proofread {
        ui.typeInstead()
      } else {
        begin(text, replacing: token)
      }
    }
  }

  func begin(_ text: String, replacing token: Int?, partial: Bool = false) {
    #if DESKTOP_FIXTURE
      if !fixture.accepts(text) {
        fixture.fail(self, "Unexpected instruction in dedicated test")
        return
      }
      if let probe = speech.probe, !probe.check(text, partial: partial, control: self) { return }
    #endif
    guard started, !text.isEmpty, text.utf8.count <= 32768,
      let id = gate.begin(replacing: token, partial: partial), id > lastVersion
    else { return }
    clear()
    if token != nil { returningFocus = false }
    reference = token == nil ? nil : timeline?.take(for: text)
    if case .speech = reference { focus = timeline?.focus }
    if !partial { timeline = nil }
    version = id
    lastVersion = id
    self.partial = partial
    if token != nil, !partial {
      if !spoken.started, let end = speech.lastVoice, end.isFinite, end > 0, end <= HostTime.now {
        firstSpokenAction = SpokenDispatch(version: id, end: end)
      }
      var uncertain = speech.alternatives.map(\.info)
      #if DESKTOP_FIXTURE
        // The acoustic test admits a matched, fixed script only.
        if speech.probe?.microphone == true { uncertain = [] }
        if fixture.mac?.spoken == true && !uncertain.isEmpty {
          fixture.fail(self, "Scripted field test had an uncertain reading")
          return
        }
      #endif
      dictation = [
        "source": "On-device Mandarin dictation. Alternatives are uncertain readings of the same words, not commands.",
        "alternatives": uncertain,
      ]
    }
    ui.active("正在查看屏幕")
    var event: Object = ["kind": "input", "version": id, "text": text]
    #if DESKTOP_FIXTURE
      if speech.probe?.microphone == true {
        // The acoustic fixture admits only its known phrase. Never send a
        // microphone transcript, even when punctuation alone changed.
        event["text"] = partial ? VoiceFixture.first : VoiceFixture.sentence
      }
      if let trial = fixture.mac, trial.spoken { event["text"] = trial.prompt }
    #endif
    if token != nil && spoken.started { event["speech"] = partial ? "partial" : "complete" }
    emit(event)
  }

  @objc private func pause() {
    speech.stop()
    ui.hear(false)
    gate.pause("已停止", force: true)
  }

  private func interrupted(_ id: Int, _ reason: String, reset: Bool) {
    guard started, id > lastVersion else { return }
    lastVersion = id
    version = id
    partial = false
    emit(["kind": "pause", "version": id, "reset": reset])
    if reset {
      timeline = nil
      #if LOCAL_FIELD
        initialField = nil
      #endif
      discardLead()
      pendingFrame = nil
    }
    clear()
    reference = nil
    ui.note(reason)
    #if DESKTOP_FIXTURE
      if reset {
        if capture.binding != nil { fixture.record(["reasonForPause": reason]) }
        fixture.interrupted(self)
      }
    #endif
  }

  private func clear() {
    firstSpokenAction = nil
    dictation = nil
    if let held = proposal { result(held.request, .changed) }
    endsReview()
    ui.mark(nil)
    dropView()
  }

  private func dropView() {
    motion.clear()
    capture.playback?.clear()
    viewID = ""
    snapshot = nil
    windowView = nil
    edited = false
    focus = nil
    apps.removeAll()
    controls.removeAll()
    zoom = nil
  }

  @objc func finish() {
    guard !closing else { return }
    closing = true
    #if LOCAL_FIELD
      initialField = nil
      fieldReader.stop()
    #endif
    sampling?.cancel()
    discardLead()
    timeline = nil
    started = false
    gate.stop()
    speech.stop()
    capture.stop()
    ui.endSession()
    ui.window.orderOut(nil)
    // A preview is known never to have executed. Flush that rejection
    // before closing the pipe. Once dispatch starts, only its real receipt
    // can settle the intent, even when the user closes the panel.
    clear()
    reference = nil
    #if DESKTOP_FIXTURE
      if let events = gate.intercepted {
        fixture.record(["drag": events.map { [Int($0.type.rawValue), Int($0.location.x.rounded())] }])
      }
      fixture.record([
        "exitVersion": version, "exitView": viewID,
        "exitStatus": speech.probe == nil ? ui.status : "",
      ])
      if fixture.playground.isRunning { fixture.playground.terminate() }
      if fixture.cover.isRunning { fixture.cover.terminate() }
      if let trial = fixture.mac, trial.external {
        fixture.record(["testDocumentClosed": trial.close()])
      }
    #endif
    writer.async {
      #if LOCAL_SPEECH
        LocalDecoder.drain()
      #endif
      DispatchQueue.main.async { NSApp.terminate(nil) }
    }
  }

  func result(_ request: Object, _ info: ResultInfo, evidence: Object = [:]) {
    if partial, request["kind"] as? String == "act", request["version"] as? Int == version,
      info.status == "applied" || info.status == "observed"
    {
      spoken.received()
    }
    #if DESKTOP_FIXTURE
      speech.probe?.received(request, info)
      fixture.mac?.received(request, info: info, evidence: evidence)
    #endif
    emit(
      evidence.merging([
        "kind": "result", "version": request["version"] ?? -1, "id": request["id"] ?? -1,
        "status": info.status, "reason": info.reason,
      ]) { _, value in value })
  }

  func endsReview() {
    gate.checking(false)
    ui.endReview()
    expires?.invalidate()
    expires = nil
    proposal = nil
  }

  func review(_ next: Proposal, reason: String) {
    proposal = next
    let (question, details) = next.confirmation(reason)
    ui.confirm(question, details)
    if capture.binding == nil {
      ui.reveal(next.reviewPoint)
      ui.mark(next.point)
    }
    gate.checking(true, panel: ui.bounds)
    expires = Timer.scheduledTimer(withTimeInterval: 35, repeats: false) { [weak self] _ in
      self?.deny()
    }
    #if DESKTOP_FIXTURE
      fixture.review(self, next)
    #endif
  }

  @objc func deny() {
    guard let held = proposal else { return }
    endsReview()
    ui.mark(nil)
    gate.pause("已取消")
    result(held.request, .blocked("Declined or expired."))
  }

  @objc private func approve() {
    guard localClick(ui.approve) else {
      if let proposal { ui.confirm("请在这台 Mac 上亲自确认", proposal.preview) }
      return
    }
    dispatchApproved()
  }
}
