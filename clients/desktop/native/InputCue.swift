import AppKit

// A key bound to a changing canvas cannot depend on the old pixels remaining
// identical. Require the original content surface, document and exact grid.
// The AX window, title, focused element and control identity are also checked
// by Proposal. Never use this rule for pointer, text or unconditional keys.
struct CueTarget: Equatable {
  private let role: String
  private let document: String?
  private let identifier: String?
  private let url: String?
  private let bounds: CGRect
  private let width: Int
  private let height: Int

  init?(_ focus: Focus, in scene: Scene) {
    guard scene.windowOnly, let frame = scene.frames.first, frame.rect == focus.bounds,
      frame.requested == nil, focus.binding == nil, focus.access == .interactive,
      let field = focus.field, focus.fieldIn(scene.frames), let rect = geometry(field),
      let role = attribute(field, kAXRoleAttribute) as? String,
      [kAXGroupRole, kAXScrollAreaRole, kAXImageRole, "AXWebArea", "AXCanvas"].contains(role),
      attribute(field, kAXEnabledAttribute) as? Bool != false,
      attribute(field, "AXEditable") as? Bool != true,
      attribute(focus.window, kAXModalAttribute) as? Bool != true else { return nil }
    self.role = role
    document = attribute(focus.window, kAXDocumentAttribute) as? String
    identifier = attribute(field, kAXIdentifierAttribute) as? String
    url = attribute(field, kAXURLAttribute).map { String(describing: $0) }
    bounds = rect
    width = frame.image.width
    height = frame.image.height
  }
}

enum InputCue: Equatable {
  case tones([Int32], transposed: Bool)
  case color(Int, Int, Int32)

  init?(_ raw: Any, key: String, in scene: Scene) {
    guard scene.windowOnly, let frame = scene.frames.first, frame.requested == nil,
      let values = raw as? [Any], let kind = values.first as? String,
      key == "space" || (key.utf8.count == 1 && "abcdefghijklmnopqrstuvwxyz0123456789".contains(key)),
      let numbers = Array(values.dropFirst()) as? [Int] else { return nil }
    switch kind {
    case "tune", "transpose":
      guard (2...12).contains(numbers.count), numbers.allSatisfy({ (28...96).contains($0) })
      else { return nil }
      self = .tones(numbers.map { Int32($0) }, transposed: kind == "transpose")
    case "color":
      guard numbers.count == 3, frame.location(numbers[0], numbers[1]) != nil,
        (0..<360).contains(numbers[2]) else { return nil }
      self = .color(numbers[0], numbers[1], Int32(numbers[2]))
    default: return nil
    }
  }

  var description: String {
    switch self {
    case .tones(let notes, let shift):
      return "听到音符 \(notes) 的最后一个音" + (shift ? "（允许整体移调）" : "")
    case .color(let x, let y, let hue):
      return "像素 (\(x), \(y)) 变为色相 \(hue)° 附近"
    }
  }

  func lit(_ frame: Frame) -> Bool? {
    guard case .color(let x, let y, let hue) = self, frame.location(x, y) != nil,
      let pixel = frame.image.cropping(to: CGRect(x: x, y: y, width: 1, height: 1))
    else { return nil }
    var rgba = [UInt8](repeating: 0, count: 4)
    return rgba.withUnsafeMutableBytes { bytes -> Bool? in
      guard let ctx = CGContext(data: bytes.baseAddress, width: 1, height: 1, bitsPerComponent: 8,
        bytesPerRow: 4, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
      ctx.draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
      return JVColor(Int32(bytes[0]), Int32(bytes[1]), Int32(bytes[2]), hue) != 0
    }
  }
}

// The model proposes each mapping before review. Once approved the watcher
// can select only an index in this immutable list, never an arbitrary key.
struct CuePlan {
  struct Hit {
    let index: Int
    let time: TimeInterval
  }

  // Keep the transition across the readback wait. The very first frame
  // acknowledging a key can already contain the next approved colour.
  // This cursor lives for one review and advances only after a fresh frame.
  @MainActor final class Cursor {
    var prior: (before: Frame, submitted: TimeInterval, readback: Frame)?
  }

