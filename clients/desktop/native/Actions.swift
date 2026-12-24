import AppKit
import ApplicationServices
import Carbon.HIToolbox

func attribute(_ element: AXUIElement?, _ key: String) -> CFTypeRef? {
  guard let element else { return nil }
  var value: CFTypeRef?
  guard AXUIElementCopyAttributeValue(element, key as CFString, &value) == .success else {
    return nil
  }
  return value
}

func element(_ parent: AXUIElement?, _ key: String) -> AXUIElement? {
  guard let item = attribute(parent, key), CFGetTypeID(item) == AXUIElementGetTypeID() else {
    return nil
  }
  return (item as! AXUIElement)
}

func same(_ a: AXUIElement?, _ b: AXUIElement?) -> Bool {
  guard let a, let b else { return a == nil && b == nil }
  return CFEqual(a, b)
}

func isSecure(_ item: AXUIElement?) -> Bool {
  (attribute(item, kAXSubroleAttribute) as? String) == kAXSecureTextFieldSubrole
}

func geometry(_ item: AXUIElement?) -> CGRect? {
  guard let pos = attribute(item, kAXPositionAttribute), CFGetTypeID(pos) == AXValueGetTypeID(),
    let size = attribute(item, kAXSizeAttribute), CFGetTypeID(size) == AXValueGetTypeID()
  else { return nil }
  var p = CGPoint.zero
  var s = CGSize.zero
  guard AXValueGetValue(pos as! AXValue, .cgPoint, &p),
    AXValueGetValue(size as! AXValue, .cgSize, &s), s.width > 0, s.height > 0
  else { return nil }
  return CGRect(origin: p, size: s)
}

enum DesktopAccess {
  case blocked, terminalOutput, interactive

  static func policy(bundle: String, path: String?) -> Self {
    if bundle == "com.apple.Terminal", path == "/System/Applications/Utilities/Terminal.app" {
      return .terminalOutput
    }
    let id = bundle.lowercased()
    if id.isEmpty || Capture.protectedApp(id)
      || [
        "terminal", "iterm", "ghostty", "alacritty", "warp", "scripteditor",
        "systempreferences", "systemsettings", "com.jeeves.", "console", "automator",
        "keychain", "ssh", "kitty", "wezterm", "xquartz",
      ].contains(where: id.contains)
    {
      return .blocked
    }
    return .interactive
  }

  func permits(_ operation: String) -> Bool {
    self == .interactive || (self == .terminalOutput && operation == "scroll")
  }
}

// A background grant binds both window-server pixels and an accessibility
// object while the user-selected window is frontmost. A later lookup must
// satisfy both identities. Never acquire a sibling document by PID alone.
struct BoundWindow {
  let app: NSRunningApplication
  let id: CGWindowID
  let window: AXUIElement
  let bounds: CGRect
  let field: AXUIElement?
  private let document: String?

  init?(_ pid: pid_t) {
    guard let focus = Focus(), focus.app.processIdentifier == pid,
      let window = focus.window, let bounds = focus.bounds,
      let front = Capture.frontWindow(pid), front.frame == bounds,
      let windows = attribute(AXUIElementCreateApplication(pid), kAXWindowsAttribute) as? [AXUIElement],
      windows.filter({ geometry($0) == bounds }).count == 1,
      windows.contains(where: { same($0, window) })
    else { return nil }
    app = focus.app
    id = front.id
    self.window = window
    self.bounds = bounds
    field = focus.field
    document = attribute(window, kAXDocumentAttribute) as? String
  }

  var valid: Bool {
    guard !app.isTerminated, !app.isHidden,
      let front = Capture.frontWindow(app.processIdentifier),
      front.id == id, geometry(window) == bounds,
      attribute(window, kAXDocumentAttribute) as? String == document,
      // Stage Manager may present a different rectangle for the thumbnail.
      // AX and the independent stream still use the untransformed window.
      front.frame == bounds || !app.isActive,
      attribute(window, kAXMinimizedAttribute) as? Bool != true,
      (attribute(window, kAXChildrenAttribute) as? [AXUIElement])?.contains(where: {
        attribute($0, kAXRoleAttribute) as? String == kAXSheetRole
      }) == false
    else { return false }
    let process = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(process, 0.12)
    if let active = element(process, kAXFocusedWindowAttribute) { return same(window, active) }
    return (attribute(process, kAXWindowsAttribute) as? [AXUIElement])?.contains {
      same(window, $0)
    } == true
  }
}

