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
        let next = try Proposal(
          item, scene, focus, allowedApps: [], wholeDesktop: false, controls: controls,
          afterEdit: actions.last?.operation == "type")
        guard let target = next.sequenceTarget,
          !targets.contains(where: { same(target, $0) })
            || (next.repeatableClick && actions.last?.repeatableClick == true
              && same(targets.last, target) && next.point == actions.last?.point)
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
    let token = version
    var receipts: [Object] = []
    var stop = ""
    for (index, action) in actions.enumerated() {
      guard gate.current(token), pendingFrame == nil else {
        stop = "Instruction changed or target has no new frame."
        break
      }
      #if DESKTOP_FIXTURE
        guard fixture.mac != nil || fixture.allows(self, action) else { return }
      #endif
      ui.active("\(index + 1)/\(actions.count) · \(action.activity)")
      if focus.binding == nil { ui.reveal(action.point) }
      let (info, record) = await execute(action, independent: index + 1 < actions.count)
      guard info.status != "unknown" else {
        result(request, .unknown, evidence: ["steps": receipts])
        return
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
    guard var evidence = receipts.last else {
      result(request, .blocked(stop))
      return
    }
    // Report the whole interval, including speech latency to the first
    // actual submission. The final frame still belongs to the last step.
    evidence["first_submitted_ms"] = receipts.first?["first_submitted_ms"]
    evidence["spoken"] = receipts.first?["spoken"]
    evidence["dispatches"] = receipts.reduce(0) { $0 + ($1["dispatches"] as? Int ?? 0) }
    evidence["steps"] = receipts
    let reason = stop.isEmpty ? "Check the resulting view." : "Remaining steps not sent. " + stop
    result(request, ResultInfo(status: "applied", reason: reason), evidence: evidence)
  }
}
