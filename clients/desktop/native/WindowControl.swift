import AppKit
import ApplicationServices

// Per-view AX handles. Only a small set of visible controls in the selected
// window gets an index. Keep complete field values local for revalidation.
// A small OS-reported visible range can accompany a background thumbnail.
struct WindowControl {
  let node: AXUIElement
  let rect: CGRect
  let identity: DesktopTarget
  private let details: Object
  private let original: String?

  // A projected Stage Manager thumbnail has no reliable field coordinates.
  // Require the value captured with this exact AX handle and observation.
  func bindsText(_ value: String?) -> Bool {
    original != nil && original == value && !identity.label.isEmpty
  }

  func describe(_ id: Int) -> Object {
    details.merging(["control": id]) { _, n in n }
  }

  func matches(_ focus: Focus) -> Bool {
    guard let window = focus.binding, window.valid, same(window.window, element(node, kAXWindowAttribute)),
      geometry(node) == rect, attribute(node, kAXEnabledAttribute) as? Bool != false,
      attribute(node, "AXHidden") as? Bool != true, DesktopTarget.read(node) == identity,
      original == nil || attribute(node, kAXValueAttribute) as? String == original
    else { return false }
    return true
  }

  static func visibleText(_ node: AXUIElement, limit: Int) -> String? {
    guard limit > 0, attribute(node, kAXSubroleAttribute) as? String != kAXSecureTextFieldSubrole,
      attribute(node, "AXHidden") as? Bool != true,
      let value = attribute(node, kAXVisibleCharacterRangeAttribute),
      CFGetTypeID(value) == AXValueGetTypeID()
    else { return nil }
    var range = CFRange()
    guard AXValueGetValue(value as! AXValue, .cfRange, &range),
      range.location >= 0, range.length > 0 else { return nil }
    range.length = min(range.length, limit)
    var text: CFTypeRef?
    guard let span = AXValueCreate(.cfRange, &range),
      AXUIElementCopyParameterizedAttributeValue(
        node, kAXStringForRangeParameterizedAttribute as CFString, span, &text) == .success,
      let visible = text as? String, !visible.isEmpty, visible.utf16.count <= range.length
    else { return nil }
    return visible
  }

  static func visible(_ focus: Focus) -> [Self] {
    guard let binding = focus.binding, binding.valid else { return [] }
    let deadline = ContinuousClock.now + .milliseconds(175)
    var queue = [binding.window]
    var result: [Self] = []
    var index = 0
    var remaining = 1600
    let roles = DesktopTarget.fields + [
      kAXButtonRole, kAXCheckBoxRole, kAXRadioButtonRole, kAXDisclosureTriangleRole,
      kAXScrollAreaRole, "AXLink",
    ]
    while index < queue.count, result.count < 48, .now < deadline {
      let node = queue[index]
      index += 1
      guard let role = attribute(node, kAXRoleAttribute) as? String,
        attribute(node, kAXSubroleAttribute) as? String != kAXSecureTextFieldSubrole,
        attribute(node, "AXHidden") as? Bool != true
      else { continue }
      let box = geometry(node)
      if let box, !binding.bounds.intersects(box) { continue }
      if roles.contains(role), let box, binding.bounds.contains(box),
        same(binding.window, element(node, kAXWindowAttribute)),
        attribute(node, kAXEnabledAttribute) as? Bool != false,
        let target = DesktopTarget.resolve(node), same(target.node, node)
      {
        let info = target.identity
        var details: Object = ["role": role, "label": String(info.label.prefix(64))]
        if same(node, focus.field) { details["focused"] = true }
        var original: String?
        if DesktopTarget.fields.contains(role) {
          if let count = attribute(node, kAXNumberOfCharactersAttribute) as? Int {
            details["empty"] = count == 0
            if (0...8192).contains(count) {
              original = attribute(node, kAXValueAttribute) as? String
            }
          }
          if let text = visibleText(node, limit: min(remaining, 800)) {
            details["visible_text"] = text
            remaining -= text.utf16.count
          }
        }
        if role == kAXScrollAreaRole {
          if let bar = element(node, kAXVerticalScrollBarAttribute),
            let value = attribute(bar, kAXValueAttribute) as? Double, (0...1).contains(value)
          { details["scroll"] = value }
        }
        result.append(Self(node: node, rect: box, identity: info, details: details, original: original))
      }
      // Don't walk text, link contents, hidden tabs or off-screen rows.
      guard !DesktopTarget.fields.contains(role), role != "AXLink", queue.count < 160 else { continue }
      for key in [kAXVisibleChildrenAttribute, kAXChildrenAttribute] {
        var items: CFArray?
        guard AXUIElementCopyAttributeValues(node, key as CFString, 0, 160 - queue.count, &items)
          == .success, let children = items as? [AXUIElement] else { continue }
        queue.append(contentsOf: children)
        break
      }
    }
    return result
  }
}