struct Focus {
  let binding: BoundWindow?
  let app: NSRunningApplication
  let window: AXUIElement?
  let field: AXUIElement?
  let label: String
  let title: String
  let bounds: CGRect?
  let access: DesktopAccess
  let timestamp = ProcessInfo.processInfo.systemUptime

  init?(_ binding: BoundWindow? = nil) {
    guard binding?.valid != false,
      let current = binding?.app ?? NSWorkspace.shared.frontmostApplication,
      current.processIdentifier != getpid(), !current.isTerminated,
      !Capture.protectedApp(current.bundleIdentifier ?? ""), !IsSecureEventInputEnabled()
    else { return nil }
    self.binding = binding
    app = current
    let process = AXUIElementCreateApplication(current.processIdentifier)
    AXUIElementSetMessagingTimeout(process, 0.12)
    let canRead = AXIsProcessTrusted()
    guard binding == nil || canRead else { return nil }
    window = canRead ? binding?.window ?? element(process, kAXFocusedWindowAttribute) : nil
    field = canRead ? element(process, kAXFocusedUIElementAttribute) ?? binding?.field : nil
    if binding != nil, let field, !same(field, window),
      !same(element(field, kAXWindowAttribute), window) { return nil }
    if isSecure(field) { return nil }
    label = current.localizedName ?? current.bundleIdentifier ?? "App"
    title = attribute(window, kAXTitleAttribute) as? String ?? ""
    bounds = geometry(window)
    access = Self.access(current)
  }

  static func access(_ app: NSRunningApplication) -> DesktopAccess {
    guard let bundle = app.bundleIdentifier, app.activationPolicy == .regular,
      app.processIdentifier != getpid()
    else { return .blocked }
    return DesktopAccess.policy(bundle: bundle, path: app.bundleURL?.path)
  }

  func sameWindow(_ other: Focus) -> Bool {
    app.processIdentifier == other.app.processIdentifier && same(window, other.window)
      && bounds == other.bounds && title == other.title && access == other.access
  }

  // Menu items are owned by the foreground application, but normally
  // have no AXWindow. Verify their ancestry instead of accepting arbitrary
  // windowless controls (including status items and system overlays).
  func inMenuBar(_ item: AXUIElement) -> Bool {
    guard access == .interactive, let role = attribute(item, kAXRoleAttribute) as? String,
      [kAXMenuBarItemRole, kAXMenuItemRole].contains(role),
      let bar = element(AXUIElementCreateApplication(app.processIdentifier), kAXMenuBarAttribute)
    else { return false }
    var current = item
    for _ in 0..<16 {
      guard let parent = element(current, kAXParentAttribute) else { return false }
      if same(parent, bar) { return true }
      guard let kind = attribute(parent, kAXRoleAttribute) as? String,
        [kAXMenuBarItemRole, kAXMenuItemRole, kAXMenuRole].contains(kind)
      else { return false }
      current = parent
    }
    return false
  }

  struct Hit {
    let item: AXUIElement
    var menu = false
    var select: AppDestination?
  }

  func locate(_ p: CGPoint, menus: Bool, apps: [NSRunningApplication] = []) -> Hit? {
    var item: AXUIElement?
    // App-scoped hit testing cannot select an unrelated covering window.
    let system = binding == nil ? AXUIElementCreateSystemWide()
      : AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(system, 0.12)
    var pid: pid_t = 0
    guard AXUIElementCopyElementAtPosition(system, Float(p.x), Float(p.y), &item) == .success,
      let item, !isSecure(item), AXUIElementGetPid(item, &pid) == .success
    else { return nil }
    if let bounds = geometry(item), !bounds.insetBy(dx: -1, dy: -1).contains(p) { return nil }
    if binding == nil, pid == app.processIdentifier, menus, inMenuBar(item) { return Hit(item: item, menu: true) }
    let owner =
      attribute(item, kAXRoleAttribute) as? String == kAXWindowRole
      ? item : element(item, kAXWindowAttribute)
    guard let owner else { return nil }
    if pid == app.processIdentifier, same(window, owner) { return Hit(item: item) }
    guard binding == nil, let other = apps.first(where: { $0.processIdentifier == pid }),
      Focus.access(other) == .interactive,
      attribute(owner, kAXRoleAttribute) as? String == kAXWindowRole,
      geometry(owner)?.contains(p) == true
    else { return nil }
    return Hit(item: item, select: AppDestination(other, window: owner))
  }

  func hit(_ p: CGPoint) -> AXUIElement? {
    locate(p, menus: false)?.item
  }

