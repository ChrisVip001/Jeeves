import AppKit
import CoreImage
import CoreMedia
import ScreenCaptureKit

typealias Object = [String: Any]

// ScreenCaptureKit's displayTime is mach_absolute_time, not wall time or
// the time an image finishes converting on the worker.
enum HostTime {
  static var now: TimeInterval { CMClockGetTime(CMClockGetHostTimeClock()).seconds }
  static func sample(_ ticks: UInt64?, received: TimeInterval) -> TimeInterval {
    guard let ticks, ticks > 0 else { return 0 }
    let t = CMClockMakeHostTimeFromSystemUnits(ticks).seconds
    return t.isFinite && t > 0 && t <= received ? t : 0
  }
}

struct Frame {
  let display: CGDirectDisplayID
  let rect: CGRect  // Quartz global points. Origin may be negative.
  let image: CGImage
  let time: TimeInterval
  var received: TimeInterval = HostTime.now
  var sequence: UInt64 = 0
  // A still image has no display timestamp. Store the start of the
  // individual request separately as a conservative freshness boundary.
  var requested: TimeInterval?

  func location(_ x: Int, _ y: Int) -> CGPoint? {
    guard x >= 0, y >= 0, x < image.width, y < image.height else { return nil }
    return CGPoint(
      x: rect.minX + (CGFloat(x) + 0.5) * rect.width / CGFloat(image.width),
      y: rect.minY + (CGFloat(y) + 0.5) * rect.height / CGFloat(image.height))
  }

  func pixels(_ p: CGPoint) -> [Int] {
    [
      Int((p.x - rect.minX) * CGFloat(image.width) / rect.width),
      Int((p.y - rect.minY) * CGFloat(image.height) / rect.height),
    ]
  }

  func describe(_ index: Int) -> Object {
    var info: Object = [
      "screen": index, "width": image.width, "height": image.height,
      "origin": [Int(rect.minX), Int(rect.minY)], "time_ms": Int(time * 1000),
      "received_ms": Int(received * 1000), "sequence": sequence,
    ]
    if let requested { info["still_requested_ms"] = Int(requested * 1000) }
    return info
  }

  func jpeg() -> String? {
    let bitmap = NSBitmapImageRep(cgImage: image)
    guard let data = bitmap.representation(using: .jpeg, properties: [.compressionFactor: 0.79])
    else { return nil }
    return "data:image/jpeg;base64," + data.base64EncodedString()
  }

