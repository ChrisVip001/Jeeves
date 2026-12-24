import AppKit

// An edit readback can use one fully visible window. Bind its coordinates
// to the original pixel grid, keeping the full scene for local validation.
struct WindowView {
  let screen: Int
  let origin: [Int]
  let frame: Frame
  private let original: (width: Int, height: Int)

  init?(_ scene: Scene, bounds: CGRect) {
    if scene.frames.count == 1, let source = scene.frames.first, source.display == 0 {
      // The isolated app window already excludes its surroundings. For
      // the first field readback only, keep at least 1.5 pixels per point.
      let longest = max(source.image.width, source.image.height)
      let ceiling = max(768, Int(ceil(1.5 * max(source.rect.width, source.rect.height))))
      guard source.rect == bounds, longest > ceiling,
        let scaled = source.preview(longest: ceiling)
      else { return nil }
      screen = 0
      origin = [0, 0]
      original = (source.image.width, source.image.height)
      frame = scaled
      return
    }
    guard let i = scene.frames.firstIndex(where: { $0.display != 0 && $0.rect.contains(bounds) }),
      let crop = scene.windowCrop(bounds), crop.display == scene.frames[i].display,
      scene.frames.count > 1
        || bounds.width * bounds.height < 0.75 * scene.frames[i].rect.width
          * scene.frames[i].rect.height
    else { return nil }
    screen = i
    origin = scene.frames[i].pixels(bounds.origin)
    original = (crop.image.width, crop.image.height)
    frame = crop
  }

  func translate(_ args: Object) -> Object? {
    guard args["screen"] != nil else { return args }
    guard args["screen"] as? Int == 0 else { return nil }
    var mapped = args
    mapped["screen"] = screen
    for prefix in args["op"] as? String == "drag" ? ["", "to_"] : [""] {
      guard let x = args[prefix + "x"] as? Int, let y = args[prefix + "y"] as? Int,
        frame.location(x, y) != nil
      else { return nil }
      mapped[prefix + "x"] = (2 * x + 1) * original.width / (2 * frame.image.width) + origin[0]
      mapped[prefix + "y"] = (2 * y + 1) * original.height / (2 * frame.image.height) + origin[1]
    }
    return mapped
  }
}

// A source window can outlive a passive wait for the destination to draw.
// Neither reference becomes part of the actionable Scene.
enum ViewReference {
  case speech(
    PointerSample, word: (offset: Int, time: TimeInterval)?, prior: PointerSample? = nil,
    trail: [(TimeInterval, CGPoint)] = [], last: Frame? = nil, waits: Int = 2)
  case switched(Frame, source: String, destination: pid_t)

  func append(
    to frames: inout [Frame], info: inout Object, foreground: pid_t,
    now: TimeInterval = HostTime.now
  ) -> Self? {
    guard frames.count < 10 else { return nil }
    switch self {
    case .speech(let earlier, let word, let prior, let trail, let last, let waits):
      let index = earlier.screen
      guard frames.indices.contains(index), frames[index].display == earlier.frame.display,
        frames[index].rect == earlier.frame.rect
      else { return nil }
      // Independent requests do not carry images forward. A requested
      // wait may outlive a transition to a new page of choices.
      if let last {
        guard now - earlier.time <= 12 else { return nil }
        if !frames[index].materiallyDiffers(from: last) { return self }
      }
      // A blinking insertion caret rarely warrants a second whole image.
      // Keep exact checks for timed words, pointing and prior transitions.
      let reuse = earlier.sameFrame(
        as: frames[index], allowingCaret: word == nil && prior == nil && trail.count <= 1)
      let image = reuse ? frames[index] : earlier.frame
      var hint: Object = [
        "image_index": reuse ? index : frames.count, "screen": index,
        "sample_ms": Int(earlier.time * 1000), "frame_ms": Int(earlier.frame.time * 1000),
      ]
      if let pointer = earlier.pointer {
        hint["pointer"] = image.pixels(pointer)
        hint["pointer_ms"] = hint["sample_ms"]
      }
      if let word {
        hint["word_ms"] = Int(word.time * 1000)
        hint["word_start_utf16"] = word.offset
      }
      let path = trail.filter { abs($0.0 - earlier.time) <= 2 && image.rect.contains($0.1) }
      if path.count > 1 {
        hint["pointer_trail_ms_xy"] = path.map { [Int($0.0 * 1000)] + image.pixels($0.1) }
      }
      info[word == nil ? "speech_onset_reference_only" : "spoken_word_reference_only"] = hint
      if !reuse { frames.append(image) }
      if let prior, frames.count < 10, prior.screen == index,
        prior.frame.display == earlier.frame.display, prior.frame.rect == earlier.frame.rect
      {
        let reused = prior.sameFrame(as: frames[index])
        let previous = reused ? frames[index] : prior.frame
        var detail: Object = [
          "image_index": reused ? index : frames.count, "screen": index,
          "sample_ms": Int(prior.time * 1000), "frame_ms": Int(prior.frame.time * 1000),
        ]
        if let pointer = prior.pointer { detail["pointer"] = previous.pixels(pointer) }
        info["before_speech_reference_only"] = detail
        if !reused { frames.append(previous) }
        if waits > 0, now - earlier.time <= 12, let seen = frames[index].preview(longest: 512) {
          return .speech(
            earlier, word: word, prior: prior, trail: trail, last: seen, waits: waits - 1)
        }
      }
      return nil
    case .switched(let frame, let source, let destination):
      guard foreground == destination else { return nil }
      info["previous_window_reference_only"] = [
        "image_index": frames.count, "app": source, "time_ms": Int(frame.time * 1000),
      ]
      frames.append(frame)
      return self
    }
  }
}

