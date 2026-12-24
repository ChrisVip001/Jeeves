import AppKit
import AVFoundation

private final class FloatingPanel: NSPanel {
  var toggleVoice: (() -> Void)?
  override var canBecomeKey: Bool { true }
  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if event.type == .keyDown, !event.isARepeat, event.keyCode == 2,
      event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
      event.cgEvent?.getIntegerValueField(.eventSourceUnixProcessID) == 0
    {
      toggleVoice?()
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
}

private final class Surface: NSView {
  override var isFlipped: Bool { true }
  override var mouseDownCanMoveWindow: Bool { true }

  func style(_ radius: CGFloat, active: Bool = false) {
    wantsLayer = true
    layer?.backgroundColor = NSColor(srgbRed: 0.075, green: 0.117, blue: 0.123, alpha: 0.97).cgColor
    layer?.cornerRadius = radius
    layer?.cornerCurve = .continuous
    layer?.borderWidth = active ? 1.5 : 0.7
    layer?.borderColor = (active ? accent : NSColor.white.withAlphaComponent(0.24)).cgColor
  }
}

private let accent = NSColor(srgbRed: 0.49, green: 0.90, blue: 0.81, alpha: 1)
private let quiet = NSColor(white: 0.8, alpha: 1)

private func symbol(_ name: String, _ label: String, size: CGFloat = 16) -> NSImage? {
  NSImage(systemSymbolName: name, accessibilityDescription: label)?
    .withSymbolConfiguration(.init(pointSize: size, weight: .medium))
}

private func iconButton(_ name: String, _ label: String, size: CGFloat = 16) -> NSButton {
  let button = NSButton()
  button.isBordered = false
  button.title = ""
  button.image = symbol(name, label, size: size)
  button.imagePosition = .imageOnly
  button.contentTintColor = .white
  button.setAccessibilityLabel(label)
  button.toolTip = label
  return button
}

private func pill(_ title: String, primary: Bool = false) -> NSButton {
  let button = NSButton(title: title, target: nil, action: nil)
  button.isBordered = false
  button.wantsLayer = true
  button.layer?.backgroundColor =
    (primary ? accent : NSColor.white.withAlphaComponent(0.11)).cgColor
  button.layer?.cornerRadius = 15
  button.contentTintColor = primary ? .black : .white
  button.font = .systemFont(ofSize: 13, weight: .medium)
  return button
}

// A single field above the user's work. An additional surface is visible
// only for a decision, a short activity caption or the actual answer.
final class Controls: NSObject, NSWindowDelegate, NSTextFieldDelegate {
  enum Scope: Equatable {
    case all, window, background
    case current(pid_t, CGWindowID, String)
    case front(pid_t, CGWindowID, String)
    case display(CGDirectDisplayID)

