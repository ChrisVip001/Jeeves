import AppKit

extension Control {
  // Bind the whole list to one authorized observation before the first
  // effect. A new window, risk, target, instruction or missing post-input
  // sample stops the suffix. No command is available to resume the list.
  @MainActor func runSequence(
    _ request: Object, scene: Scene, focus: Focus, args: Object
  ) async {
    guard control, !partial, gate.current(version), pendingFrame == nil, proposal == nil,
      args["confirm"] == nil, let steps = args["steps"] as? [Object], (2...6).contains(steps.count)
    else {
      result(request, .blocked("A sequence requires a complete instruction and 2–6 routine targets."))
      return
    }
    let mapping = windowView
    viewID = ""
    snapshot = nil
    windowView = nil
    var actions: [Proposal] = []
    var targets: [AXUIElement] = []
    do {
      for step in steps {
        guard step["confirm"] == nil, step["view"] == nil,
          let op = step["op"] as? String, op == "click" || op == "type",
          let mapped = mapping == nil ? step : mapping?.translate(step)
        else { throw ControlError("Invalid sequence step.") }
        var item = request
        item["data"] = mapped
        var next = try Proposal(
          item, scene, focus, allowedApps: [], wholeDesktop: false, controls: controls,
          afterEdit: actions.last?.operation == "type")
        guard let target = next.sequenceTarget,
          !targets.contains(where: { same(target, $0) })
            || actions.last.map({ next.bindRepeat(after: $0) }) == true
        else {
          throw ControlError("Use distinct visible routine controls. Request any reviewed action separately.")
        }
        targets.append(target)
        actions.append(next)
      }
    } catch {
      result(request, .blocked(error.localizedDescription))
      return
    }
    #if DESKTOP_FIXTURE
      // Refuse a disallowed trial as a whole, before the first step.
      if fixture.mac != nil {
        for action in actions {
          guard fixture.allows(self, action) else { return }
        }
      }
    #endif
    if let (receipt, evidence) = await executeSteps(actions) {
      result(request, receipt, evidence: evidence)
    }
  }

  // Both an ordinary sequence and the user's explicit allowance for
  // several new signals commit only the acknowledged prefix. Never resume
  // a suffix after interruption or a missing post-input frame.
  @MainActor func executeSteps(_ actions: [Proposal], cueDeadline: TimeInterval? = nil)
    async -> (ResultInfo, Object)? {
    guard let first = actions.first, (2...6).contains(actions.count) else { return (.changed, [:]) }
    let token = first.version
    let cursor = first.cue == nil ? nil : CuePlan.Cursor()
    var receipts: [Object] = []
    var stop = ""
    for (index, action) in actions.enumerated() {
      guard action.version == token, gate.current(token), pendingFrame == nil else {
        stop = "Instruction changed or target has no new frame."
        break
      }
      #if DESKTOP_FIXTURE
        guard gate.receiver != nil || fixture.mac != nil || fixture.allows(self, action) else { return nil }
      #endif
      ui.active("\(index + 1)/\(actions.count) · \(action.activity)")
      if action.focus.binding == nil { ui.reveal(action.point) }
      let (info, record) = await execute(action, independent: index + 1 < actions.count,
        cueDeadline: cueDeadline, cursor: cursor)
      guard info.status != "unknown" else {
        return (.unknown, ["steps": receipts])
      }
      guard info.status == "applied" else {
        stop = info.reason
        break
      }
      var receipt = record
      receipt["op"] = action.operation
      receipt["status"] = info.status
      receipt["reason"] = info.reason
      receipts.append(receipt)
    }
    guard var evidence = receipts.last else { return (.blocked(stop), [:]) }
    // Report the whole interval, including speech latency to the first
    // actual submission. The final frame still belongs to the last step.
    evidence["first_submitted_ms"] = receipts.first?["first_submitted_ms"]
    evidence["spoken"] = receipts.first?["spoken"]
    evidence["dispatches"] = receipts.reduce(0) { $0 + ($1["dispatches"] as? Int ?? 0) }
    evidence["steps"] = receipts
    let reason = stop.isEmpty ? "Check the resulting view." : "Remaining steps not sent. " + stop
    return (ResultInfo(status: "applied", reason: reason), evidence)
  }
}