extension Control {
  // A speech reference is subject to the same privacy and focus checks as
  // the current image, even if the foreground changes before transcription.
  func observation() -> (scene: Scene, focus: Focus)? {
    guard let current = Focus(capture.binding),
      restrictedPID == nil || current.app.processIdentifier == restrictedPID,
      let scene = capture.scene()
    else { return nil }
    #if DESKTOP_FIXTURE
      guard fixture.authorized(current) else { return nil }
    #endif
    return (scene, current)
  }

  @MainActor func observe(_ request: Object) async {
    let token = request["version"] as? Int ?? -1
    #if DESKTOP_FIXTURE
      let t0 = HostTime.now
    #endif
    await capture.refresh()
    // Stop checking as soon as a frame is available. A for-where filter
    // would still query the window server and permissions twenty times.
    for _ in 0..<20 {
      guard gate.current(token), capture.scene() == nil else { break }
      try? await Task.sleep(nanoseconds: 50_000_000)
      if capture.suspended { await capture.refresh(); break }
    }
    // A nonactivating command field can resign key status before the
    // foreground app republishes its AX focus. Wait only on that transition.
    if returningFocus, gate.current(token) {
      returningFocus = false
      if capture.binding == nil && control {
        for _ in 0..<5 {
          guard let owner = Focus(), gate.current(token),
            owner.field == nil || same(owner.field, owner.window)
          else { break }
          try? await Task.sleep(for: .milliseconds(20))
        }
      }
    }
    guard gate.current(token), let (scene, current) = observation() else {
      result(request, .blocked("请检查屏幕权限、前台窗口或敏感输入框，然后重新发出指令。"))
      return
    }
    if case .speech = reference, focus?.sameWindow(current) != true {
      reference = nil
    }
    #if DESKTOP_FIXTURE
      let t1 = HostTime.now
    #endif
    windowView = nil
    var compact = edited
    #if DESKTOP_FIXTURE
      if fixture.fixedVisuals { compact = false }
    #endif
    if compact, capture.binding == nil, pendingFrame == nil, reference == nil, zoom == nil,
      focus?.sameWindow(current) == true, let bounds = current.bounds,
      let crop = WindowView(scene, bounds: bounds), current.fieldIn([crop.frame])
    {
      windowView = crop
    }
    edited = false
    let visible = windowView.map { Scene(frames: [$0.frame], pointer: scene.pointer) } ?? scene
    snapshot = scene
    focus = current
    let id = "v\(request["id"] ?? 0)"
    viewID = id
    var info = visible.info
    if let dictation {
      info["dictation"] = dictation
      self.dictation = nil
    }
    if let windowView {
      info["window_view"] =
        [
          "source_screen": windowView.screen, "source_pixel_origin": windowView.origin,
          "coordinates": "Use screen 0 and local pixels. Observe restores the full shared view.",
        ] as Object
    }
    if let after = pendingFrame {
      if after.newer(in: scene) != nil {
        pendingFrame = nil
      } else {
        info["reference_only"] =
          "No newer frame on the target display yet. Wait or ask. Do not repeat the input."
      }
    }
    if capture.binding != nil {
      info["background_window"] = current.label
      let visibleControls = WindowControl.visible(current)
      controls = control ? visibleControls : []
      info["window_controls"] = visibleControls.enumerated().map { $1.describe($0) }
      if capture.suspended { info["thumbnail_reference_only"] = true }
    } else if wholeDesktop || restrictedPID != nil { info["foreground"] = current.label }
    if control, let field = current.editableField(in: visible.frames) {
      info["focused_editable_field"] = field
    }
    if wholeDesktop && control {
      apps = NSWorkspace.shared.runningApplications.filter { Focus.access($0) != .blocked }
      info["running_app_ids"] = apps.compactMap(\.bundleIdentifier)
    }
    var frames = visible.frames
    let hadReference = reference != nil
    reference = reference?.append(
      to: &frames, info: &info, foreground: current.app.processIdentifier)
    if let (index, p) = zoom, frames.indices.contains(index), scene.frames.indices.contains(index) {
      let xy = frames[index].pixels(p)
      let base = frames[index].image
      let crop = CGRect(x: xy[0] - 260, y: xy[1] - 180, width: 520, height: 360)
        .intersection(CGRect(x: 0, y: 0, width: base.width, height: base.height))
      if let image = base.cropping(to: crop) {
        info["detail_only"] = [
          "screen": index, "image_index": frames.count, "origin": [Int(crop.minX), Int(crop.minY)],
        ]
        frames.append(
          Frame(display: frames[index].display, rect: crop, image: image, time: frames[index].time))
      }
      zoom = nil
    }
    #if DESKTOP_FIXTURE
      let t2 = HostTime.now
    #endif
    let clip = motion.clip(self, scene: scene, focus: current, token: token)
    var onsets: [Int] = []
    if let playback = capture.playback {
      if clip != nil, !capture.suspended, gate.current(token) {
        onsets = playback.observe(token, at: scene.time, info: &info)
      } else { playback.clear() }
    }
    let (images, changes) = await Task.detached(priority: .userInitiated) { [frames] in
      let images = frames.compactMap { $0.jpeg() }
      let remaining = 11 * 1024 * 1024 - images.reduce(0, { $0 + $1.utf8.count })
      return (images, clip?.packet(maxBytes: remaining))
    }.value
    #if DESKTOP_FIXTURE
      let t3 = HostTime.now
    #endif
    guard gate.current(token), let (_, latest) = observation(),
      (windowView == nil && current.binding == nil && !hadReference) || current.sameWindow(latest),
      images.count == frames.count,
      images.reduce(0, { $0 + $1.utf8.count }) < 11 * 1024 * 1024
    else {
      result(request, .blocked("采集已暂停或画面过大。请缩小共享范围。"))
      return
    }
    #if DESKTOP_FIXTURE
      if fixture.measuringVoice {
        let stamps = [t0, t1, t2, t3, HostTime.now]
        fixture.record(["viewWorkMs": zip(stamps, stamps.dropFirst()).map { Int(($1 - $0) * 1000) },
          "fieldRole": attribute(current.field, kAXRoleAttribute) as? String ?? "none",
          "keyPanel": ui.window.isKeyWindow])
      }
      if let trial = fixture.mac {
        guard scene.frames.count == 1, !wholeDesktop, let first = images.first else {
          fixture.fail(self, "Isolated window unavailable")
          return
        }
        trial.view(frames[0], bytes: first.utf8.count)
      } else if restrictedPID == fixture.playground.processIdentifier, scene.frames.count == 1,
        let first = images.first
      {
        speech.probe?.recordView(first)
      }
    #endif
    if firstSpokenAction?.version == token {
      firstSpokenAction?.view = HostTime.now
      firstSpokenAction?.decision = nil
    }
    var reply: Object = [
      "kind": "result", "id": request["id"] ?? -1, "version": token,
      "view": id, "images": images, "info": info,
    ]
    if let clip, var changes, clip.scope == motion.scope, current.sameWindow(latest) {
      if !onsets.isEmpty { changes["onsets"] = onsets }
      reply["motion"] = changes
    }
    #if LOCAL_FIELD
      // The first *final* spoken turn alone can request this model. The
      // screenshot and AX identity must remain authorized throughout.
      let selected = initialField
      if firstSpokenAction?.version == token { initialField = nil }
      if ui.localField, control, firstSpokenAction?.version == token,
        let field = selected, field.matches(current, scene),
        let speech = info["dictation"] as? Object,
        (speech["alternatives"] as? [Object])?.isEmpty == true,
        info["reference_only"] == nil, info["background_window"] == nil,
        let data = request["data"] as? Object, let text = data["field_instruction"] as? String,
        let input = FieldRequest(field.target.label, text) {
        let before = HostTime.now
        if let value = await fieldReader.read(input, whileCurrent: { self.gate.current(token) }),
          field.target.reviewReason("type", args: ["text": value], original: field.original) == nil {
          reply["field_edit"] = ["field":input.label, "value":value, "ms":Int(1000 * (HostTime.now - before))] as Object
        }
        guard gate.current(token), let (latestScene, latestFocus) = observation(),
          field.matches(latestFocus, latestScene) else {
          result(request, .changed)
          return
        }
      }
    #endif
    emit(reply)
  }