  func fieldIn(_ frames: [Frame]) -> Bool {
    guard let field, same(window, element(field, kAXWindowAttribute)),
      let rect = geometry(field)
    else { return false }
    return frames.contains { $0.rect.contains(rect) }
  }

  // A blank editor can look identical to an app that is still loading.
  // Report only the focused control's capabilities, never its contents.
  func editableField(in frames: [Frame]) -> Object? {
    var writable = DarwinBoolean(false)
    guard access == .interactive, let field, fieldIn(frames),
      let role = attribute(field, kAXRoleAttribute) as? String, DesktopTarget.fields.contains(role),
      AXUIElementIsAttributeSettable(field, kAXValueAttribute as CFString, &writable) == .success,
      writable.boolValue
    else { return nil }
    var info: Object = ["role": role]
    if role == kAXTextAreaRole && Insertion(field) != nil { info["insert_at_caret"] = true }
    if let count = attribute(field, kAXNumberOfCharactersAttribute) as? Int {
      info["empty"] = count == 0
    }
    return info
  }
}

// Rich editors can include placeholders, formatting marks and other
// controls in AXValue. Never replace that string to insert at the caret.
struct Insertion: Equatable {
  let offset: Int

  init?(_ field: AXUIElement?) {
    var writable = DarwinBoolean(false)
    var range = CFRange()
    guard let field, let value = attribute(field, kAXSelectedTextRangeAttribute),
      CFGetTypeID(value) == AXValueGetTypeID(),
      AXValueGetValue(value as! AXValue, .cfRange, &range), range.length == 0, range.location >= 0,
      AXUIElementIsAttributeSettable(field, kAXSelectedTextAttribute as CFString, &writable)
        == .success,
      writable.boolValue
    else { return nil }
    offset = range.location
  }

  // Some embedded editors acknowledge AXSelectedText without changing
  // their document. Choose the input channel before the single dispatch.
  static func isWebEditor(_ field: AXUIElement) -> Bool {
    guard attribute(field, kAXRoleAttribute) as? String == kAXTextAreaRole else { return false }
    var parent: AXUIElement? = field
    for _ in 0..<24 {
      guard let node = element(parent, kAXParentAttribute) else { return false }
      if attribute(node, kAXRoleAttribute) as? String == "AXWebArea" { return true }
      parent = node
    }
    return false
  }

  static func permitted(_ text: String) -> Bool {
    !text.isEmpty && text.count <= 2048 && !text.contains(where: \.isNewline)
      && text.rangeOfCharacter(from: .controlCharacters) == nil
  }

  static func matches(_ actual: String, after original: String, offset: Int, inserting text: String)
    -> Bool
  {
    let before = original as NSString
    if offset <= before.length,
      before.replacingCharacters(in: NSRange(location: offset, length: 0), with: text) == actual
    {
      return true
    }
    // An empty contenteditable may drop its entire placeholder tree.
    // Only admit an exact readback apart from editor padding.
    let padding = CharacterSet.newlines.union(CharacterSet(charactersIn: "\u{200b}"))
    return original != actual && actual.trimmingCharacters(in: padding) == text
  }
}

struct ResultInfo: Equatable {
  let status: String
  let reason: String
  static func blocked(_ text: String) -> Self { Self(status: "rejected", reason: text) }
  static func read(_ text: String) -> Self { Self(status: "observed", reason: text) }
  static let redrawn = Self.blocked("Window contents changed before dispatch. No input sent.")
  static let changed = Self.blocked("Target, permissions or instruction changed. No action taken.")
  static let posted = Self(
    status: "applied", reason: "Input dispatched. Check the outcome before proceeding.")
  static let unknown = Self(status: "unknown", reason: "Effect not confirmed. Check it manually.")

  // Chromium can acknowledge a write before its accessibility tree updates.
  // Poll the original element only while it still reports the pre-write value.
  // A conflicting edit or lost target is never a reason to write again.
  @MainActor static func confirmText(
    _ text: String, replacing original: String, read: () -> String?
  ) async -> Self {
    let deadline = ContinuousClock.now + .milliseconds(500)
    repeat {
      guard !Task.isCancelled, let actual = read() else { return .unknown }
      if actual == text {
        return Self(status: "applied", reason: "Field value read back and matched.")
      }
      guard actual == original else { return .unknown }
      try? await Task.sleep(nanoseconds: 25_000_000)
    } while ContinuousClock.now < deadline
    return .unknown
  }
}