  // Draw a detached copy. A crop of the source can retain the entire
  // capture surface long after the corresponding frame is superseded.
  func preview(longest: Int) -> Frame? {
    guard longest > 0 else { return nil }
    let scale = min(1, Double(longest) / Double(max(image.width, image.height)))
    let w = max(1, Int(Double(image.width) * scale))
    let h = max(1, Int(Double(image.height) * scale))
    guard
      let ctx = CGContext(
        data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    else { return nil }
    ctx.interpolationQuality = .high
    ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
    guard let copy = ctx.makeImage() else { return nil }
    return Frame(
      display: display, rect: rect, image: copy, time: time,
      received: received, sequence: sequence, requested: requested)
  }

  // Include the rest of the foreground window in the check. For example,
  // the recipient can change while a nearby button remains identical.
  func sameWindow(as other: Frame, in window: CGRect, editing: Bool = false) -> Bool {
    guard rect == other.rect, display == other.display else { return false }
    let visible = rect.intersection(window)
    if visible.isNull || image === other.image { return true }
    let first = pixels(visible.origin)
    let last = pixels(CGPoint(x: visible.maxX, y: visible.maxY))
    let region = CGRect(
      x: first[0], y: first[1], width: last[0] - first[0], height: last[1] - first[1])
    let width = min(640, Int(region.width))
    let height = min(480, Int(region.height))
    guard width > 0, height > 0 else { return false }
    func preview(_ image: CGImage) -> [UInt8]? {
      guard let crop = image.cropping(to: region) else { return nil }
      var data = [UInt8](repeating: 0, count: width * height)
      return data.withUnsafeMutableBytes { raw -> [UInt8]? in
        guard
          let ctx = CGContext(
            data: raw.baseAddress, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0)
        else { return nil }
        ctx.draw(crop, in: CGRect(x: 0, y: 0, width: width, height: height))
        return Array(raw)
      }
    }
    guard let a = preview(image), let b = preview(other.image) else { return false }
    var left = width
    var right = -1
    var top = height
    var bottom = -1
    var count = 0
    for i in a.indices where abs(Int(a[i]) - Int(b[i])) > 12 {
      left = min(left, i % width)
      right = max(right, i % width)
      if right - left > (editing ? 3 : 2) { return false }
      top = min(top, i / width)
      bottom = max(bottom, i / width)
      count += 1
    }
    // AppKit's blinking caret reaches four columns on a Retina field.
    // Only allow this extra column for a solid vertical stroke in an
    // ordinary edit whose AX identity and entire value are also rechecked.
    let span = bottom - top + 1
    return right - left <= 2 || (span >= 8 && count >= 3 * span)
  }

  // Never consume a stale pixel target just because its window still exists.
  func matches(_ other: Frame, at p: CGPoint) -> Bool {
    guard rect == other.rect, display == other.display, image.width == other.image.width,
      image.height == other.image.height
    else { return false }
    if image === other.image { return true }
    let xy = pixels(p)
    let area = CGRect(x: xy[0] - 20, y: xy[1] - 12, width: 41, height: 25)
      .intersection(CGRect(x: 0, y: 0, width: image.width, height: image.height))
    // Normalize row stride. A cropped CGImage may still reference the full surface.
    func bytes(_ source: CGImage) -> [UInt8]? {
      guard let crop = source.cropping(to: area) else { return nil }
      var buffer = [UInt8](repeating: 0, count: crop.width * crop.height * 4)
      return buffer.withUnsafeMutableBytes { raw -> [UInt8]? in
        guard
          let ctx = CGContext(
            data: raw.baseAddress, width: crop.width, height: crop.height,
            bitsPerComponent: 8, bytesPerRow: crop.width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        ctx.draw(crop, in: CGRect(origin: .zero, size: area.size))
        return Array(raw)
      }
    }
    guard let before = bytes(image), let after = bytes(other.image) else { return false }
    return before == after
  }
}

struct Scene {
  let frames: [Frame]
  let pointer: CGPoint
  let time = HostTime.now

  // A secondary display playing video cannot acknowledge an input on the first.
  func targetDisplay(at point: CGPoint?, window: CGRect?) -> CGDirectDisplayID? {
    if let point { return frames.first { $0.rect.contains(point) }?.display }
    guard let window else { return frames.count == 1 ? frames.first?.display : nil }
    return visiblePart(window)?.0.display
  }

  var info: Object {
    var note: Object = [
      "screens": frames.enumerated().map { $1.describe($0) }, "time_ms": Int(time * 1000),
    ]
    if let i = frames.firstIndex(where: { $0.rect.contains(pointer) }) {
      note["pointer"] = ["screen": i, "xy": frames[i].pixels(pointer)]
    }
    return note
  }

  private func visiblePart(_ bounds: CGRect) -> (Frame, CGRect)? {
    frames.compactMap { frame -> (Frame, CGRect)? in
      let area = frame.rect.intersection(bounds)
      return area.isEmpty ? nil : (frame, area)
    }.max {
      $0.1.width * $0.1.height < $1.1.width * $1.1.height
    }
  }

  // Reuse only the visible part of the source window from the observation
  // that led to a switch. Do not capture an app again in the background.
  func windowCrop(_ bounds: CGRect) -> Frame? {
    guard let (frame, rect) = visiblePart(bounds) else { return nil }
    let start = frame.pixels(rect.origin)
    let end = frame.pixels(CGPoint(x: rect.maxX, y: rect.maxY))
    let crop = CGRect(x: start[0], y: start[1], width: end[0] - start[0], height: end[1] - start[1])
    guard !crop.isEmpty, let image = frame.image.cropping(to: crop) else { return nil }
    return Frame(
      display: frame.display, rect: rect, image: image, time: frame.time,
      received: frame.received, sequence: frame.sequence)
  }
}

struct Readback {
  let submitted: TimeInterval
  let display: CGDirectDisplayID?
  var switchTo: String?

  // Stage Manager may show a thumbnail after activation. Check the
  // compositor against AX on every retry, including after a wait action.
  static func destination(in scene: Scene, desired: CGRect?, visible: CGRect?) -> CGDirectDisplayID?
  {
    guard let desired, let visible, abs(visible.minX - desired.minX) <= 2,
      abs(visible.minY - desired.minY) <= 2, abs(visible.width - desired.width) <= 2,
      abs(visible.height - desired.height) <= 2
    else { return nil }
    return scene.targetDisplay(at: nil, window: desired)
  }

  func newer(in scene: Scene) -> Frame? {
    let target: CGDirectDisplayID?
    if let switchTo {
      guard let front = Focus(), front.app.bundleIdentifier == switchTo else { return nil }
      target = Self.destination(
        in: scene, desired: front.bounds,
        visible: Capture.frontWindow(front.app.processIdentifier)?.frame)
    } else {
      target = display
    }
    return scene.frames.first { $0.display == target && ($0.requested ?? $0.time) > submitted }
  }

  // Allow the target to draw without waiting for unrelated animation to stop.
  @MainActor func settle(
    in scene: () -> Scene?, changed: (Frame) -> Bool?,
    independent: Bool = false,
    while current: () -> Bool
  ) async -> Frame? {
    let deadline = ContinuousClock.now + .milliseconds(switchTo == nil ? 420 : 1600)
    var ready: (display: CGDirectDisplayID, since: ContinuousClock.Instant)?
    while current() {
      guard let scene = scene() else { return nil }
      let frame = newer(in: scene)
      if .now >= deadline { return frame }
      // An independent, pre-bound target will be inspected again locally.
      // There is no need to wait for an animation to finish on this control.
      if independent, let frame { return frame }
      // Window streams can keep delivering perfectly identical frames at
      // 24 Hz. A timestamp proves capture, but only a local change (or a
      // validated switch) starts the early-return grace period.
      if let frame, switchTo != nil || changed(frame) == true {
        if let ready, ready.display == frame.display {
          if ContinuousClock.now - ready.since >= .milliseconds(125) { return frame }
        } else {
          ready = (frame.display, .now)
        }
      } else {
        ready = nil
      }
      try? await Task.sleep(nanoseconds: independent ? 8_000_000 : 30_000_000)
    }
    return nil
  }
}

final class Capture: NSObject, SCStreamOutput, SCStreamDelegate {
  private let worker = DispatchQueue(label: "jeeves.screens", qos: .userInitiated)
  private let sound = DispatchQueue(label: "jeeves.playback", qos: .userInitiated)
  private(set) var playback: WindowAudio?
  #if DESKTOP_FIXTURE
    @MainActor func simulatedPlayback(_ source: WindowAudio?) {
      precondition(playback == nil || source == nil)
      playback = source
    }
  #endif
  private let ci = CIContext(options: [.cacheIntermediates: false])
  private var streams: [SCStream] = []
  private var sources: [ObjectIdentifier: CGDirectDisplayID] = [:]
  private var order: [CGDirectDisplayID] = []
  private var latest: [CGDirectDisplayID: Frame] = [:]
  private var sequences: [CGDirectDisplayID: UInt64] = [:]
  private var selectedWindow: SCWindow?
  private(set) var suspended = false
  private(set) var binding: BoundWindow?
  private var failed = false
  var onFailure: (() -> Void)?
  var onBlank: (() -> Void)?
  var onSuspension: (() -> Void)?
  var revision: UInt64 = 0

  // macOS can deny a repeated request without showing another prompt.
  // Only open Settings after an explicit local request. Never toggle access.
  static func requestAccess() -> Bool {
    if CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() { return true }
    DevicePermission.screen.openSettings()
    return false
  }

  static let accessHint = "请在「系统设置 → 隐私与安全性 → 录屏与系统录音」打开 Jeeves 右侧的开关，再退出并重新打开 Jeeves。"

  static func protectedApp(_ id: String) -> Bool {
    let app = id.lowercased()
    return [
      "keychainaccess", "passwords", "1password", "bitwarden", "keepass", "lastpass",
      "securityagent",
      "loginwindow", "authorizationhost",
    ].contains(where: app.contains)
  }

  // The order of SCShareableContent.windows is not the focus contract.
  // Bind to a concrete frontmost layer-zero window, including within apps
  // that own several documents. Never follow the app into another document.
  static func frontWindow(_ pid: pid_t) -> (id: CGWindowID, frame: CGRect)? {
    let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let rows = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [Object] else {
      return nil
    }
    for row in rows where row[kCGWindowOwnerPID as String] as? pid_t == pid {
      // macOS may create a tiny title-bar overlay above the captured window.
      guard row[kCGWindowLayer as String] as? Int == 0,
        let id = row[kCGWindowNumber as String] as? CGWindowID,
        let bounds = row[kCGWindowBounds as String] as? NSDictionary,
        let frame = CGRect(dictionaryRepresentation: bounds),
        frame.width >= 64, frame.height >= 64
      else { continue }
      return (id, frame)
    }
    return nil
  }

  @MainActor func start(
    _ display: CGDirectDisplayID?, windowOf pid: pid_t? = nil, background: Bool = false,
    expected: CGWindowID? = nil, appAudio: Bool = false
  ) async throws {
    if appAudio && (pid == nil || expected == nil || display != nil) {
      throw ControlError("请先选定要共享声音的应用和窗口。")
    }
    if background {
      guard let pid, let bound = BoundWindow(pid), expected == nil || bound.id == expected else {
        throw ControlError("无法唯一锁定这个窗口，请允许辅助功能并选中一个独立的可见窗口。")
      }
      binding = bound
    }
    if let pid {
      guard #available(macOS 14.0, *), let id = Self.frontWindow(pid)?.id,
        expected == nil || expected == id else {
        throw ControlError("找不到可共享的前台窗口")
      }
      if let binding, binding.id != id { throw ControlError("选中的窗口已变化") }
      // A newly opened document can reach the window server before ScreenCaptureKit.
      // Wait for the same ID and current bounds. Never switch to the next document.
      for attempt in 0..<8 {
        if attempt > 0 { try await Task.sleep(for: .milliseconds(80)) }
        let list = try await SCShareableContent.excludingDesktopWindows(
          false, onScreenWindowsOnly: true)
        try Task.checkCancellation()
        guard !failed, let front = Self.frontWindow(pid), front.id == id else { break }
        guard
          let window = list.windows.first(where: {
            $0.owningApplication?.processID == pid && $0.windowID == id && $0.frame == front.frame
          })
        else { continue }
        guard !Self.protectedApp(window.owningApplication?.bundleIdentifier ?? "") else { break }
        selectedWindow = window
        order = [0]
        if appAudio { playback = WindowAudio() }
        try await connect(SCContentFilter(desktopIndependentWindow: window), 0, window.frame.size)
        return
      }
      throw ControlError("找不到可共享的前台窗口")
    }
    let list = try await SCShareableContent.excludingDesktopWindows(
      false, onScreenWindowsOnly: true)
    let selected = list.displays.filter { display == nil || display == $0.displayID }
    guard (1...8).contains(selected.count) else { throw ControlError("请重新选择显示器") }
    let excluded = list.applications.filter {
      $0.processID == getpid() || Self.protectedApp($0.bundleIdentifier)
    }
    // Fallback to excluding our windows if the OS does not list the accessory as an app.
    let own = list.windows.filter { $0.owningApplication?.processID == getpid() }
    order = selected.map(\.displayID)
    for screen in selected {
      let filter =
        excluded.contains(where: { $0.processID == getpid() })
        ? SCContentFilter(display: screen, excludingApplications: excluded, exceptingWindows: [])
        : SCContentFilter(
          display: screen,
          excludingWindows: own
            + list.windows.filter {
              Self.protectedApp($0.owningApplication?.bundleIdentifier ?? "")
            })
      try await connect(filter, screen.displayID, CGDisplayBounds(screen.displayID).size)
    }
  }

  @MainActor private func connect(
    _ filter: SCContentFilter, _ id: CGDirectDisplayID, _ size: CGSize
  ) async throws {
    let cfg = SCStreamConfiguration()
    if #available(macOS 14.0, *) {
      cfg.ignoreShadowsSingleWindow = true
      cfg.ignoreGlobalClipSingleWindow = binding != nil
    }
    let factor = min(2.0, 1728.0 / max(size.width, size.height))
    cfg.width = Int(size.width * factor)
    cfg.height = Int(size.height * factor)
    cfg.minimumFrameInterval = CMTime(value: 1, timescale: 24)
    cfg.queueDepth = 3
    cfg.pixelFormat = kCVPixelFormatType_32BGRA
    cfg.showsCursor = false
    if playback != nil {
      guard id == 0, selectedWindow != nil else { throw ControlError("应用声音授权已失效。") }
      cfg.capturesAudio = true
      cfg.excludesCurrentProcessAudio = true
      cfg.sampleRate = 16000
      cfg.channelCount = 1
    } else {
      cfg.capturesAudio = false
    }
    let stream = SCStream(filter: filter, configuration: cfg, delegate: self)
    sources[ObjectIdentifier(stream)] = id
    streams.append(stream)
    try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: worker)
    if let playback {
      try stream.addStreamOutput(playback, type: .audio, sampleHandlerQueue: sound)
    }
    try await stream.startCapture()
  }