  @MainActor func act(_ request: Object) async {
    guard request["version"] as? Int == version, gate.current(version),
      let raw = request["data"] as? Object, let op = raw["op"] as? String,
      raw["view"] as? String == viewID, let scene = snapshot, let current = focus
    else {
      result(request, .changed)
      return
    }
    if firstSpokenAction?.version == version { firstSpokenAction?.decision = HostTime.now }
    if op != "wait", op != "observe", case .speech = reference { reference = nil }
    if op == "sequence" {
      await runSequence(request, scene: scene, focus: current, args: raw)
      return
    }
    var args = raw
    if let windowView {
      guard let mapped = windowView.translate(raw) else {
        result(request, .blocked("Point outside the current window image."))
        return
      }
      args = mapped
    }
    switch op {
    case "observe": result(request, .read("Requested a fresh view."))
    case "point", "zoom":
      guard let p = scene.target(args), let i = args["screen"] as? Int else {
        result(request, .blocked("Point outside shared area."))
        return
      }
      if op == "point" {
        guard capture.binding == nil else {
          result(request, .blocked("Cannot mark a window behind another app. Explain the position."))
          return
        }
        ui.mark(p, briefly: true)
      } else {
        zoom = (i, p)
      }
      result(request, .read(op == "point" ? "Marked on screen." : "Detail attached to next view."))
    case "wait":
      let revision = capture.revision
      let audio = capture.playback?.revision
      let token = version
      let target = pendingFrame
      let until = HostTime.now + Double(min(2500, max(80, raw["duration_ms"] as? Int ?? 2000))) / 1000
      if let note = raw["note"] as? String, !note.isEmpty {
        ui.active("进度 · " + String(note.prefix(180)))
      }
      // Include changes since the model saw this view. A slow response can
      // arrive after the event it meant to watch. Never use a preview as a
      // post-input receipt or to authorize a new input.
      let scope = motion.scope
      let previous = scope == nil ? nil : scene.frames.first
      Task { @MainActor in
        var changed = false
        var checked = previous?.time
        while self.gate.current(token), let scene = self.capture.scene() {
          if audio != self.capture.playback?.revision { changed = true; break }
          if let target {
            changed = target.newer(in: scene) != nil
          } else if let previous {
            guard self.motion.scope == scope, let sample = scene.frames.first,
              scene.frames.count == 1, sample.display == 0, sample.rect == previous.rect
            else { break }
            if previous.requested != nil {
              changed = self.motion.changed
            } else if sample.time != checked {
              changed = sample.materiallyDiffers(from: previous, minimum: 3)
              checked = sample.time
            }
          } else {
            changed = self.capture.revision != revision
          }
          let remaining = until - HostTime.now
          if changed || remaining <= 0 { break }
          try? await Task.sleep(for: .seconds(min(0.05, remaining)))
        }
        let evidence = previous?.requested == nil ? "New frame." : "New thumbnail. Reference only."
        self.result(request, .read(changed ? evidence : "No change observed."))
      }
    default:
      guard pendingFrame == nil else {
        result(request, .blocked("No post-input frame on the target display. Wait for a new view."))
        return
      }
      guard control, proposal == nil, gate.current(version) else {
        result(request, .changed)
        return
      }
      ui.reveal(scene.target(args))
      // Chromium can answer a first hit test from its previous cache,
      // then publish the actual leaf asynchronously. Give ambiguous
      // hits one read-only refresh before binding the proposal.
      if op == "click", let point = scene.target(args) {
        let hit = current.locate(point, menus: !scene.windowOnly, apps: wholeDesktop ? apps : [])
        let role = attribute(hit?.item, kAXRoleAttribute) as? String
        if role == nil || role == kAXGroupRole || role == "AXWebArea" {
          try? await Task.sleep(nanoseconds: 60_000_000)
          guard request["version"] as? Int == version, gate.current(version),
            args["view"] as? String == viewID, proposal == nil, snapshot != nil
          else {
            result(request, .changed)
            return
          }
        }
      }
      let next: Proposal
      do {
        var mapped = request
        mapped["data"] = args
        next = try Proposal(mapped, scene, current, allowedApps: apps, wholeDesktop: wholeDesktop,
          controls: controls)
      } catch {
        result(request, .blocked(error.localizedDescription))
        return
      }
      if let plan = next.cue {
        guard !partial, motion.scope != nil, !capture.suspended,
          plan.available(fullImage: windowView == nil, audio: capture.playback != nil)
        else {
          result(request, .blocked("Cue unavailable in this view. Nothing armed."))
          return
        }
      }
      // Consume this view before either path. A new effect needs a new
      // observation, including after a declined or interrupted action.
      viewID = ""
      snapshot = nil
      windowView = nil
      if partial && !next.permitsPartial {
        result(request, .blocked("Speech unfinished. Nothing dispatched or approved."))
        return
      }
      #if DESKTOP_FIXTURE
        guard fixture.allows(self, next) else { return }
      #endif
      if let reason = next.reviewReason {
        Task { @MainActor in
          if let rejection = await self.rejection(next) {
            self.result(request, rejection)
            return
          }
          self.review(next, reason: reason)
        }
      } else {
        dispatch(next)
      }
    }
  }

