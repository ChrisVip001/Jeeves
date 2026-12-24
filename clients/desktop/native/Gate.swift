import AppKit
import ApplicationServices

struct ControlError: LocalizedError {
  let message: String
  init(_ message: String) { self.message = message }
  var errorDescription: String? { message }
}

// Voice samples and hardware events revoke permission directly, even if the
// main queue, network, or capture side is busy. No grant survives a new version.
final class InputGate {
  private let lock = NSLock()
  private var counter = 0
  private var live = false
  struct DispatchTimes {
    let version: Int
    let first: TimeInterval
    var last: TimeInterval
    var count = 1
  }
  private var submission: DispatchTimes?
  // One physical utterance can issue several revisions. Taking over
  // invalidates the whole utterance, including captions still in flight.
  private var utterance: Int?
  private var listening = false
  private var approval = false
  private var panelRect = CGRect.null
  private var lastEscape: CGEventTimestamp = 0
  private var release: CGEvent?
  private var tap: CFMachPort?
  private var confined: (pid: pid_t, window: CGWindowID)?
  static let signature: Int64 = 0x4A45_4556_4553
  var changed: ((Int, String, Bool) -> Void)?
  var quit: (() -> Void)?

  #if DESKTOP_FIXTURE
    // The drag probe consumes events at the final boundary without
    // moving the user's system pointer, even on the release path.
    var intercepted: [CGEvent]?
    var receiver: Process?
  #endif

  private func deliver(_ event: CGEvent) {
    #if DESKTOP_FIXTURE
      if let receiver {
        if receiver.isRunning { event.postToPid(receiver.processIdentifier) }
        return
      }
      if intercepted != nil { intercepted?.append(event); return }
    #endif
    event.post(tap: .cghidEventTap)
  }

  // Always under lock. Both interruption and successful completion can
  // release a held button, but only one of them may win.
  private func releaseHeld() {
    if let release { deliver(release) }
    release = nil
  }

  func begin(replacing token: Int? = nil, partial: Bool = false) -> Int? {
    lock.lock()
    defer { lock.unlock() }
    if let token, token != utterance { return nil }
    if partial && token == nil { return nil }
    releaseHeld()
    counter += 1
    live = true
    if !partial { utterance = nil }
    approval = false
    return counter
  }

  func checking(_ value: Bool, panel: CGRect = .null) {
    lock.lock()
    approval = value
    panelRect = panel
    lock.unlock()
  }

  func finish(_ id: Int) {
    lock.lock()
    if id == counter { live = false }
    lock.unlock()
  }