    var pinned: Scope? {
      switch self {
      case .current: return self
      case .front(let pid, let id, let name): return .current(pid, id, name)
      default: return nil
      }
    }
  }
  enum DictationMode: Int, CaseIterable {
    case live, sentence, proofread
    var label: String {
      switch self {
      case .live: return "边听边做"
      case .sentence: return "等我说完再做"
      case .proofread: return "先校对，回车后执行"
      }
    }
  }
  private enum Sheet { case none, grant, audition, review, status, answer }
  let window: NSPanel = FloatingPanel(
    contentRect: NSRect(x: 0, y: 0, width: 408, height: 50),
    styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
  let input = NSTextField()
  let start = pill("允许本次", primary: true)
  let deny = pill("取消")
  let approve = pill("允许一次", primary: true)
  let send = iconButton("arrow.up.circle.fill", "发送", size: 24)
  let mic = iconButton("mic", "用语音说 · ⌘D")
  let pause = iconButton("stop.circle.fill", "停止当前任务", size: 24)
  let stop = iconButton("xmark", "关闭", size: 12)
  private let tuck = iconButton("minus", "收起到菜单栏，继续共享", size: 13)
  private var indicator: NSStatusItem?
  private var activity: NSObjectProtocol?
  private let scopeButton = NSButton(title: "", target: nil, action: nil)
  private let backgroundButton = pill("后台操作")
  private let deviceButton = NSButton(title: "输入麦克风 ", target: nil, action: nil)
  private let timingButton = NSButton(title: "", target: nil, action: nil)
  private let auditionButton = pill("本机试说")
  private let cancel = pill("取消")
  private let keyboard = iconButton("keyboard", "改用打字 · ⌘D")
  private let root = Surface()
  private let bar = Surface()
  private let sheet = Surface()
  private let title = NSTextField(labelWithString: "")
  private let voice = NSTextField(labelWithString: "")
  private let brand = NSTextField(labelWithString: "J")
  private let scroll = NSScrollView()
  private let body = NSTextView()
  private var showing = Sheet.none
  private var marker: NSPanel?
  private var sharing = false
  private var boundApp: String?
  private var microphoneHint = "关闭听写 · ⌘D"
  private var speechTiming = ""
  private var audition: Speech?
  private var busy = false
  private var recipient = ""
  private var pending = false
  private(set) var listening = false
  private(set) var wantsVoice = false
  private(set) var status = ""
  private var repeatSpeech = false
  private(set) var deviceID: String?
  private(set) var transcript = ""
  var scope = Scope.all {
    didSet { if scope != oldValue { appAudio = false } }
  }
  private(set) var appAudio = false
  var dictationMode = DictationMode.live
  #if LOCAL_FIELD
    var fastFill = false
    var onFastFill: ((Bool) -> Void)?
    var localField: Bool { fastFill && wantsVoice && controlling && !background }
  #endif
  var controlling = true
  var exit: (() -> Void)?
  var editing: (() -> Void)?
  var onVoice: (() -> Void)? {
    didSet { (window as? FloatingPanel)?.toggleVoice = onVoice }
  }
  private struct Display: Equatable {
    let id: CGDirectDisplayID
    let name: String
    let bounds: CGRect
    let scale: CGFloat
    let rotation: Double

    init?(_ screen: NSScreen) {
      guard
        let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber
      else { return nil }
      id = number.uint32Value
      name = screen.localizedName
      bounds = CGDisplayBounds(id)
      scale = screen.backingScaleFactor
      rotation = CGDisplayRotation(id)
    }
  }

  private let displays = NSScreen.screens.compactMap(Display.init)
  var layoutMatches: Bool { displays == NSScreen.screens.compactMap(Display.init) }
  var awaitingGrant: Bool { showing == .grant && !sharing }
  var checkingMicrophone: Bool { showing == .audition && !sharing }
  #if DESKTOP_FIXTURE
    var auditionResult: String? { checkingMicrophone && start.isEnabled ? body.string : nil }
    var showsVoiceOptions: Bool {
      [deviceButton, timingButton, auditionButton].allSatisfy { !$0.isHiddenOrHasHiddenAncestor }
        && !timingButton.frame.intersects(auditionButton.frame)
    }
    func testBackgroundChoice() {
      if !backgroundButton.isHiddenOrHasHiddenAncestor,
        !scopeButton.frame.intersects(backgroundButton.frame),
        !cancel.frame.intersects(backgroundButton.frame)
      { backgroundButton.performClick(nil) }
    }
  #endif
  var windowOnly: Bool { scope == .window || background || scope.pinned != nil }
  var background: Bool {
    if case .current = scope { return true }
    return scope == .background
  }
  var delayed: Bool { scope == .background || scope == .window }
  var selection: CGDirectDisplayID? {
    if case .display(let id) = scope { return id }
    return nil
  }
  var bounds: CGRect {
    var rect = window.frame
    rect.origin.y = CGDisplayBounds(CGMainDisplayID()).height - rect.maxY
    return rect
  }

  // The panel is excluded from the model's image but still receives real
  // mouse events. Move it only when it would cover the intended control.
  func reveal(_ point: CGPoint?) {
    guard !background, window.isVisible, let point, bounds.insetBy(dx: -18, dy: -18).contains(point),
      let area = window.screen?.visibleFrame
    else { return }
    let y = CGDisplayBounds(CGMainDisplayID()).height - point.y
    var rect = window.frame
    rect.origin.x = point.x > area.midX ? area.minX + 8 : area.maxX - rect.width - 8
    if rect.insetBy(dx: -18, dy: -18).contains(CGPoint(x: point.x, y: y)) {
      rect.origin.y = y > area.midY ? area.minY + 8 : area.maxY - rect.height - 8
    }
    window.setFrameOrigin(rect.origin)
  }

  override init() {
    super.init()
    window.delegate = self
    window.title = "Jeeves"
    window.isOpaque = false
    window.backgroundColor = .clear
    window.hasShadow = true
    window.isReleasedWhenClosed = false
    window.level = .floating
    // A nonactivating panel can still take the next key event while the
    // target app reports it is frontmost. Only the command field needs it.
    window.becomesKeyOnlyIfNeeded = true
    window.hidesOnDeactivate = false
    window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
    window.isMovableByWindowBackground = true
    window.sharingType = .none
    window.appearance = NSAppearance(named: .darkAqua)
    window.contentView = root
    root.addSubview(bar)
    root.addSubview(sheet)
    [brand, input, send, mic, pause, stop, keyboard, voice, tuck].forEach(bar.addSubview)
    [title, scroll, start, cancel, deny, approve, scopeButton, backgroundButton,
      deviceButton, timingButton, auditionButton].forEach(sheet.addSubview)

    brand.font = NSFont.systemFont(ofSize: 23, weight: .bold)
    brand.alignment = .center
    brand.textColor = accent
    brand.setAccessibilityLabel("Jeeves")
    stop.contentTintColor = quiet
    tuck.contentTintColor = quiet
    tuck.target = self
    tuck.action = #selector(collapse)
    send.contentTintColor = accent
    input.delegate = self
    input.font = .systemFont(ofSize: 16)
    input.textColor = .white
    input.drawsBackground = false
    input.isBordered = false
    input.focusRingType = .none
    input.cell?.isScrollable = true
    input.setAccessibilityLabel("给 Jeeves 的指令")
    for field in [voice, title] {
      field.font = .systemFont(ofSize: 14, weight: .medium)
      field.textColor = .white
      field.lineBreakMode = field === voice ? .byTruncatingHead : .byTruncatingTail
    }
    body.isEditable = false
    body.isSelectable = true
    body.isRichText = false
    body.drawsBackground = false
    body.isVerticallyResizable = true
    body.isHorizontallyResizable = false
    body.textContainer?.lineFragmentPadding = 0
    body.textContainer?.widthTracksTextView = true
    body.autoresizingMask = [.width]
    scroll.drawsBackground = false
    scroll.hasVerticalScroller = true
    scroll.autohidesScrollers = true
    scroll.documentView = body
    cancel.target = self
    cancel.action = #selector(cancelGrant)
    keyboard.target = self
    keyboard.action = #selector(typeInstead)
    for (button, action, hint) in [
      (scopeButton, #selector(chooseScope), "更改共享范围或仅查看"),
      (deviceButton, #selector(chooseDevice), "选择输入麦克风"),
      (timingButton, #selector(chooseTiming), "选择语音执行时机")
    ] {
      button.target = self
      button.action = action
      button.isBordered = false
      button.font = .systemFont(ofSize: 13)
      button.image = symbol("chevron.down", hint, size: 10)
      button.imagePosition = .imageTrailing
      button.alignment = .left
      button.lineBreakMode = .byTruncatingTail
      button.contentTintColor = quiet
      button.toolTip = hint
    }
    backgroundButton.target = self
    backgroundButton.action = #selector(chooseBackground)
    backgroundButton.toolTip = "只共享一个窗口，仍可使用其他应用"
    auditionButton.target = self
    auditionButton.action = #selector(offerAudition)
    auditionButton.toolTip = "共享前检查听写结果，文字仅在本机显示"
  }

  func show(_ model: String, _ destination: String, _ outstanding: Object?) {
    recipient = model + "（" + destination + "）"
    pending = outstanding != nil
    brand.toolTip = recipient
    let display =
      NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) } ?? NSScreen.main
    if let area = display?.visibleFrame {
      window.setFrameTopLeftPoint(NSPoint(x: area.midX - window.frame.width / 2, y: area.maxY - 14))
    }
    render()
    window.makeKeyAndOrderFront(nil)
    window.makeFirstResponder(input)
  }

  private var scopeName: String {
    switch scope {
    case .all: return "整台 Mac"
    case .window: return "前台窗口"
    case .background: return "后台窗口"
    case .current(_, _, let name): return "后台 · " + String(name.prefix(14))
    case .front(_, _, let name): return "前台 · " + String(name.prefix(14))
    case .display(let id): return displays.first { $0.id == id }?.name ?? "显示器"
    }
  }

  @objc private func chooseScope() {
    guard showing == .grant, !sharing else { return }
    let menu = NSMenu()
    func option(_ name: String, _ tag: Int, _ check: Bool) {
      let item = menu.addItem(
        withTitle: name, action: #selector(selectOption(_:)), keyEquivalent: "")
      item.target = self
      item.tag = tag
      item.state = check ? .on : .off
    }
    option("整台 Mac", -1, scope == .all)
    if #available(macOS 14.0, *) {
      if let current = Self.foregroundChoice(), case .current(let pid, let id, let name) = current.scope {
        for (title, value) in [("前台", Scope.front(pid, id, name)), ("后台", current.scope)] {
          let item = menu.addItem(withTitle: title + "操作当前窗口 · " + name,
            action: #selector(chooseCurrent(_:)), keyEquivalent: "")
          item.representedObject = value
          item.target = self
          item.state = scope == value ? .on : .off
        }
      }
      if case .current(_, _, let name) = scope.pinned {
        option("同时听「" + name + "」所有窗口的声音", -5, appAudio)
      }
      option("前台窗口（3 秒后锁定）", -2, scope == .window)
      option("后台窗口（3 秒后锁定）", -4, scope == .background)
    }
    for (index, display) in displays.enumerated() {
      option("\(index + 1) · \(display.name)", index, selection == display.id)
    }
    menu.addItem(.separator())
    option("只看不操作", -3, !controlling)
    if !wantsVoice {
      menu.addItem(withTitle: "语音执行时机", action: nil, keyEquivalent: "").submenu = timings()
      menu.addItem(withTitle: "输入麦克风", action: nil, keyEquivalent: "").submenu = microphones()
    }
    let permissions = NSMenu()
    for permission in DevicePermission.allCases {
      let label = permission.name + (permission.allowed ? " · 已允许" : " · 未允许")
      let item = permissions.addItem(
        withTitle: label, action: #selector(openPermission(_:)), keyEquivalent: "")
      item.target = self
      item.representedObject = permission.rawValue
    }
    menu.addItem(withTitle: "系统权限", action: nil, keyEquivalent: "").submenu = permissions
    #if DESKTOP_DEVELOPMENT
      permissions.addItem(.separator())
      permissions.addItem(withTitle: "本机检查键鼠和麦克风", action: #selector(checkInput), keyEquivalent: "")
        .target = self
      if #available(macOS 14.0, *) {
        menu.addItem(.separator())
        menu.addItem(withTitle: "检查录屏（仅测试窗口）", action: #selector(checkScreen), keyEquivalent: "")
          .target = self
      }
    #endif
    menu.popUp(positioning: nil, at: .zero, in: scopeButton)
  }

  // Read only the front app name, PID and window ID for the chooser.
  // No pixels or accessibility contents are acquired before the grant.
  static func foregroundChoice() -> (scope: Scope, name: String)? {
    guard let app = NSWorkspace.shared.frontmostApplication,
      let name = app.localizedName, Focus.access(app) != .blocked,
      let id = Capture.frontWindow(app.processIdentifier)?.id
    else { return nil }
    return (.current(app.processIdentifier, id, name), name)
  }

  @objc private func chooseCurrent(_ item: NSMenuItem) {
    guard awaitingGrant, let selected = item.representedObject as? Scope else { return }
    scope = selected
    askToStart(voice: wantsVoice)
  }

  // This shortcut only changes the proposed scope. The separate local
  // grant still checks the exact window ID before capture starts.
  @objc private func chooseBackground() {
    guard #available(macOS 14, *), awaitingGrant, scope == .all else { return }
    scope = Self.foregroundChoice()?.scope ?? .background
    askToStart(voice: wantsVoice)
  }

  private func timings() -> NSMenu {
    let menu = NSMenu()
    for choice in DictationMode.allCases {
      let item = menu.addItem(withTitle: choice.label, action: #selector(selectTiming(_:)), keyEquivalent: "")
      item.target = self
      item.tag = choice.rawValue
      item.state = choice == dictationMode ? .on : .off
    }
    #if LOCAL_FIELD
      if #available(macOS 13.3, *), wantsVoice && controlling && !background {
        menu.addItem(.separator())
        let item = menu.addItem(withTitle: "本机快填当前输入框 · Qwen3.5", action: #selector(toggleFill), keyEquivalent: "")
        item.target = self
        item.state = fastFill ? .on : .off
      }
    #endif
    return menu
  }

  #if LOCAL_FIELD
    @objc private func toggleFill() {
      guard awaitingGrant && wantsVoice && controlling && !background else { return }
      fastFill.toggle()
      onFastFill?(fastFill)
      askToStart(voice: true)
    }
  #endif

  @objc private func chooseTiming() {
    guard awaitingGrant, wantsVoice else { return }
    timings().popUp(positioning: nil, at: .zero, in: timingButton)
  }

  @objc private func chooseDevice() {
    guard awaitingGrant, wantsVoice else { return }
    microphones().popUp(positioning: nil, at: .zero, in: deviceButton)
  }

  @objc private func selectTiming(_ item: NSMenuItem) {
    guard awaitingGrant, let choice = DictationMode(rawValue: item.tag) else { return }
    dictationMode = choice
    askToStart(voice: wantsVoice, issue: voiceHint)
  }

  private var voiceHint: String { "语音 · " + dictationMode.label }

  private func microphones() -> NSMenu {
    let menu = NSMenu()
    func option(_ title: String, _ id: String?) {
      let item = menu.addItem(withTitle: title, action: #selector(selectMic(_:)), keyEquivalent: "")
      item.target = self
      item.representedObject = id
      item.state = deviceID == id ? .on : .off
    }
    option("系统默认", nil)
    let types: [AVCaptureDevice.DeviceType]
    if #available(macOS 14, *) { types = [.microphone, .external] }
    else { types = [.builtInMicrophone, .externalUnknown] }
    for device in AVCaptureDevice.DiscoverySession(
      deviceTypes: types, mediaType: .audio, position: .unspecified
    ).devices {
      option(device.localizedName, device.uniqueID)
    }
    menu.addItem(.separator())
    menu.addItem(withTitle: "本机试说…", action: #selector(offerAudition), keyEquivalent: "")
      .target = self
    return menu
  }

  @objc func offerAudition() {
    guard awaitingGrant else { return }
    input.isEnabled = false
    mic.isEnabled = false
    start.title = "开始试说"
    cancel.title = "返回"
    present(.audition, "本机试说", "用所选麦克风说一句普通话。只在本机显示识别结果，不共享屏幕，不执行指令。最多 10 秒。")
  }

  // A separate recognizer has no access to the control gate or the model
  // pipe. Neither its partials nor its final text can become a command.
  func auditionMicrophone(_ open: (Speech) -> Void) {
    guard checkingMicrophone, audition == nil else { return }
    let source = Speech(InputGate())
    audition = source
    source.deviceID = deviceID
    source.waitForSentence = dictationMode != .live
    start.isEnabled = false
    cancel.title = "停止"
    present(.audition, "正在打开麦克风", "请稍候…")
    source.ready = { [weak self, weak source] in
      guard let self, let source, self.audition === source else { return }
      self.present(.audition, "正在听 · 仅本机", source.deviceName)
    }
    source.level = { [weak self, weak source] level in
      if let source, self?.audition === source { self?.level(level) }
    }
    let done: (String) -> Void = { [weak self, weak source] text in
      guard let self, let source, self.audition === source else { return }
      self.stopAudition()
      self.start.title = "再试一次"
      self.cancel.title = "返回"
      self.present(.audition, "试说结束 · 仅本机", text.isEmpty ? "没有听清，请检查所选麦克风。" : text)
    }
    source.unavailable = done
    source.transcript = { [weak self, weak source] text, _, final in
      guard let self, let source, self.audition === source else { return }
      if final { done(text) }
      else if !text.isEmpty { self.present(.audition, "正在听 · 仅本机", text) }
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 10) {
      done("未收到完整语句。请检查输入设备或换到安静处再试。")
    }
    open(source)
  }

  private func stopAudition() {
    audition?.stop()
    audition = nil
    start.isEnabled = true
    mic.layer?.backgroundColor = NSColor.clear.cgColor
  }

  @objc private func selectMic(_ item: NSMenuItem) {
    guard awaitingGrant else { return }
    deviceID = item.representedObject as? String
    askToStart(voice: wantsVoice, issue: "麦克风 · " + item.title)
  }

  @MainActor @objc private func openPermission(_ item: NSMenuItem) {
    guard showing == .grant, !sharing, let key = item.representedObject as? String else { return }
    DevicePermission(rawValue: key)?.request()
  }

  #if DESKTOP_DEVELOPMENT
    @objc private func checkInput() {
      guard showing == .grant, !sharing else { return }
      starting("正在本机检查键鼠和麦克风")
      Task { @MainActor in
        let result = await InputCheck.run()
        self.stopped(result, title: "输入检查完成")
      }
    }

    @objc private func checkScreen() {
      guard showing == .grant, !sharing else { return }
      starting("正在检查录屏，仅采集本地测试窗口")
      Task { @MainActor in
        let result = await ScreenCheck.run()
        self.stopped(result, title: "录屏检查完成")
      }
    }
  #endif

  @objc private func selectOption(_ item: NSMenuItem) {
    guard showing == .grant, !sharing else { return }
    switch item.tag {
    case -1: scope = .all
    case -2: scope = .window
    case -3: controlling.toggle()
    case -4: scope = .background
    case -5:
      guard scope.pinned != nil else { return }
      appAudio.toggle()
    default:
      guard displays.indices.contains(item.tag) else { return }
      scope = .display(displays[item.tag].id)
    }
    askToStart(voice: wantsVoice)
  }

  func askToStart(voice: Bool, issue: String? = nil) {
    window.makeFirstResponder(nil)
    wantsVoice = voice
    let verb = controlling ? "查看并操作" : "仅查看"
    let area = selection == nil ? scopeName : "所选显示器"
    let title = "允许 Jeeves \(verb)\(background ? "一个后台窗口" : area)" + (voice ? "并听写？" : "？")
    let pictures = windowOnly ? "当前和近期窗口画面" : "画面"
    let privacy = "\(pictures)和指令会发给 \(recipient)。"
    var mode = voice ? "中文听写在本机进行，原始音频不会上传。\n" : ""
    #if LOCAL_FIELD
      if localField {
        mode = "本机听写，不上传语音。Qwen3.5 可先填写当前输入框，Terra 复核结果。\n"
      }
    #endif
    let pick = delayed ? "允许后 3 秒内切到目标窗口。" : ""
    let target: String
    if case .current(_, _, let app) = scope.pinned { target = "已选「\(app)」当前窗口。" } else { target = "" }
    #if LOCAL_SPEECH
      let features = "字幕和音符"
    #else
      let features = "音符"
    #endif
    let audio = appAudio ? "同时听该应用所有窗口的声音。本机提取的\(features)会发给 \(recipient)，不上传原始声音。\n" : ""
    let scopeHint = target + pick + audio + (background ? "画面仅限此窗口和可见控件文字。可使用其他应用，请勿最小化目标窗口。\n" : "")
    let caution = controlling ? "发送、删除、付款等会先问你。" : "Jeeves 只会回答或指给你看。"
    let previous = pending ? "上次操作结果未知，请先在应用中核对。不会自动重做。\n" : ""
    scopeButton.title = scopeName + " "
    backgroundButton.title = controlling ? "后台操作" : "后台查看"
    timingButton.title = dictationMode.label + " "
    start.title = pending ? "已核对并允许" : (appAudio ? "允许含声音" : "允许本次")
    present(.grant, title, previous + (issue.map { $0 + "\n" } ?? "") + mode + scopeHint + privacy + caution)
  }

  @objc func cancelGrant() {
    if checkingMicrophone {
      stopAudition()
      cancel.title = "取消"
      input.isEnabled = true
      mic.isEnabled = true
      askToStart(voice: wantsVoice)
      return
    }
    wantsVoice = false
    present(.none)
    window.makeFirstResponder(input)
  }

  func starting(_ text: String) {
    for button in [start, send, mic] { button.isEnabled = false }
    input.isEnabled = false
    window.makeFirstResponder(nil)
    window.resignKey()
    present(.status, text)
  }

  func started(boundTo app: String? = nil) {
    sharing = true
    boundApp = app
    activity = ProcessInfo.processInfo.beginActivity(
      options: .userInitiatedAllowingIdleSystemSleep, reason: "User-authorized desktop session")
    send.isEnabled = true
    input.isEnabled = true
    mic.isEnabled = true
    window.title = app.map { "后台共享 · " + $0 } ?? "正在共享\(scopeName)"
    if appAudio { window.title += " · 含应用声音" }
    stop.toolTip = "结束共享"
    stop.setAccessibilityLabel("结束共享")
    brand.toolTip = "\(window.title) · \(controlling ? "可操作" : "仅查看")\n\(recipient)"
    if boundApp != nil { note("已锁定，可切换应用") } else { present(.none) }
  }

  @objc func collapse() {
    guard sharing, showing != .review, indicator == nil else { return }
    let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    guard let button = item.button else {
      NSStatusBar.system.removeStatusItem(item)
      return
    }
    indicator = item
    button.target = self
    button.action = #selector(restore)
    updateIndicator()
    window.orderOut(nil)
  }

  private func updateIndicator() {
    guard let button = indicator?.button else { return }
    let note = showing == .answer ? "有回复" : busy ? "执行中" : "共享中"
    button.title = listening ? (repeatSpeech ? "J · 请重说" : "J · 听写") : "J · " + note
    if appAudio { button.title += " ♫" }
    button.toolTip = "Jeeves · \(window.title) · \(note) · 点按展开" + speechTiming
    button.setAccessibilityLabel("展开 Jeeves 控制条")
  }

  @objc func restore() {
    if let indicator { NSStatusBar.system.removeStatusItem(indicator) }
    indicator = nil
    window.orderFrontRegardless()
  }

  func endSession() {
    boundApp = nil
    speechTiming = ""
    if audition != nil { stopAudition() }
    if let indicator { NSStatusBar.system.removeStatusItem(indicator) }
    indicator = nil
    if let activity { ProcessInfo.processInfo.endActivity(activity) }
    activity = nil
  }

  func active(_ text: String) {
    busy = true
    present(.status, text)
  }

  func note(_ text: String, repeatSpeech: Bool = false) {
    busy = false
    present(.status, text, repeatSpeech: repeatSpeech)
  }

  func answer(_ text: String) {
    busy = false
    present(.answer, "", text)
  }

  func stopped(_ text: String, title: String = "已停止共享") {
    restore()
    endSession()
    for button in [send, pause, mic] { button.isEnabled = false }
    input.isEnabled = false
    hear(false)
    sharing = false
    stop.toolTip = "关闭"
    stop.setAccessibilityLabel("关闭")
    window.title = title
    brand.toolTip = window.title
    answer(text)
  }

  func confirm(_ reason: String, _ preview: String) {
    busy = false
    present(.review, reason, preview)
    restore()
  }

  func endReview() {
    guard showing == .review else { return }
    window.makeFirstResponder(nil)
    if window.isKeyWindow { window.resignKey() }
    present(.none)
  }

  func hear(_ enabled: Bool) {
    listening = enabled
    speechTiming = ""
    microphoneHint = "关闭听写 · ⌘D"
    let name = enabled ? microphoneHint : "用语音说 · ⌘D"
    mic.image = symbol(enabled ? "waveform" : "mic", name)
    mic.toolTip = name
    mic.setAccessibilityLabel(name)
    mic.contentTintColor = enabled ? accent : .white
    mic.layer?.backgroundColor = NSColor.clear.cgColor
    clearCaption()
    if enabled {
      window.makeFirstResponder(nil)
      window.resignKey()
    }
    render()
  }

  func receiving(_ name: String) {
    guard listening else { return }
    microphoneHint = (name.isEmpty ? "" : name + "\n") + "关闭听写 · ⌘D"
    mic.toolTip = microphoneHint + speechTiming
  }

  // Local diagnostics only. A duration ends at the first OS submission,
  // which can precede visible changes and the final model response.
  func firstInput(after seconds: TimeInterval, transcribing: TimeInterval) {
    guard listening, seconds.isFinite, transcribing >= 0, transcribing <= seconds else { return }
    speechTiming = String(format: "\n上次说完到首次操作 %.2f 秒，其中听写 %.2f 秒", seconds, transcribing)
    mic.toolTip = microphoneHint + speechTiming
    updateIndicator()
  }

  func level(_ rms: Float) {
    guard listening || audition != nil else { return }
    mic.wantsLayer = true
    mic.layer?.cornerRadius = 16
    mic.layer?.backgroundColor = accent.withAlphaComponent(
      CGFloat(min(0.44, max(0, (log10(max(rms, 0.0001)) + 3.5) / 5)))).cgColor
  }

  func caption(_ text: String) {
    guard listening else { return }
    transcript = text
    voice.toolTip = text
    keyboard.toolTip = "暂停并修改听写文字"
    busy = true
    present(.status)
  }

  func clearCaption() {
    transcript = ""
    voice.toolTip = nil
    keyboard.toolTip = "改用打字 · ⌘D"
  }

  @objc func typeInstead() {
    let heard = transcript
    if listening { onVoice?() }
    if !heard.isEmpty && input.stringValue.isEmpty { input.stringValue = heard }
    present(.none)
    restore()
    window.makeKeyAndOrderFront(nil)
    window.makeFirstResponder(input)
    if !heard.isEmpty { input.selectText(nil) }
  }

  func controlTextDidBeginEditing(_ obj: Notification) {
    editing?()
    if showing == .answer || showing == .status { present(.none) }
  }

  func controlTextDidChange(_ obj: Notification) {
    if showing == .grant { cancelGrant() }
    render()
  }

  func windowWillClose(_ notification: Notification) { exit?() }

  private func present(
    _ next: Sheet, _ heading: String = "", _ message: String = "", repeatSpeech: Bool = false
  ) {
    self.repeatSpeech = repeatSpeech
    showing = next
    if next == .status, let app = boundApp, !heading.isEmpty {
      status = "后台 · \(app.prefix(14)) · " + heading
    } else { status = heading }
    title.stringValue = status
    let style = NSMutableParagraphStyle()
    style.lineSpacing = 3
    body.textStorage?.setAttributedString(
      NSAttributedString(
        string: message,
        attributes: [
          .font: NSFont.systemFont(ofSize: next == .answer ? 14 : 13),
          .foregroundColor: next == .answer ? NSColor.white : quiet,
          .paragraphStyle: style,
        ]))
    render()
    scroll.contentView.scroll(to: .zero)
  }

  // Keep the top edge fixed while the field, caption and decision change
  // size. User drags set the new anchor, including across displays.
  private func render() {
    updateIndicator()
    let compact = listening && showing != .review && showing != .grant
    let speaking = compact && showing == .status
    let showText = compact && !transcript.isEmpty
    let caption = showing == .status && (!compact || (showText && !status.isEmpty))
    let decision = showing == .grant || checkingMicrophone || showing == .review
    let voiceSettings = showing == .grant && wantsVoice
    let hasNote = decision || showing == .answer
    let draft = !input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    let canSend = !compact && draft && !decision && input.isEnabled
    let canStop = busy && !canSend
    let width: CGFloat = 408
    let height: CGFloat = compact ? 40 : 50
    voice.stringValue = showText ? transcript : (speaking && !status.isEmpty ? status : "正在听")
    // Keep the stop and keyboard buttons still as the transcript changes.
    let extra: CGFloat = sharing && showing != .review ? 28 : 0
    let barWidth =
      compact && !busy ? min(width, ceil(voice.intrinsicContentSize.width) + 129 + extra) : width
    let fullWidth = hasNote || caption ? width : barWidth
    let gap: CGFloat = 7
    var infoHeight: CGFloat = 0
    let infoWidth = caption ? min(width, ceil(title.intrinsicContentSize.width) + 42) : width
    if hasNote {
      let content = NSSize(width: infoWidth - 36, height: .greatestFiniteMagnitude)
      let bounds = body.attributedString().boundingRect(
        with: content, options: [.usesLineFragmentOrigin, .usesFontLeading])
      let textHeight = min(158, max(22, ceil(bounds.height) + 5))
      let top: CGFloat = decision ? 43 : 13
      infoHeight = top + textHeight + (decision ? 54 : 12) + (voiceSettings ? 39 : 0)
      scroll.frame = NSRect(x: 18, y: top, width: content.width, height: textHeight)
      body.setFrameSize(NSSize(width: scroll.contentSize.width, height: textHeight))
      body.textContainer?.containerSize = NSSize(
        width: scroll.contentSize.width, height: .greatestFiniteMagnitude)
      body.sizeToFit()
    } else if caption {
      infoHeight = 32
    }
    let total = height + (infoHeight == 0 ? 0 : gap + infoHeight)
    var left = window.frame.midX - fullWidth / 2
    var top = window.frame.maxY
    if let area = window.screen?.visibleFrame {
      left = min(max(left, area.minX), area.maxX - fullWidth)
      top = min(max(top, area.minY + total), area.maxY)
    }
    window.setFrame(
      NSRect(x: round(left), y: round(top - total), width: fullWidth, height: total), display: true)
    bar.frame = NSRect(x: (fullWidth - barWidth) / 2, y: 0, width: barWidth, height: height)
    bar.style(height / 2, active: sharing)
    brand.isHidden = compact
    brand.frame = NSRect(x: 12, y: 10, width: 28, height: 30)
    stop.frame = NSRect(x: barWidth - 35, y: height / 2 - 14, width: 28, height: 28)
    tuck.isHidden = extra == 0
    tuck.frame = NSRect(x: barWidth - 63, y: height / 2 - 14, width: 28, height: 28)
    pause.isHidden = !canStop
    send.isHidden = !canSend
    send.frame = NSRect(x: barWidth - extra - 70, y: height / 2 - 17, width: 34, height: 34)
    pause.frame = send.frame
    let edge = barWidth - extra - (canStop || canSend ? 105 : 70)
    keyboard.isHidden = !compact
    keyboard.frame = NSRect(x: edge, y: height / 2 - 16, width: 32, height: 32)
    mic.frame = NSRect(x: compact ? 7 : edge, y: height / 2 - 16, width: 32, height: 32)
    voice.isHidden = !compact
    voice.frame = NSRect(x: 42, y: height / 2 - 10, width: max(1, edge - 47), height: 21)
    input.isHidden = compact
    input.frame = NSRect(x: 45, y: 13, width: edge - 48, height: 25)
    let next = showing == .status ? "下一步想做什么？" : boundApp.map { "后台 · \($0.prefix(14))" } ?? "下一步想做什么？"
    let prompt = !input.isEnabled ? "Jeeves" : (sharing ? next : "想让我做什么？")
    input.placeholderAttributedString = NSAttributedString(
      string: busy ? "随时补充或改口" : prompt,
      attributes: [.foregroundColor: quiet, .font: NSFont.systemFont(ofSize: 16)])
    sheet.isHidden = infoHeight == 0
    sheet.frame = NSRect(
      x: (fullWidth - infoWidth) / 2, y: height + gap, width: infoWidth, height: infoHeight)
    sheet.style(caption ? 16 : 19)
    title.isHidden = !decision && !caption
    title.alignment = caption ? .center : .left
    title.frame = NSRect(
      x: caption ? 15 : 18, y: caption ? 6 : 14, width: infoWidth - (caption ? 30 : 36), height: 21)
    title.textColor =
      showing == .review ? NSColor(srgbRed: 1, green: 0.83, blue: 0.60, alpha: 1) : .white
    scroll.isHidden = !hasNote
    for button in [start, cancel] { button.isHidden = showing != .grant && !checkingMicrophone }
    scopeButton.isHidden = showing != .grant
    if #available(macOS 14, *) {
      backgroundButton.isHidden = showing != .grant || scope != .all
    } else { backgroundButton.isHidden = true }
    for button in [deviceButton, timingButton, auditionButton] { button.isHidden = !voiceSettings }
    for button in [approve, deny] { button.isHidden = showing != .review }
    let y = infoHeight - 44
    let actionWidth: CGFloat = showing == .grant && pending ? 112 : 90
    start.frame = NSRect(x: infoWidth - actionWidth - 15, y: y, width: actionWidth, height: 30)
    approve.frame = start.frame
    cancel.frame = NSRect(x: start.frame.minX - 70, y: y, width: 62, height: 30)
    deny.frame = cancel.frame
    scopeButton.frame = NSRect(
      x: 17, y: y, width: min(166, scopeButton.intrinsicContentSize.width + 12), height: 30)
    backgroundButton.frame = NSRect(x: 120, y: y, width: 82, height: 30)
    deviceButton.frame = NSRect(x: 17, y: y - 39, width: 97, height: 30)
    timingButton.frame = NSRect(
      x: 130, y: y - 39, width: min(162, timingButton.intrinsicContentSize.width + 12), height: 30)
    auditionButton.frame = NSRect(x: infoWidth - 105, y: y - 39, width: 90, height: 30)
    window.invalidateShadow()
  }

  func mark(_ point: CGPoint?, briefly: Bool = false) {
    marker?.orderOut(nil)
    marker = nil
    guard !background, let p = point else { return }
    let rect = CGRect(
      x: p.x - 17, y: CGDisplayBounds(CGMainDisplayID()).height - p.y - 17, width: 34, height: 34)
    let panel = NSPanel(
      contentRect: rect, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
      defer: false)
    panel.isOpaque = false
    panel.backgroundColor = .clear
    panel.ignoresMouseEvents = true
    panel.level = .screenSaver
    panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
    panel.sharingType = .none
    panel.contentView?.wantsLayer = true
    panel.contentView?.layer?.cornerRadius = 17
    panel.contentView?.layer?.borderWidth = 3
    panel.contentView?.layer?.borderColor = accent.cgColor
    panel.orderFrontRegardless()
    marker = panel
    if briefly {
      DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) { [weak self, weak panel] in
        if let panel, self?.marker === panel { self?.mark(nil) }
      }
    }
  }
}