  // Hover and focus rings can briefly alter a review frame. Only re-read
  // before dispatch. Never retry an input, change its target or replace
  // the image that the user or model relied on.
  @MainActor private func rejection(_ action: Proposal) async -> ResultInfo? {
    let deadline = ContinuousClock.now + .milliseconds(480)
    repeat {
      await capture.refresh(reuseReadback: action.nextBoundField)
      guard let latest = capture.scene() else { return .changed }
      let issue = action.rejection(latest, gate)
      if issue != .redrawn || .now >= deadline { return issue }
      try? await Task.sleep(nanoseconds: 60_000_000)
    } while gate.current(action.version)
    return .changed
  }

  func dispatchApproved() {
    guard let held = proposal else { return }
    endsReview()
    ui.mark(nil)
    dispatch(held)
  }

  private func dispatch(_ held: Proposal) {
    let deadline = held.cue == nil ? nil : HostTime.now + 8
    ui.active(held.activity)
    if held.focus.binding == nil { ui.reveal(held.point) }
    Task { @MainActor in
      if let (receipt, evidence) = await self.executePlan(held, cueDeadline: deadline) {
        self.result(held.request, receipt, evidence: evidence)
      }
    }
  }

  @MainActor func executePlan(_ held: Proposal, cueDeadline: TimeInterval?) async -> (ResultInfo, Object)? {
    if held.cueLimit > 1 {
      guard held.cue != nil, held.reviewReason != nil, cueDeadline != nil else { return (.changed, [:]) }
      return await executeSteps(Array(repeating: held, count: held.cueLimit), cueDeadline: cueDeadline)
    }
    return await execute(held, independent: false, cueDeadline: cueDeadline)
  }

