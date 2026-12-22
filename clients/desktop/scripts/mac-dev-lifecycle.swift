import AppKit
import Darwin

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

let args = CommandLine.arguments
switch args.dropFirst().first {
case "quit" where args.count == 5:
    guard NSRunningApplication.runningApplications(withBundleIdentifier: args[2] + ".control").isEmpty else {
        fail("Close the desktop control bar before updating Jeeves.")
    }
    let apps = NSRunningApplication.runningApplications(withBundleIdentifier: args[2])
    let roots = [args[4], args[3] + "/clients/desktop/dist"]
    guard apps.allSatisfy({ app in
        guard let location = app.bundleURL?.resolvingSymlinksInPath().path else { return false }
        return roots.contains { location.hasPrefix($0 + "/") }
    }) else {
        fail("Quit the Jeeves app opened outside this checkout before opening this development build.")
    }
    for app in apps where !app.isTerminated && !app.terminate() {
        fail("macOS could not send a normal Quit request to the open Jeeves app.")
    }
    // A command-line run loop can retain a stale NSRunningApplication after
    // normal Quit. Signal zero only probes existence and sends no signal.
    func finished(_ app: NSRunningApplication) -> Bool {
        app.isTerminated || (app.processIdentifier > 0 && Darwin.kill(app.processIdentifier, 0) == -1 && errno == ESRCH)
    }
    let deadline = Date().addingTimeInterval(12)
    while !apps.allSatisfy(finished) && Date() < deadline {
        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
    }
    guard apps.allSatisfy(finished) else { fail("The open Jeeves app has not finished quitting.") }
case "swap" where args.count == 4:
    guard renamex_np(args[2], args[3], UInt32(RENAME_SWAP)) == 0 else {
        fail("Could not replace the development app: " + String(cString: strerror(errno)))
    }
default:
    fail("Expected quit or swap.")
}