struct Proposal {
  let request: Object
  let args: Object
  let version: Int
  let operation: String
  let scene: Scene
  let focus: Focus
  let point: CGPoint?
  let end: CGPoint?
  let target: AXUIElement?
  let selection: AppDestination?
  private let menu: Bool
  private let owner: AXUIElement?
  private let control: WindowControl?
  private let afterEdit: Bool
  let editField: AXUIElement?
  let preview: String
  private let identity: DesktopTarget?
  private let destination: AXUIElement?
  private var originalText: String?
  private var insertion: Insertion?
  private(set) var cue: CuePlan?
  var cueLimit: Int { cue?.limit ?? 1 }
  private var cueTarget: CueTarget?
  private var repeatBounds: CGRect?

  var reviewPoint: CGPoint? {
    if let point { return point }
    guard selection == nil, let rect = geometry(editField ?? focus.field) else { return nil }
    return CGPoint(x: rect.midX, y: rect.midY)
  }

  var activity: String {
    if cue != nil { return "正在等待触发条件，最多 8 秒" }
    let label = String((identity?.label ?? "").prefix(25))
    if selection != nil { return "正在" + preview }
    switch operation {
    case "type", "insert": return label.isEmpty ? "正在输入" : "正在填写\(label)"
    case "click": return label.isEmpty ? "正在点击" : "正在点击「\(label)」"
    case "scroll": return "正在滚动页面"
    case "drag": return "正在拖动"
    default: return "正在操作键盘"
    }
  }

  var reviewReason: String? {
    if cue != nil {
      return cueLimit == 1 ? "允许条件满足时按键一次吗？" : "允许每次出现新信号时按键，最多 \(cueLimit) 次吗？"
    }
    let requested = args["confirm"] as? Bool == true ? "模型请求你核对这一步" : nil
    if selection != nil || operation == "scroll" { return requested }
    if operation == "drag" && !same(target, destination) { return "拖放可能移动、覆盖或外发内容" }
    guard let identity else { return "无法确定目标控件的用途" }
    return identity.reviewReason(operation, args: args, original: originalText) ?? requested
  }

  var permitsPartial: Bool {
    guard reviewReason == nil else { return false }
    if let selection { return operation == "activate" && selection.app != nil }
    return operation == "scroll"
      || identity?.permitsPartial(operation, args: args, original: originalText) == true
  }

  var repeatableClick: Bool {
    operation == "click" && identity?.repeatableButton == true && reviewReason == nil
  }

  // AXPress paints the button's pressed/focus state. Only consecutive,
  // explicitly requested native page/zoom presses may keep that highlight.
  // The first press always requires the original pixels.
  mutating func bindRepeat(after previous: Proposal) -> Bool {
    guard repeatableClick, previous.repeatableClick, identity == previous.identity,
      let point, point == previous.point, let owner, same(owner, previous.owner),
      let rect = geometry(owner), rect.contains(point) else { return false }
    repeatBounds = rect
    return true
  }

  var nextBoundField: Bool {
    afterEdit && operation == "type" && reviewReason == nil && control?.bindsText(originalText) == true
  }

  // A short list cannot grant an approval, switch windows, target a
  // transient menu, or dispatch against an as-yet unseen control.
  var sequenceTarget: AXUIElement? {
    guard selection == nil, !menu, reviewReason == nil, point != nil, let owner,
      let identity, same(focus.window, element(owner, kAXWindowAttribute)),
      attribute(owner, kAXEnabledAttribute) as? Bool != false
    else { return nil }
    if operation == "click", [kAXButtonRole, "AXLink", kAXDisclosureTriangleRole, kAXRowRole]
      .contains(identity.role)
    { return owner }
    var writable = DarwinBoolean(false)
    guard operation == "type", same(owner, editField),
      AXUIElementIsAttributeSettable(owner, kAXValueAttribute as CFString, &writable) == .success,
      writable.boolValue
    else { return nil }
    return owner
  }

  func confirmation(_ reason: String) -> (String, String) {
    if operation == "click", identity?.label.isEmpty != false {
      return ("要点击标记的位置吗？", "\(focus.label) · \(focus.title.prefix(64))\n\(reason)。")
    }
    if operation == "click", let label = identity?.label, !label.isEmpty, label.count <= 16,
      !label.contains(where: \.isNewline)
    {
      return ("要点击「\(label)」吗？", "\(focus.label) · \(focus.title.prefix(64))\n\(reason)。")
    }
    return (reason, preview)
  }

