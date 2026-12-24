import AppKit

private extension Frame {
  // Ordering only. A screenshot's receive time is never a display timestamp.
  var sampleTime: TimeInterval { requested == nil ? time : received }
}

// Only detached, small previews of one explicitly shared window. No surface
// handles, overlays or pointer from another app survive in the buffer.
struct WindowChanges {
  private var samples: [Frame] = []
  private var through: TimeInterval = 0
  private var seen: TimeInterval?
  var changed: Bool {
    guard let seen else { return samples.count > 1 }
    return samples.last.map { $0.sampleTime > seen } ?? false
  }

  mutating func observed(_ frame: Frame, at now: TimeInterval) {
    append(frame, at: now)
    seen = frame.sampleTime
  }

  mutating func append(_ frame: Frame, at clock: TimeInterval? = nil) {
    // A static stream can keep returning the same display timestamp. Age
    // out retained pixels even when no newer frame has been produced.
    let now = clock ?? frame.sampleTime
    guard frame.display == 0, now.isFinite, frame.sampleTime.isFinite, frame.sampleTime <= now else {
      return
    }
    if let stamp = frame.requested {
      guard frame.time == 0, stamp > 0, stamp <= frame.received else { return }
    }
    samples.removeAll { now - $0.sampleTime > 8 }
    guard frame.sampleTime > through, now - frame.sampleTime <= 8 else { return }
    through = frame.sampleTime
    samples.removeAll { $0.rect != frame.rect || ($0.requested == nil) != (frame.requested == nil) }
    guard let copy = frame.preview(longest: 480) else { return }
    if let last = samples.last, !copy.materiallyDiffers(from: last, minimum: 3) { return }
    samples.append(copy)
    if samples.count > 48 { samples.removeFirst() }
  }

  func earlier(than current: Frame, now: TimeInterval) -> [Frame] {
    guard current.display == 0, current.sampleTime > 0 else { return [] }
    return samples.filter {
      $0.rect == current.rect && ($0.requested == nil) == (current.requested == nil)
        && $0.sampleTime < (current.requested ?? current.time)
        && $0.sampleTime <= now && now - $0.sampleTime <= 8
    }
  }
}

struct WindowClip {
  let scope: String
  let now: TimeInterval
  let changes: [Frame]
  var still = false

  // JPEG work runs off the main thread. A few previews that are too large
  // must never prevent the current, full-resolution view from being read.
  func packet(maxBytes: Int) -> Object {
    var available = min(maxBytes, 2 * 1024 * 1024)
    var items: [Object] = []
    for frame in changes.reversed() {
      guard available > 0, let image = frame.jpeg(), image.utf8.count <= available else { break }
      available -= image.utf8.count
      items.append(["ms": Int(frame.sampleTime * 1000), "image": image])
    }
    return ["scope": scope, "now": Int(now * 1000), "frames": Array(items.reversed()),
      "thumbnail": still]
  }
}

final class WindowMotion {
  private(set) var scope: String?
  private var owner: Focus?
  private var history = WindowChanges()
  private var sampler: Task<Void, Never>?
  private var still = false
  var changed: Bool { history.changed }

  func clear() {
    sampler?.cancel()
    sampler = nil
    scope = nil
    owner = nil
    history = WindowChanges()
  }

  @MainActor func clip(
    _ host: Control, scene: Scene, focus: Focus, token: Int
  ) -> WindowClip? {
    let thumbnail = host.capture.suspended
    guard !host.partial, host.restrictedPID != nil,
      host.pendingFrame == nil, focus.window != nil, focus.access == .interactive,
      scene.frames.count == 1, let frame = scene.frames.first, frame.display == 0,
      frame.rect == focus.bounds,
      thumbnail ? (focus.binding != nil && frame.requested != nil && frame.time == 0)
        : (frame.requested == nil && frame.time > 0)
    else {
      clear()
      return nil
    }
    if owner?.sameWindow(focus) != true || still != thumbnail {
      clear()
      scope = UUID().uuidString
      owner = focus
      still = thumbnail
    }
    guard let scope else { return nil }
    let clip = WindowClip(scope: scope, now: scene.time,
      changes: history.earlier(than: frame, now: scene.time), still: thumbnail)
    // Keep the earlier onset even if a correction spans two model turns.
    // The host deduplicates by sample timestamp within the same scope.
    history.observed(frame, at: scene.time)
    if sampler == nil {
      let bounds = frame.rect
      sampler = Task { @MainActor [weak host, weak self] in
        while !Task.isCancelled {
          try? await Task.sleep(for: .milliseconds(thumbnail ? 160 : 100))
          guard !Task.isCancelled, let self, self.scope == scope else { return }
          guard let host, host.gate.current(token), host.capture.suspended == thumbnail else {
            self.clear()
            return
          }
          let frame: Frame?
          if thumbnail {
            guard let current = Focus(host.capture.binding), focus.sameWindow(current) else {
              self.clear()
              return
            }
            frame = await host.capture.windowStill()
          } else {
            frame = host.capture.scene()?.frames.first
          }
          guard self.scope == scope, !Task.isCancelled else { return }
          guard host.gate.current(token), host.capture.suspended == thumbnail,
            let current = Focus(host.capture.binding), focus.sameWindow(current),
            let sample = frame, sample.display == 0, sample.rect == bounds
          else {
            self.clear()
            return
          }
          self.history.append(sample, at: HostTime.now)
        }
      }
    }
    return clip
  }
}
