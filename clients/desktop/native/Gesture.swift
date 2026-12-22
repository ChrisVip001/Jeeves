import AppKit
import ApplicationServices

// A gesture is one bounded decision. Pace against a monotonic clock
// instead of accumulating per-event AX latency. Do not fire a burst of
// catch-up events if a target becomes unresponsive.
struct GesturePace {
  let ms: Int
  let count: Int
  private let origin = ContinuousClock.now

  init(duration: Int, lines: Int? = nil) {
    ms = max(0, min(duration, 2500))
    let intervals = ms / 16
    count = lines.map { min(abs($0), intervals + 1) } ?? max(1, intervals)
  }

  func wait(_ index: Int, fromRest: Bool = false) async -> Bool {
    let delay = fromRest ? ms * index / count : ms * (index - 1) / max(1, count - 1)
    let deadline = origin + .milliseconds(delay)
    do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return false }
    return !Task.isCancelled && ContinuousClock.now - deadline < .milliseconds(150)
  }
}

// Only an actual scroll area's associated AX scrollbar can receive
// background input. Compute displacement from the current document extent.
// The only permitted Terminal action uses a measured text cell, even if
// the terminal is in a background grant.
private struct ScrollTrack {
  let bar: AXUIElement
  let position: Double
  let increment: Double

  init?(_ focus: Focus, at point: CGPoint, area: AXUIElement?) {
    let pane: AXUIElement
    let document: AXUIElement
    var line: CGFloat = 16
    if focus.access == .terminalOutput {
      var range = CFRange(location: 0, length: 1)
      var raw: CFTypeRef?
      var cell = CGRect.zero
      guard let field = focus.field, attribute(field, kAXRoleAttribute) as? String == kAXTextAreaRole,
        same(focus.window, element(field, kAXWindowAttribute)),
        let parent = element(field, kAXParentAttribute),
        area == nil || same(parent, area),
        let span = AXValueCreate(.cfRange, &range),
        AXUIElementCopyParameterizedAttributeValue(
          field, kAXBoundsForRangeParameterizedAttribute as CFString, span, &raw) == .success,
        let raw, CFGetTypeID(raw) == AXValueGetTypeID(),
        AXValueGetValue(raw as! AXValue, .cgRect, &cell), cell.height > 0
      else { return nil }
      pane = parent
      document = field
      line = cell.height
    } else {
      guard focus.binding != nil, let area,
        let contents = attribute(area, kAXContentsAttribute) as? [AXUIElement],
        contents.count == 1, let content = contents.first
      else { return nil }
      document = content
      pane = area
    }
    var writable = DarwinBoolean(false)
    guard attribute(pane, kAXRoleAttribute) as? String == kAXScrollAreaRole,
      same(focus.window, element(pane, kAXWindowAttribute)),
      let bar = element(pane, kAXVerticalScrollBarAttribute),
      attribute(bar, kAXRoleAttribute) as? String == kAXScrollBarRole,
      same(focus.window, element(bar, kAXWindowAttribute)),
      AXUIElementIsAttributeSettable(bar, kAXValueAttribute as CFString, &writable) == .success,
      writable.boolValue,
      let position = attribute(bar, kAXValueAttribute) as? Double, (0...1).contains(position),
      let view = geometry(pane), view.contains(point), let full = geometry(document),
      full.height > view.height
    else { return nil }
    AXUIElementSetMessagingTimeout(bar, 0.12)
    self.bar = bar
    self.position = position
    increment = Double(line / (full.height - view.height))
  }

  func move(_ lines: Int, gate: InputGate, version: Int) -> ResultInfo {
    let target = min(1, max(0, position - Double(lines) * increment))
    guard target != position else { return .blocked("Already at the scroll boundary.") }
    var result: AXError = .failure
    guard gate.submit(version, {
      result = AXUIElementSetAttributeValue(bar, kAXValueAttribute as CFString, NSNumber(value: target))
      return true
    }) else { return .changed }
    return result == .success ? .posted : .unknown
  }
}

extension Proposal {
  @MainActor func scroll(_ gate: InputGate) async -> ResultInfo {
    guard let point, let lines = args["dy"] as? Int, (-60...60).contains(lines), lines != 0
    else { return .changed }
    let native = focus.binding != nil || focus.access == .terminalOutput
    let area = focus.binding == nil ? nil : target
    let pace = GesturePace(duration: args["duration_ms"] as? Int ?? (abs(lines) > 12 ? 240 : 0),
                            lines: lines)
    var completed = 0
    var original: AXUIElement?
    func stopped(_ issue: ResultInfo) -> ResultInfo {
      if completed == 0 || issue == .unknown { return issue }
      return ResultInfo(status: "applied",
        reason: "Sent \(completed) of \(lines) scroll lines. Stopped. Check the current position.")
    }
    for i in 1...pace.count {
      let next = lines * i / pace.count
      guard await pace.wait(i), gate.current(version), gate.available, let now = Focus(focus.binding),
        focus.sameWindow(now) else { return stopped(.changed) }
      if native {
        guard let track = ScrollTrack(now, at: point, area: area),
          original == nil || same(track.bar, original)
        else { return stopped(.blocked("No matching writable native scroll area here.")) }
        original = track.bar
        let result = track.move(next - completed, gate: gate, version: version)
        guard result == .posted else { return stopped(result) }
      } else {
        guard now.hit(point) != nil,
          let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1,
            wheel1: Int32(next - completed), wheel2: 0, wheel3: 0)
        else { return stopped(.changed) }
        event.location = point
        event.flags = []
        guard gate.post(event, version: version) else { return stopped(.changed) }
      }
      completed = next
    }
    return .posted
  }

  @MainActor func drag(_ gate: InputGate, from p: CGPoint, to end: CGPoint)
    async -> ResultInfo
  {
    let pace = GesturePace(duration: args["duration_ms"] as? Int ?? 216)
    for i in 1...pace.count {
      let fraction = CGFloat(i) / CGFloat(pace.count)
      let position = CGPoint(x: p.x + (end.x - p.x) * fraction, y: p.y + (end.y - p.y) * fraction)
      guard await pace.wait(i, fromRest: true), gate.current(version), gate.available,
        let now = Focus(), focus.sameWindow(now), now.hit(position) != nil,
        let event = mouse(.leftMouseDragged, position), gate.post(event, version: version)
      else {
        gate.pause("拖动已中止", ifCurrent: version)
        return .unknown
      }
    }
    // The gate owns the original release at the start point. A voice or
    // HID interruption can post it concurrently, so never mutate it here.
    guard let up = mouse(.leftMouseUp, end), gate.post(up, version: version) else {
      gate.pause("拖动已中止", ifCurrent: version)
      return .unknown
    }
    return .posted
  }
}