  func stream(
    _ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType
  ) {
    guard type == .screen, sample.isValid,
      let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
        as? [[SCStreamFrameInfo: Any]],
      let raw = attachments.first?[.status] as? Int, let status = SCFrameStatus(rawValue: raw)
    else { return }
    if status == .idle { return }
    let key = ObjectIdentifier(stream)
    let received = HostTime.now
    if status == .blank || status == .suspended {
      // An occluded window can resume. Drop its pixels immediately so
      // neither pending input nor a model request can reuse them.
      DispatchQueue.main.async {
        if let id = self.sources[key] {
          self.playback?.clear()
          self.latest[id] = nil
          self.suspended = status == .suspended && self.binding?.valid == true
          if self.suspended { self.onSuspension?() } else { self.onBlank?() }
        }
      }
      return
    }
    guard status == .complete || status == .started, let buffer = sample.imageBuffer else {
      DispatchQueue.main.async { self.invalidate() }
      return
    }
    let time = HostTime.sample(attachments.first?[.displayTime] as? UInt64, received: received)
    let source = CIImage(cvPixelBuffer: buffer)
    guard let image = ci.createCGImage(source, from: source.extent) else { return }
    DispatchQueue.main.async {
      guard let id = self.sources[key], !self.failed else { return }
      self.suspended = false
      if let previous = self.latest[id], previous.time > 0 && time <= previous.time { return }
      self.sequences[id, default: 0] &+= 1
      self.latest[id] = Frame(
        display: id, rect: self.selectedWindow?.frame ?? CGDisplayBounds(id), image: image,
        time: time, received: received, sequence: self.sequences[id]!)
      self.revision &+= 1
    }
  }