  init(
    _ request: Object, _ scene: Scene, _ focus: Focus, allowedApps: [NSRunningApplication],
    wholeDesktop: Bool, controls: [WindowControl] = [], afterEdit: Bool = false
  ) throws {
    guard let args = request["data"] as? Object, let operation = args["op"] as? String,
      let version = request["version"] as? Int
    else { throw ControlError("Missing desktop action.") }
    self.request = request
    self.afterEdit = afterEdit
    self.args = args
    self.scene = scene
    self.focus = focus
    self.version = version
    self.operation = operation
    if args["cue"] != nil || args["occurrences"] != nil || args["other_cues"] != nil {
      guard operation == "key", args["cue"] != nil
      else { throw ControlError("Only a reviewed key can use signal conditions.") }
    }
    let indexed: WindowControl?
    if let index = args["control"] as? Int {
      guard focus.binding != nil, controls.indices.contains(index),
        args["screen"] == nil, controls[index].matches(focus)
      else { throw ControlError("The window control changed. Use a current control index.") }
      indexed = controls[index]
    } else {
      indexed = nil
    }
    if indexed == nil, focus.binding != nil, ["type", "insert"].contains(operation),
      let focused = controls.first(where: { same(focus.field, $0.node) }), !focused.matches(focus)
    {
      throw ControlError("The background text changed. Inspect it again before editing.")
    }
    control = indexed
    if focus.binding != nil, args["screen"] != nil {
      throw ControlError("Use a background control index. No global coordinates are allowed.")
    }
    let point = indexed.map { CGPoint(x: $0.rect.midX, y: $0.rect.midY) } ?? scene.target(args)
    if args["screen"] != nil && point == nil {
      throw ControlError("No target at these coordinates. The focused field was not used.")
    }
    self.point = point
    end = scene.target(args, prefix: "to_")
    let click = operation == "click"
    let hit = indexed.map { Focus.Hit(item: $0.node) } ?? point.flatMap {
      focus.locate(
        $0, menus: click && !scene.windowOnly, apps: click && wholeDesktop ? allowedApps : [])
    }
    target = hit?.item
    menu = hit?.menu == true
    destination = end.flatMap { focus.hit($0) }
    let binding =
      operation == "activate" ? nil : DesktopTarget.resolve(point == nil ? focus.field : target)
    identity = binding?.identity
    owner = binding?.node
    let editable = point == nil ? focus.field : binding?.node
    editField = editable
    if focus.binding != nil && ["key", "drag", "activate"].contains(operation) {
      throw ControlError("Background windows only accept native control actions. No global input or app switching.")
    }
    if operation == "activate" {
      guard wholeDesktop, let name = args["app"] as? String else {
        throw ControlError("Switching apps requires whole-Mac control.")
      }
      guard let selected = AppDestination.find(name, in: allowedApps) else {
        throw ControlError(
          "App not found, ambiguous or restricted. Use an exact installed app name or bundle ID, not a path."
        )
      }
      selection = selected
    } else {
      selection = hit?.select
    }
    if let selection {
      preview = (selection.url == nil ? "切换到 " : "打开 ") + selection.name
      return
    }
    guard focus.access.permits(operation) else {
      throw ControlError("The foreground app restricts this input. Switch to an allowed app first.")
    }
    let name = "\(focus.label) · \(focus.title.prefix(64))"
    switch operation {
    case "type", "insert":
      guard let editable, same(focus.window, element(editable, kAXWindowAttribute)),
        !isSecure(editable), let rect = geometry(editable),
        scene.frames.contains(where: { $0.rect.contains(rect) }),
        let text = args["text"] as? String,
        let role = attribute(editable, kAXRoleAttribute) as? String,
        DesktopTarget.fields.contains(role),
        let original = attribute(editable, kAXValueAttribute) as? String
      else {
        throw ControlError("No editable field in focus. Click the visible input field first.")
      }
      originalText = original
      if operation == "insert" {
        guard point == nil, Insertion.permitted(text), let caret = Insertion(editable),
          caret.offset <= original.utf16.count
        else {
          throw ControlError("Insert needs a caret with no selected text and a single line.")
        }
        insertion = caret
        preview = "\(name)\n在当前光标处插入\n\(text)"
        return
      }
      let label = String((identity?.label ?? "").prefix(40))
      preview = "\(name)\n替换文本框「\(label)」的全部内容（\(original.count) 个字符）为\n\(text)"
    case "key":
      guard focus.fieldIn(scene.frames), let key = args["key"] as? String else {
        throw ControlError(
          "No focused control in the shared window. Focus a visible control first.")
      }
      if key == "return", let role = attribute(focus.field, kAXRoleAttribute) as? String,
        DesktopTarget.fields.contains(role)
      {
        guard let value = attribute(focus.field, kAXValueAttribute) as? String else {
          throw ControlError(
            "Cannot verify the focused field before Return. Use the visible control.")
        }
        originalText = value
      }
      if args["cue"] != nil {
        guard point == nil, let surface = CueTarget(focus, in: scene),
          let cue = CuePlan(args, in: scene) else {
          throw ControlError("Cue needs an active, non-editable target in a single live window.")
        }
        self.cue = cue
        cueTarget = surface
        preview = "\(name)\n\(cue.description)"
      } else {
        preview = "\(name)\n" + (key == "return" ? "在当前控件按回车" : "按键 \(key)")
      }
    case "click", "scroll", "drag":
      guard let point else {
        throw ControlError(
          "Point outside the current screen. Use the screen image pixel coordinates.")
      }
      guard let target else {
        throw ControlError(
          "No accessible control here in the shared window. Check the foreground app and the new view."
        )
      }
      if operation == "click" && attribute(owner ?? target, kAXEnabledAttribute) as? Bool == false {
        throw ControlError("This control is disabled. No click sent.")
      }
      if operation == "click", identity == nil,
        attribute(target, kAXRoleAttribute) as? String == kAXGroupRole,
        focus.editableField(in: scene.frames) != nil, geometry(focus.field)?.contains(point) == true
      {
        throw ControlError(
          "An editor is already focused at this location. Use insert at the caret or type to replace. Nothing clicked."
        )
      }
      let label = String((identity?.label ?? "").prefix(80))
      let coords = "\(Int(point.x)), \(Int(point.y))"
      if operation == "drag" {
        guard let end, destination != nil else {
          throw ControlError("Drag outside the focused window.")
        }
        preview = "\(name)\n拖动 \(label)  从 \(coords) 到 \(Int(end.x)), \(Int(end.y))"
      } else if operation == "scroll" {
        if focus.binding != nil && identity?.role != kAXScrollAreaRole {
          throw ControlError("Use the control of a scrollable AXScrollArea.")
        }
        preview = "\(name)\n滚动 \(args["dy"] as? Int ?? 0) 行 · \(coords)"
      } else {
        preview = "\(name)\n" + (label.isEmpty ? "点击屏幕上标记的位置" : "点击「\(label)」")
      }
    default: throw ControlError("Unknown desktop action.")
    }
  }

