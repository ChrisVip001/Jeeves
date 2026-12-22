import AppKit
import ApplicationServices
import Security

// A background click only selects a window. Never forward the click to
// whatever becomes visible after the switch.
struct AppDestination {
  let app: NSRunningApplication?
  let window: AXUIElement?
  let url: URL?
  let id: String
  let name: String

  init(_ running: NSRunningApplication, window: AXUIElement? = nil) {
    app = running
    self.window = window
    url = nil
    id = running.bundleIdentifier ?? ""
    name = running.localizedName ?? id
  }

  private static let folders = [
    "/Applications", "/System/Applications", "/System/Applications/Utilities",
    "/Applications/Utilities",
  ]

  private static func trusted(_ url: URL, id: String) -> Bool {
    guard url.isFileURL, url.pathExtension == "app",
      folders.contains(url.deletingLastPathComponent().path),
      url.resolvingSymlinksInPath().path == url.path,
      let bundle = Bundle(url: url), bundle.bundleIdentifier == id,
      bundle.infoDictionary?["CFBundlePackageType"] as? String == "APPL",
      bundle.infoDictionary?["LSUIElement"] as? Bool != true,
      bundle.infoDictionary?["LSBackgroundOnly"] as? Bool != true,
      DesktopAccess.policy(bundle: id, path: url.path) == .interactive
    else { return false }
    var code: SecStaticCode?
    var requirement: SecRequirement?
    let flags = SecCSFlags()
    guard SecStaticCodeCreateWithPath(url as CFURL, flags, &code) == errSecSuccess, let code,
      SecRequirementCreateWithString("anchor apple generic" as CFString, flags, &requirement)
        == errSecSuccess,
      let requirement
    else { return false }
    return SecStaticCodeCheckValidity(code, flags, requirement) == errSecSuccess
  }

  private init?(installed url: URL) {
    guard let id = Bundle(url: url)?.bundleIdentifier,
      NSRunningApplication.runningApplications(withBundleIdentifier: id).isEmpty,
      Self.trusted(url, id: id)
    else { return nil }
    app = nil
    window = nil
    self.url = url
    self.id = id
    name = FileManager.default.displayName(atPath: url.path)
  }

  // Resolve only an exact name or bundle ID. No paths, documents, URLs,
  // arguments, ambiguous candidates, or installed-app inventory in a view.
  static func find(_ query: String, in running: [NSRunningApplication]) -> Self? {
    guard !query.isEmpty, query.count <= 200,
      !query.contains(where: { "/:\\".contains($0) || $0.isNewline })
    else { return nil }
    func matches(_ name: String?) -> Bool { name?.caseInsensitiveCompare(query) == .orderedSame }
    let open = running.filter { matches($0.bundleIdentifier) || matches($0.localizedName) }
    if !open.isEmpty {
      guard open.count == 1, let app = open.first, Focus.access(app) != .blocked else { return nil }
      return Self(app)
    }
    var candidates: [URL] = []
    for folder in folders {
      let fm = FileManager.default
      let urls = try? fm.contentsOfDirectory(
        at: URL(fileURLWithPath: folder), includingPropertiesForKeys: nil,
        options: [.skipsHiddenFiles])
      for url in urls ?? [] where url.pathExtension == "app" {
        if matches(url.deletingPathExtension().lastPathComponent)
          || matches((fm.displayName(atPath: url.path) as NSString).deletingPathExtension)
          || matches(Bundle(url: url)?.bundleIdentifier)
        {
          candidates.append(url)
        }
      }
    }
    guard candidates.count == 1, let url = candidates.first else { return nil }
    return Self(installed: url)
  }

  var available: Bool {
    if let app {
      return !app.isTerminated && Focus.access(app) != .blocked
        && (window == nil || attribute(window, kAXRoleAttribute) as? String == kAXWindowRole)
    }
    guard let url else { return false }
    return NSRunningApplication.runningApplications(withBundleIdentifier: id).isEmpty
      && Self.trusted(url, id: id)
  }

  @MainActor func perform(_ gate: InputGate, version: Int) async -> ResultInfo {
    guard available, gate.current(version) else { return .changed }
    var destination = app
    if let url {
      // Submit while the input gate owns this version. Completion can
      // arrive after a takeover, in which case it grants no new input.
      var done = false
      let options = NSWorkspace.OpenConfiguration()
      options.activates = true
      options.promptsUserIfNeeded = false
      options.createsNewApplicationInstance = false
      guard
        gate.submit(
          version,
          {
            NSWorkspace.shared.openApplication(at: url, configuration: options) { launched, _ in
              DispatchQueue.main.async {
                destination = launched
                done = true
              }
            }
            return true
          })
      else { return .changed }
      let deadline = ContinuousClock.now + .seconds(5)
      while !done && gate.current(version) && .now < deadline {
        try? await Task.sleep(nanoseconds: 25_000_000)
      }
      guard let launched = destination, launched.bundleURL == url, launched.bundleIdentifier == id,
        Focus.access(launched) == .interactive
      else { return .unknown }
    } else if let app, !app.isActive {
      guard gate.submit(version, { app.activate(options: []) }) else {
        return .blocked("The app did not accept activation. Check the current view.")
      }
    }
    guard let destination else { return .changed }
    let deadline = ContinuousClock.now + .milliseconds(1600)
    while gate.current(version) && .now < deadline {
      if NSWorkspace.shared.frontmostApplication?.processIdentifier == destination.processIdentifier
      {
        if let window {
          guard
            gate.submit(
              version,
              {
                AXUIElementSetMessagingTimeout(window, 0.12)
                return AXUIElementPerformAction(window, kAXRaiseAction as CFString) == .success
              })
          else { return .unknown }
          while gate.current(version) && .now < deadline {
            if let now = Focus(), now.app.processIdentifier == destination.processIdentifier,
              same(now.window, window)
            {
              return ResultInfo(
                status: "applied",
                reason: "Selected the other window only. No control was clicked. Use the new view.")
            }
            try? await Task.sleep(nanoseconds: 25_000_000)
          }
          return .unknown
        }
        let process = AXUIElementCreateApplication(destination.processIdentifier)
        if element(process, kAXFocusedWindowAttribute) != nil {
          return ResultInfo(status: "applied", reason: "App and its window are in front.")
        }
      }
      try? await Task.sleep(nanoseconds: 30_000_000)
    }
    if window == nil,
      NSWorkspace.shared.frontmostApplication?.processIdentifier == destination.processIdentifier
    {
      return ResultInfo(
        status: "applied",
        reason: "App active but no focused window. Use its menu bar to open a window.")
    }
    return .unknown
  }
}
