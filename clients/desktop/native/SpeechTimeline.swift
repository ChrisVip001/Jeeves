import AppKit

// Offsets from both Apple recognizers are measured in UTF-16. Very long
// segments do not locate a particular word precisely enough to bind a pointer.
struct WordTime {
  let range: NSRange
  let time: TimeInterval

  init(_ range: NSRange, measured time: TimeInterval) {
    self.range = range
    self.time = time
  }

  init?(_ range: NSRange, origin: TimeInterval?, start: TimeInterval, duration: TimeInterval) {
    guard let origin, origin.isFinite, origin > 0, start.isFinite, start >= 0,
      duration > 0, duration <= 0.8, range.length > 0
    else { return nil }
    self.range = range
    self.time = origin + start + duration / 2
  }
}

struct PointerSample {
  let screen: Int
  let pointer: CGPoint?
  let time: TimeInterval
  let frame: Frame

  init?(_ scene: Scene, at now: TimeInterval, reusing last: PointerSample?) {
    let hovered = scene.frames.firstIndex(where: { $0.rect.contains(scene.pointer) })
    // A shared window may not contain the cursor. Keep its history without
    // recording a point outside the grant or guessing between displays.
    guard let i = hovered ?? (scene.frames.count == 1 ? 0 : nil) else {
      return nil
    }
    screen = i
    pointer = hovered == nil ? nil : scene.pointer
    time = now
    let source = scene.frames[i]
    if let last, last.sameSample(as: source) {
      frame = last.frame
      return
    }
    guard let copy = source.preview(longest: 512) else { return nil }
    if let last, last.identicalPreview(copy) {
      frame = Frame(
        display: copy.display, rect: copy.rect, image: last.frame.image, time: copy.time,
        received: copy.received, sequence: copy.sequence)
    } else {
      frame = copy
    }
  }

  private func sameSample(as current: Frame) -> Bool {
    frame.sequence > 0 && frame.sequence == current.sequence && frame.display == current.display
      && frame.rect == current.rect
  }

  private func identicalPreview(_ other: Frame) -> Bool {
    guard frame.display == other.display, frame.rect == other.rect else { return false }
    let a = frame.image
    let b = other.image
    if a === b { return true }
    guard a.width == b.width, a.height == b.height, a.bytesPerRow == b.bytesPerRow,
      let first = a.dataProvider?.data, let second = b.dataProvider?.data
    else { return false }
    return CFEqual(first, second)
  }

  func sameFrame(as current: Frame, allowingCaret: Bool = false) -> Bool {
    if sameSample(as: current) { return true }
    guard let copy = current.preview(longest: 512) else { return false }
    if identicalPreview(copy) { return true }
    return allowingCaret && copy.image.width == frame.image.width
      && copy.image.height == frame.image.height && frame.sameWindow(as: copy, in: frame.rect)
  }

  // Ignore carets, cursor movement and tiny animations. This coarse test is
  // used only to select context. It cannot validate an action target.
  func materiallyDiffers(from other: Self) -> Bool {
    guard screen == other.screen, frame.display == other.frame.display,
      frame.rect == other.frame.rect, !identicalPreview(other.frame)
    else { return false }
    return frame.materiallyDiffers(from: other.frame)
  }
}

extension Frame {
  func materiallyDiffers(from other: Frame, minimum: Int = 39) -> Bool {
    func luma(_ source: Frame) -> [UInt8]? {
      var bytes = [UInt8](repeating: 0, count: 24 * 16)
      let rendered = bytes.withUnsafeMutableBytes { buffer in
        guard
          let ctx = CGContext(
            data: buffer.baseAddress, width: 24, height: 16,
            bitsPerComponent: 8, bytesPerRow: 24, space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: 0)
        else { return false }
        ctx.interpolationQuality = .high
        ctx.draw(source.image, in: CGRect(x: 0, y: 0, width: 24, height: 16))
        return true
      }
      return rendered ? bytes : nil
    }
    guard let a = luma(self), let b = luma(other) else { return false }
    return a.indices.filter { abs(Int(a[$0]) - Int(b[$0])) > 24 }.count >= minimum
  }
}

// Active only while listening. Keep sample times even when the underlying
// image is the same. The owner resets the ring on focus or permission changes.
struct PointerHistory {
  private(set) var samples: [PointerSample] = []