  func hearing(_ token: Int) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return utterance == token
  }

  func retract(_ token: Int, final: Bool) -> Int? {
    lock.lock()
    defer { lock.unlock() }
    guard utterance == token else { return nil }
    if final { utterance = nil }
    // A final stop must reach the host even after onset or an earlier
    // retraction already revoked the local grant. It closes the old chain.
    if live || final {
      counter += 1
      live = false
      approval = false
      releaseHeld()
    }
    return counter
  }

  func current(_ id: Int) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return live && counter == id
  }

  // Continuing a still-uncommitted utterance revokes a provisional action
  // immediately, without losing the earlier words or their sample clock.
  func resumeSpeech(_ token: Int) {
    guard let id = retract(token, final: false) else { return }
    DispatchQueue.main.async { self.changed?(id, "正在听，请继续", false) }
  }

  @discardableResult func pause(
    _ reason: String, force: Bool = false, voice: Bool = false, ifCurrent id: Int? = nil
  ) -> Int {
    lock.lock()
    if let id, id != counter || !live {
      let token = counter
      lock.unlock()
      return token
    }
    let broadcast = live || force || utterance != nil
    if broadcast { counter += 1 }
    let token = counter
    utterance = voice ? token : nil
    live = false
    approval = false
    releaseHeld()
    lock.unlock()
    if broadcast {
      DispatchQueue.main.async { self.changed?(token, reason, !voice) }
    }
    return token
  }

  // No hop to another queue between validation and the actual OS call.
  func submit(_ id: Int, _ body: () -> Bool) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    guard live, id == counter else { return false }
    let stamp = HostTime.now
    guard body() else { return false }
    if submission?.version == id {
      submission?.last = stamp
      submission?.count += 1
    } else {
      submission = DispatchTimes(version: id, first: stamp, last: stamp)
    }
    return true
  }

  func takeSubmission(_ id: Int) -> DispatchTimes? {
    lock.lock()
    defer { lock.unlock() }
    guard let stamp = submission, stamp.version == id else { return nil }
    submission = nil
    return stamp
  }

  func post(_ event: CGEvent, version: Int, releaseAfter: CGEvent? = nil,
    triggeredAt: TimeInterval? = nil, cueDeadline: TimeInterval? = nil) -> Bool {
    submit(version) {
      // Even a future action implementation cannot send a global event
      // from a background session.
      guard confined == nil else { return false }
      if let triggeredAt {
        let now = HostTime.now
        guard let cueDeadline, now < cueDeadline, (0...0.2).contains(now - triggeredAt) else {
          return false
        }
      }
      event.setIntegerValueField(.eventSourceUserData, value: Self.signature)
      releaseAfter?.setIntegerValueField(.eventSourceUserData, value: Self.signature)
      if let releaseAfter { release = releaseAfter }
      deliver(event)
      if [.leftMouseUp, .keyUp].contains(event.type) { release = nil }
      return true
    }
  }

  func monitor(bound: BoundWindow? = nil) throws {
    if let bound { confined = (bound.app.processIdentifier, bound.id) }
    let types: [CGEventType] = [
      .mouseMoved, .leftMouseDown, .rightMouseDown, .otherMouseDown,
      .leftMouseDragged, .scrollWheel, .keyDown, .flagsChanged,
    ]
    let mask = types.reduce(CGEventMask(0)) { $0 | (1 << $1.rawValue) }
    guard
      let port = CGEvent.tapCreate(
        tap: .cgSessionEventTap, place: .headInsertEventTap,
        options: .listenOnly, eventsOfInterest: mask,
        callback: { _, type, event, context in
          if let context {
            Unmanaged<InputGate>.fromOpaque(context).takeUnretainedValue().handle(type, event)
          }
          return Unmanaged.passUnretained(event)
        }, userInfo: Unmanaged.passUnretained(self).toOpaque())
    else {
      throw ControlError("无法检测人工接管。请允许输入监控，或选择「只看不操作」。")
    }
    tap = port
    let ready = DispatchSemaphore(value: 0)
    Thread.detachNewThread {
      let source = CFMachPortCreateRunLoopSource(nil, port, 0)
      CFRunLoopAddSource(CFRunLoopGetCurrent(), source, .commonModes)
      CGEvent.tapEnable(tap: port, enable: true)
      ready.signal()
      CFRunLoopRun()
    }
    ready.wait()
    listening = true
  }

  var available: Bool {
    guard let tap else { return false }
    return listening && CGEvent.tapIsEnabled(tap: tap) && CGPreflightListenEventAccess()
      && AXIsProcessTrusted()
  }

  func handle(_ type: CGEventType, _ event: CGEvent) {
    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
      pause("接管监控已失效", force: true)
      DispatchQueue.main.async { self.quit?() }
      return
    }
    if event.getIntegerValueField(.eventSourceUserData) == Self.signature,
      event.getIntegerValueField(.eventSourceUnixProcessID) == Int64(getpid())
    {
      return
    }
    let escape = type == .keyDown && event.getIntegerValueField(.keyboardEventKeycode) == 53
    if escape {
      if lastEscape > 0, event.timestamp >= lastEscape, event.timestamp - lastEscape < 1_000_000_000
      {
        pause("已停止")
        DispatchQueue.main.async { self.quit?() }
        return
      }
      lastEscape = event.timestamp
    }
    lock.lock()
    let confirming = approval
    let inPanel = panelRect.contains(event.location)
    let pointing = utterance != nil && !live
    lock.unlock()
    // Moving to the native confirmation button must not approve or dismiss
    // it. Otherwise manual takeover also cancels unfinished dictation.
    // A pointer can be part of the spoken instruction. No action can
    // dispatch during this interval. A press or drag still takes over.
    if type == .mouseMoved && (confirming || pointing) { return }
    if confirming && inPanel && (type == .leftMouseDown || type == .scrollWheel) { return }
    if !escape, let confined {
      // We never drive the system pointer in this mode. A move across
      // the target need not stop a task, but pressing in that window does.
      if type == .mouseMoved { return }
      let target = event.getIntegerValueField(.eventTargetUnixProcessID)
      let window = event.getIntegerValueField(.mouseEventWindowUnderMousePointerThatCanHandleThisEvent)
      let keyboard = type == .keyDown || type == .flagsChanged
      if !keyboard && window > 0 {
        if window != Int64(confined.window) { return }
      } else if target > 0 {
        if target != Int64(confined.pid) { return }
      } else if keyboard {
        if let front = NSWorkspace.shared.frontmostApplication,
          front.processIdentifier != confined.pid { return }
      } else {
        // A tap can omit both IDs, especially while switching apps.
        // An overlapping foreground editor must not pause the covered
        // document. Ask only who owns the hit. Never read its contents.
        let point = event.location
        let system = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(system, 0.12)
        var hit: AXUIElement?
        var pid: pid_t = 0
        if AXUIElementCopyElementAtPosition(system, Float(point.x), Float(point.y), &hit) == .success,
          let hit, AXUIElementGetPid(hit, &pid) == .success, pid > 0 {
          if pid != confined.pid { return }
        } else if let frame = Capture.frontWindow(confined.pid)?.frame, !frame.contains(point) {
          return
        }
      }
    }
    pause("已由你接管")
  }

  func stop() {
    pause("已停止")
    if let tap { CFMachPortInvalidate(tap) }
    listening = false
  }
}