  func rejection(_ latest: Scene, _ gate: InputGate) -> ResultInfo? {
    guard gate.current(version), gate.available, let now = Focus(focus.binding),
      ProcessInfo.processInfo.systemUptime - focus.timestamp < 60,
      scene.frames.count == latest.frames.count
    else { return .changed }
    guard focus.sameWindow(now) else {
      return .blocked("Foreground app or window changed. No input sent. Inspect the new view.")
    }
    if let selection {
      guard selection.available else {
        return .blocked("Selected application or window is no longer available.")
      }
      if let p = point, let app = selection.app {
        guard let hit = now.locate(p, menus: false, apps: [app]),
          same(hit.select?.window, selection.window),
          hit.select?.app?.processIdentifier == app.processIdentifier,
          scene.matches(latest, at: p)
        else { return .blocked("The visible part of the other window moved. Nothing clicked.") }
      }
      return nil
    }
    guard focus.access.permits(operation), menu || (now.window != nil && now.bounds != nil) else {
      return .blocked("No eligible focused window. Use an application menu or switch apps.")
    }
    // After the first entry in a form, other fields have necessarily
    // changed. Check the target field's pixels and value, not the entire
    // form. Never map an AX rectangle into a projected thumbnail. Only the
    // same labelled field, complete old value and control identity can
    // authorize a routine replacement there. Keep full checks for reviews.
    let local = (operation == "scroll" || operation == "click") && reviewReason == nil
    let boundEdit = nextBoundField
    let projected = scene.frames.first?.requested != nil || latest.frames.first?.requested != nil
    if let cueTarget {
      guard cue != nil, operation == "key", same(focus.field, now.field),
        cueTarget == CueTarget(now, in: latest) else { return .changed }
    } else if !local && !(boundEdit && projected) {
      guard point != nil && operation == "type" || same(focus.field, now.field) else {
        return .blocked("Input focus changed. No input sent.")
      }
      let edit = originalText != nil && reviewReason == nil
      guard let bounds = edit && (focus.binding == nil || boundEdit) ? geometry(editField) : now.bounds,
        zip(scene.frames, latest.frames).allSatisfy({
          $0.sameWindow(as: $1, in: bounds, editing: edit)
        })
      else { return .redrawn }
    }
    if let control {
      guard control.matches(now), control.identity == identity,
        originalText == nil || attribute(control.node, kAXValueAttribute) as? String == originalText
      else { return .changed }
      return nil
    }
    guard let p = point else {
      guard now.fieldIn(latest.frames), DesktopTarget.read(now.field) == identity,
        originalText == nil || attribute(now.field, kAXValueAttribute) as? String == originalText,
        insertion == nil || Insertion(now.field) == insertion
      else {
        return .blocked("The focused control changed. No input sent.")
      }
      return nil
    }
    guard let hit = now.locate(p, menus: menu), hit.menu == menu else { return .redrawn }
    let binding = DesktopTarget.resolve(hit.item)
    guard same(owner, binding?.node), binding?.identity == identity,
      originalText == nil || attribute(owner, kAXValueAttribute) as? String == originalText,
      operation != "click" || attribute(owner ?? hit.item, kAXEnabledAttribute) as? Bool != false
    else { return .blocked("Control identity or availability changed. No input sent.") }
    // A title, heading and image can all resolve to the same link.
    // Keep the original pixels and bound URL even if the leaf changes.
    let sameLink =
      local && operation == "click" && identity?.role == "AXLink"
      && identity?.url != nil && geometry(owner)?.contains(p) == true
    guard sameLink || same(target, hit.item) else { return .redrawn }
    if let repeatBounds {
      guard repeatableClick, geometry(owner) == repeatBounds,
        attribute(owner, kAXEnabledAttribute) as? Bool == true else { return .changed }
    } else if !scene.matches(latest, at: p) { return .redrawn }
    if let end, !same(destination, now.hit(end)) || !scene.matches(latest, at: end) {
      return .changed
    }
    return nil
  }