  mutating func record(_ scene: Scene, at now: TimeInterval) {
    samples.removeAll { now - $0.time > 2 }
    guard let point = PointerSample(scene, at: now, reusing: samples.last) else { return }
    samples.append(point)
    if samples.count > 13 { samples.removeFirst() }
  }
}

// Only active during a physical utterance. Some recognizers report text
// immediately and deliver word ranges only after the utterance ends.
struct SpeechTimeline {
  let focus: Focus?
  private var history = PointerHistory()
  var samples: [PointerSample] { history.samples }
  private var onset: PointerSample?
  private var prior: PointerSample?
  private var trail: [(TimeInterval, CGPoint)] = []
  private var started = false
  private var occurrence = 0
  private var candidates: [PointerSample] = []
  private var earlier: [[PointerSample]] = []
  private var pinned: (offset: Int, time: TimeInterval, sample: PointerSample)?

  init(lead: PointerHistory = PointerHistory(), at time: TimeInterval? = nil, focus: Focus? = nil) {
    self.focus = focus
    guard let time,
      let nearest = lead.samples.last(where: {
        $0.frame.time > 0 && $0.frame.time <= time && $0.time <= time && time - $0.time <= 0.3
      })
    else { return }
    onset = nearest
    started = true
    prior = lead.samples.last {
      $0.time < nearest.time && $0.frame.time > 0 && time - $0.time <= 2
        && $0.materiallyDiffers(from: nearest)
    }
  }

  mutating func record(_ scene: Scene, at now: TimeInterval) {
    history.record(scene, at: now)
    if !started { onset = samples.last }
    if let point = samples.last, point.time == now, let location = point.pointer {
      if point.screen != onset?.screen || point.frame.rect != onset?.frame.rect {
        trail.removeAll()
      } else {
        trail.removeAll { now - $0.0 > 2 }
        if trail.last?.1 != location { trail.append((now, location)) }
        if trail.count > 6 { trail.removeFirst() }
      }
    } else {
      trail.removeAll()
    }
    started = true
  }

  private func referenceOffset(_ text: String) -> Int? {
    guard let index = text.lastIndex(where: { "这那此".contains($0) }) else { return nil }
    return index.utf16Offset(in: text)
  }

  mutating func align(_ text: String, times: [WordTime]) {
    guard let offset = referenceOffset(text) else {
      retainCandidates()
      occurrence = 0
      return
    }
    // Punctuation and spacing may change between captions and final text.
    // Preserve six samples at most near the latest reference. The text
    // alone never identifies a frame, only a matching audio range can.
    let count = text.reduce(0) { $0 + ("这那此".contains($1) ? 1 : 0) }
    if occurrence != count {
      occurrence = count
      retainCandidates()
      if samples.count <= 6 {
        candidates = samples
      } else {
        candidates = (0..<6).map { samples[$0 * (samples.count - 1) / 5] }
      }
    }
    guard let word = times.last(where: { NSLocationInRange(offset, $0.range) }) else { return }
    let available = candidates + samples + (pinned.map { [$0.sample] } ?? []) + earlier.joined()
    pinned = nil
    guard
      let nearest = available.filter({
        $0.frame.time > 0 && $0.frame.time <= word.time + 0.1
      }).min(by: { abs($0.time - word.time) < abs($1.time - word.time) }),
      abs(nearest.time - word.time) <= 0.3
    else { return }
    pinned = (offset, word.time, nearest)
    candidates.removeAll()
  }

  // A volatile caption can temporarily omit a deictic word. Retain at
  // most two of its previous neighborhoods within this utterance. Only a
  // matching ASR time can recover a sample, never the word count alone.
  private mutating func retainCandidates() {
    let neighborhood = pinned.map { [$0.sample] } ?? candidates
    if !neighborhood.isEmpty {
      earlier.append(neighborhood)
      if earlier.count > 2 { earlier.removeFirst() }
    }
    pinned = nil
    candidates.removeAll()
  }

  mutating func take(for text: String) -> ViewReference? {
    defer {
      onset = nil
      prior = nil
      trail.removeAll()
    }
    if let pinned, referenceOffset(text) == pinned.offset {
      return .speech(pinned.sample, word: (pinned.offset, pinned.time), trail: trail)
    }
    return onset.map { .speech($0, word: nil, prior: prior, trail: trail) }
  }
}