  @MainActor func execute(_ held: Proposal, independent: Bool, cueDeadline: TimeInterval? = nil,
    cursor: CuePlan.Cursor? = nil)
    async -> (ResultInfo, Object) {
    #if DESKTOP_FIXTURE
      await self.fixture.beforeDispatch(self, held)
    #endif
    var trigger: CuePlan.Hit?
    let deadline = cueDeadline ?? HostTime.now + 8
    if let cue = held.cue {
      guard let at = await awaitCue(cue, for: held, until: deadline, cursor: cursor) else {
        return (.blocked("Cue expired or cancelled. No key sent."), [:])
      }
      trigger = at
    } else if let rejection = await self.rejection(held) {
      return (rejection, [:])
    }
    if let trigger, !(0...0.2).contains(HostTime.now - trigger.time) {
      return (.blocked("Cue is stale. No key sent."), [:])
    }
    let cueScene = trigger == nil ? nil : capture.scene()
    let point = trigger == nil ? (held.end ?? held.reviewPoint) : nil
    let edit = held.operation == "type" || held.operation == "insert"
    let field = edit ? geometry(held.editField) : nil
    if let target = held.point, held.focus.binding == nil { self.ui.mark(target, briefly: true) }
    let receipt = await held.perform(self.gate, trigger: trigger, cueDeadline: deadline, cueScene: cueScene)
    let times = self.gate.takeSubmission(held.version)
    var evidence: Object = [:]
    if let times {
      if let trigger, let plan = held.cue {
        evidence["cue_ms"] = Int(trigger.time * 1000)
        evidence["cue_index"] = trigger.index
        evidence["cue_key"] = plan.rules[trigger.index].key
      }
      evidence["first_submitted_ms"] = Int(times.first * 1000)
      evidence["submitted_ms"] = Int(times.last * 1000)
      evidence["dispatches"] = times.count
      if let timing = firstSpokenAction, timing.version == held.version,
        let view = timing.view, let decision = timing.decision, decision <= times.first
      {
        evidence["spoken"] = [
          "end_ms": Int(timing.end * 1000), "transcribed_ms": Int(timing.transcription * 1000),
          "view_sent_ms": Int(view * 1000), "decision_ms": Int(decision * 1000),
        ]
        if held.reviewReason == nil, self.gate.current(held.version) {
          ui.firstInput(after: times.first - timing.end, transcribing: timing.transcription - timing.end)
        }
        firstSpokenAction = nil
      }
    }
    if receipt.status == "applied" {
      evidence["reviewed"] = held.reviewReason != nil
      if self.gate.current(held.version) {
        self.reference = nil
        self.edited = edit
      }
      if held.selection != nil, self.wholeDesktop, self.gate.current(held.version),
        let app = NSWorkspace.shared.frontmostApplication,
        app.bundleIdentifier == held.selection?.id,
        app.processIdentifier != held.focus.app.processIdentifier,
        let bounds = held.focus.bounds, let source = held.scene.windowCrop(bounds)
      {
        self.reference = .switched(
          source, source: held.focus.label, destination: app.processIdentifier)
      }
      if let submitted = times?.last {
        let target = Readback(
          submitted: submitted,
          display: held.scene.targetDisplay(at: point, window: held.focus.bounds),
          switchTo: held.selection?.id)
        func changed(_ frame: Frame) -> Bool? {
          guard let point, frame.rect.contains(point), held.selection == nil,
            let old = held.scene.frames.first(where: { $0.display == frame.display })
          else { return nil }
          if let field { return !old.sameWindow(as: frame, in: field, editing: true) }
          return !old.matches(frame, at: point)
        }
        await self.capture.refresh()
        let frame = await target.settle(
          in: self.capture.scene, changed: changed, independent: independent || trigger != nil,
          while: { self.gate.current(held.version) })
        if let source = held.scene.frames.first(where: { $0.display == target.display }),
          source.time > 0, source.time <= submitted
        {
          evidence["captured_ms"] = Int(source.time * 1000)
        }
        evidence["fresh"] = frame != nil
        if let frame {
          if let requested = frame.requested {
            evidence["still_requested_ms"] = Int(requested * 1000)
            evidence["still_received_ms"] = Int(frame.received * 1000)
          } else {
            evidence["frame_ms"] = Int(frame.time * 1000)
            if let before = cueScene?.frames.first {
              cursor?.prior = (before, submitted, frame)
            }
          }
          evidence["target_changed"] = changed(frame)
        } else if self.gate.current(held.version) {
          self.pendingFrame = target
        }
      }
    }
    return (receipt, evidence)
  }
}