  func stream(_ stream: SCStream, didStopWithError error: Error) {
    DispatchQueue.main.async { self.invalidate() }
  }

  // Stage Manager suspends the live stream when the window becomes a
  // thumbnail. Request a new, single-window sample on demand. Its projection
  // may be tilted: it supplies visual context only, never hit coordinates.
  @MainActor func refresh(reuseReadback: Bool = false) async {
    guard #available(macOS 14, *), suspended else { return }
    // A form sequence awaits a post-input sample for every step. Reuse
    // that very recent readback for the next field's preflight only.
    // scene() and the field's AX identity, geometry and value are rechecked.
    if reuseReadback, let stamp = latest[0]?.requested, HostTime.now - stamp <= 0.15 { return }
    latest[0] = nil
    guard var frame = await windowStill() else { return }
    sequences[0, default: 0] &+= 1
    frame.sequence = sequences[0]!
    latest[0] = frame
    revision &+= 1
  }

  // The passive sampler uses the same single-window filter, but must never
  // advance an action's readback sequence or replace its latest frame.
  @MainActor func windowStill() async -> Frame? {
    guard #available(macOS 14, *), suspended, !failed,
      let binding, binding.valid, let window = selectedWindow, window.windowID == binding.id,
      CGPreflightScreenCaptureAccess(), AXIsProcessTrusted() else { return nil }
    let filter = SCContentFilter(desktopIndependentWindow: window)
    let requested = HostTime.now
    let image: CGImage?
    if #available(macOS 26, *) {
      let cfg = SCScreenshotConfiguration()
      cfg.ignoreShadows = true
      cfg.ignoreClipping = true
      cfg.includeChildWindows = false
      cfg.showsCursor = false
      cfg.displayIntent = .canonical
      image = try? await SCScreenshotManager.captureScreenshot(
        contentFilter: filter, configuration: cfg
      ).sdrImage
    } else {
      let cfg = SCStreamConfiguration()
      cfg.ignoreShadowsSingleWindow = true
      cfg.ignoreGlobalClipSingleWindow = true
      cfg.showsCursor = false
      cfg.captureResolution = .best
      if #available(macOS 14.2, *) { cfg.includeChildWindows = false }
      let scale = min(2, 1728 / max(window.frame.width, window.frame.height))
      cfg.width = Int(window.frame.width * scale)
      cfg.height = Int(window.frame.height * scale)
      image = try? await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
    }
    guard let image, suspended, !failed, !Task.isCancelled,
      selectedWindow === window, binding.valid, CGPreflightScreenCaptureAccess(), AXIsProcessTrusted()
    else { return nil }
    let received = HostTime.now
    let frame = Frame(display: 0, rect: binding.bounds, image: image, time: 0,
      received: received, requested: requested)
    return max(image.width, image.height) > 1728 ? frame.preview(longest: 1728) : frame
  }

  func invalidate() {
    if failed { return }
    failed = true
    stop()
    onFailure?()
  }

  func stop() {
    playback?.clear()
    playback = nil
    latest.removeAll()
    sequences.removeAll()
    sources.removeAll()
    order.removeAll()
    selectedWindow = nil
    suspended = false
    binding = nil
    for stream in streams { stream.stopCapture(completionHandler: nil) }
    streams.removeAll()
  }

  func scene() -> Scene? {
    let frames = order.compactMap { latest[$0] }
    guard !failed, !frames.isEmpty, frames.count == order.count, CGPreflightScreenCaptureAccess()
    else {
      return nil
    }
    if let window = selectedWindow {
      guard let pid = window.owningApplication?.processID, let front = Self.frontWindow(pid),
        front.id == window.windowID,
        binding.map({ $0.id == front.id && $0.valid }) ?? (front.frame == window.frame)
      else { return nil }
    } else if !frames.allSatisfy({ CGDisplayBounds($0.display) == $0.rect }) {
      return nil
    }
    // The user's pointer belongs to their foreground work. Don't attach
    // it to a background document even if both windows overlap.
    let pointer = binding == nil ? CGEvent(source: nil)?.location ?? .zero
      : CGPoint(x: -CGFloat.infinity, y: -CGFloat.infinity)
    return Scene(frames: frames, pointer: pointer)
  }
}