  @MainActor func perform(_ gate: InputGate, trigger: CuePlan.Hit? = nil,
    cueDeadline: TimeInterval? = nil, cueScene: Scene? = nil) async -> ResultInfo {
    guard (cue == nil) == (trigger == nil) else { return .changed }
    if let selection { return await selection.perform(gate, version: version) }
    if operation == "scroll", focus.access.permits(operation) { return await scroll(gate) }
    guard focus.access == .interactive else { return .changed }
    if originalText != nil, let field = editField, let text = args["text"] as? String {
      let key = insertion == nil ? kAXValueAttribute : kAXSelectedTextAttribute
      var writable = DarwinBoolean(false)
      guard AXUIElementIsAttributeSettable(field, key as CFString, &writable) == .success,
        writable.boolValue
      else { return .blocked("The focused text field is read-only.") }
      AXUIElementSetMessagingTimeout(field, 0.12)
      // The field can change before the compositor supplies a new frame.
      // The old text stays local and lives only for the pending preview.
      guard let originalText, attribute(field, kAXValueAttribute) as? String == originalText,
        insertion == nil || Insertion(field) == insertion
      else { return .changed }
      if insertion != nil && Insertion.isWebEditor(field) {
        guard focus.binding == nil else {
          return .blocked("This editor requires keyboard input. No typing into other apps.")
        }
        let units = Array(text.utf16)
        guard units.count <= 20 else {
          return .blocked("Use at most 20 UTF-16 units for a single editor insert.")
        }
        guard let down = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true),
          let up = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: false)
        else { return .changed }
        for event in [down, up] {
          event.flags = []
          event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
        }
        guard let now = Focus(), focus.sameWindow(now), same(field, now.field),
          Insertion(field) == insertion,
          attribute(field, kAXValueAttribute) as? String == originalText,
          gate.post(down, version: version, releaseAfter: up)
        else { return .changed }
        guard gate.post(up, version: version) else { return .unknown }
      } else {
        var result: AXError = .failure
        guard
          gate.submit(
            version,
            {
              result = AXUIElementSetAttributeValue(field, key as CFString, text as CFString)
              return true
            })
        else { return .changed }
        // An AX request may time out after the editor has already
        // accepted it. Confirm by reading that same field, never by
        // posting a second write. An unchanged value proves nothing.
        guard result == .success || (result == .cannotComplete && originalText != text)
        else { return .unknown }
      }
      return await ResultInfo.confirmText(text, replacing: originalText) {
        guard gate.current(version), !focus.app.isTerminated,
          same(focus.window, element(field, kAXWindowAttribute))
        else { return nil }
        guard let actual = attribute(field, kAXValueAttribute) as? String else { return nil }
        if let insertion {
          if Insertion.matches(
            actual, after: originalText, offset: insertion.offset, inserting: text)
          {
            return text
          }
          if actual == text { return nil }
        }
        return actual
      }
    }
    if operation == "key", focus.binding == nil, var key = args["key"] as? String {
      if let trigger {
        guard let cue, cue.rules.indices.contains(trigger.index) else { return .changed }
        key = cue.rules[trigger.index].key
      }
      let codes: [String: CGKeyCode] = [
        "tab": 48, "return": 36, "escape": 53, "left": 123, "right": 124, "up": 126, "down": 125,
        "delete": 51, "space": 49,
        "0": 29, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28,
        "9": 25, "a": 0, "b": 11, "c": 8, "d": 2, "e": 14, "f": 3, "g": 5, "h": 4, "i": 34,
        "j": 38, "k": 40, "l": 37, "m": 46, "n": 45, "o": 31, "p": 35, "q": 12, "r": 15,
        "s": 1, "t": 17, "u": 32, "v": 9, "w": 13, "x": 7, "y": 16, "z": 6,
      ]
      guard let code = codes[key],
        let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true),
        let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)
      else { return .changed }
      down.flags = []
      up.flags = []
      if let trigger, let cue {
        // Run the full AX and window check once, immediately before posting.
        // No suspension or user-interface work between validation and input.
        guard let cueScene, let frame = cueScene.frames.first, cueTarget != nil else { return .changed }
        if let issue = rejection(cueScene, gate) { return issue }
        let signal = cue.rules[trigger.index].signal
        if case .color = signal, signal.lit(frame) != true {
          return .blocked("The color already changed. No key sent.")
        }
      } else {
        guard let now = Focus(), focus.sameWindow(now), same(focus.field, now.field),
          originalText == nil || attribute(now.field, kAXValueAttribute) as? String == originalText
        else { return .changed }
      }
      guard gate.post(down, version: version, releaseAfter: up, triggeredAt: trigger?.time,
        cueDeadline: cueDeadline) else {
        return .changed
      }
      return gate.post(up, version: version) ? .posted : .unknown
    }
    guard let p = point else { return .changed }
    // A web page may register one press handler for its entire content.
    // The group is still relevant to risk and identity checks, but pressing
    // its center loses the user's intended location inside the group.
    if operation == "click", let target = owner, let role = identity?.role,
      menu || control != nil || [kAXButtonRole, "AXLink"].contains(role)
    {
      AXUIElementSetMessagingTimeout(target, 0.12)
      var result: AXError = .failure
      guard
        gate.submit(
          version,
          {
            result = AXUIElementPerformAction(target, kAXPressAction as CFString)
            return true
          })
      else { return .changed }
      if result == .success { return .posted }
      if menu || result != .actionUnsupported { return .unknown }
      if repeatBounds != nil {
        return .blocked("Repeated navigation requires a native button. No pointer event sent.")
      }
    }
    guard focus.binding == nil else {
      return .blocked("This control has no supported background action. No mouse or key event sent.")
    }
    guard ["click", "drag"].contains(operation),
      let down = mouse(.leftMouseDown, p), let up = mouse(.leftMouseUp, p),
      gate.post(down, version: version, releaseAfter: up)
    else { return .changed }
    if let end { return await drag(gate, from: p, to: end) }
    return gate.post(up, version: version) ? .posted : .unknown
  }

  func mouse(_ type: CGEventType, _ p: CGPoint) -> CGEvent? {
    let event = CGEvent(
      mouseEventSource: nil, mouseType: type, mouseCursorPosition: p, mouseButton: .left)
    event?.flags = []
    event?.setIntegerValueField(.mouseEventClickState, value: 1)
    return event
  }
}

extension Scene {
  var windowOnly: Bool { frames.count == 1 && frames.first?.display == 0 }

  func matches(_ other: Scene, at p: CGPoint) -> Bool {
    guard let i = frames.firstIndex(where: { $0.rect.contains(p) }),
      other.frames.indices.contains(i)
    else { return false }
    return frames[i].matches(other.frames[i], at: p)
  }

  func target(_ data: Object, prefix: String = "") -> CGPoint? {
    guard let index = data["screen"] as? Int, frames.indices.contains(index),
      let x = data[prefix + "x"] as? Int, let y = data[prefix + "y"] as? Int
    else { return nil }
    return frames[index].location(x, y)
  }
}