  let rules: [(key: String, signal: InputCue)]
  let limit: Int

  func available(fullImage: Bool, audio: Bool) -> Bool {
    rules.allSatisfy { rule in
      switch rule.signal {
      case .color: return fullImage
      case .tones: return audio
      }
    }
  }

  init?(_ args: Object, in scene: Scene) {
    guard let key = args["key"] as? String, let condition = args["cue"],
      let cue = InputCue(condition, key: key, in: scene) else { return nil }
    var choices = [(key, cue)]
    if let count = args["occurrences"] {
      guard let bound = count as? Int, (2...6).contains(bound) else { return nil }
      limit = bound
    } else {
      limit = 1
    }
    if let options = args["other_cues"] {
      guard limit > 1, let rows = options as? [[Any]], (1...2).contains(rows.count) else { return nil }
      for row in rows {
        guard let key = row.first as? String, let signal = InputCue(Array(row.dropFirst()), key: key, in: scene),
          !choices.contains(where: { $0.0 == key || $0.1 == signal }) else { return nil }
        choices.append((key, signal))
      }
    }
    rules = choices
  }

  var description: String {
    let list = rules.map { "\($0.signal.description) → \($0.key)" }.joined(separator: "\n")
    let count = limit > 1 ? "每个新信号按一下，合计最多 \(limit) 次" : "新信号出现时按一次"
    return "\(list)\n确认后 8 秒内，\(count)。按键可能触发应用快捷操作。"
  }
}

extension Control {
  @MainActor func awaitCue(_ plan: CuePlan, for action: Proposal, until deadline: TimeInterval,
    cursor: CuePlan.Cursor?)
    async -> CuePlan.Hit? {
    guard restrictedPID != nil, capture.binding == nil, !partial,
      action.operation == "key", action.reviewReason != nil,
      let current = capture.scene()?.frames.first else { return nil }
    let prior = cursor?.prior
    let armed = prior?.submitted ?? HostTime.now
    let initial: Frame
    if let prior {
      // Never replay a superseded edge. If a newer sample arrived in
      // between, compare it to the readback instead of the pre-key image.
      initial = current.time > prior.readback.time ? prior.readback : prior.before
    } else {
      initial = current
    }
    var seen = initial.time
    var last = plan.rules.map { $0.signal.lit(initial) }
    var observed: (UInt64, Int?)?
    var inspected = HostTime.now
    while gate.current(action.version), !Task.isCancelled, HostTime.now < deadline {
      let revision = (capture.revision, capture.playback?.revision)
      if let observed, observed == revision, HostTime.now - inspected < 0.05 {
        try? await Task.sleep(for: .milliseconds(4))
        continue
      }
      observed = revision
      inspected = HostTime.now
      guard !capture.suspended, motion.scope != nil, let frame = capture.scene()?.frames.first,
        frame.rect == initial.rect, frame.image.width == initial.image.width,
        frame.image.height == initial.image.height, frame.display == 0, frame.requested == nil
      else { return nil }
      var hit: CuePlan.Hit?
      for (index, rule) in plan.rules.enumerated() {
        let time: TimeInterval?
        switch rule.signal {
        case .tones(let notes, let shift):
          guard let playback = capture.playback else { return nil }
          time = playback.notes.match(notes, transposed: shift, after: armed,
            entirePhrase: plan.limit > 1)
        case .color:
          guard frame.time > seen else { continue }
          guard let active = rule.signal.lit(frame), let previous = last[index] else { return nil }
          time = active && !previous && frame.time > armed ? frame.time : nil
          last[index] = active
        }
        if let time, time >= (prior?.readback.time ?? 0) {
          // No priority or guessed order if this sample has two answers.
          guard hit == nil else { return nil }
          hit = CuePlan.Hit(index: index, time: time)
        }
      }
      if let hit { return hit }
      seen = max(seen, frame.time)
      try? await Task.sleep(for: .milliseconds(4))
    }
    return nil
  }
}
