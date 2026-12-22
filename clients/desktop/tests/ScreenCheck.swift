import AVFoundation
import AppKit

// Run from the Dock app's actual service and control panel. The capture
// filter accepts only the child test window. No user image goes to a model.
enum ScreenCheck {
    @MainActor static func showCard() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 360, height: 180),
            styleMask: [.titled], backing: .buffered, defer: false)
        window.title = "Jeeves · 本机录屏检查"
        window.animationBehavior = .none
        window.center()
        window.backgroundColor = .systemBlue
        window.orderFrontRegardless()
        Timer.scheduledTimer(withTimeInterval: 0.65, repeats: true) { _ in
            window.backgroundColor = window.backgroundColor == .systemBlue ? .systemOrange : .systemBlue
        }
        Timer.scheduledTimer(withTimeInterval: 12, repeats: false) { _ in app.terminate(nil) }
        app.run()
    }

    @MainActor static func run() async -> String {
        let allowed = CGPreflightScreenCaptureAccess()
        guard allowed || Capture.requestAccess() else { return "录屏权限未生效。" + Capture.accessHint }
        let card = Process()
        card.executableURL = Bundle.main.executableURL
        card.arguments = ["--screen-test-card"]
        card.standardInput = FileHandle.nullDevice
        card.standardOutput = FileHandle.nullDevice
        let capture = Capture()
        defer {
            capture.stop()
            if card.isRunning { card.terminate() }
        }
        do {
            try card.run()
            // During window animation Core Graphics and ScreenCaptureKit can
            // see different bounds. Wait for this child only, never a display.
            var stable = false
            for _ in 0..<30 where card.isRunning {
                let prior = Capture.frontWindow(card.processIdentifier)
                try await Task.sleep(nanoseconds: 100_000_000)
                if let prior, let now = Capture.frontWindow(card.processIdentifier), prior == now {
                    stable = true
                    break
                }
            }
            guard stable, card.isRunning else { throw ControlError("测试窗口尚未就绪") }
            try await capture.start(nil, windowOf: card.processIdentifier)
            var blue: TimeInterval?
            for _ in 0..<100 where card.isRunning {
                try await Task.sleep(nanoseconds: 50_000_000)
                guard let frame = capture.scene()?.frames.first, frame.display == 0,
                    let pixel = NSBitmapImageRep(cgImage: frame.image)
                        .colorAt(x: frame.image.width / 2, y: frame.image.height / 2)?.usingColorSpace(.sRGB)
                else { continue }
                if blue == nil, pixel.blueComponent > pixel.redComponent + 0.5 { blue = frame.time }
                if let blue, frame.time > blue, pixel.redComponent > pixel.blueComponent + 0.5 {
                    let size = "\(frame.image.width) × \(frame.image.height)"
                    let source = allowed ? "已有授权" : "本次授权"
                    return "录屏通过（\(source)）。\(size) 像素，已读取蓝色和橙色两帧，间隔 \(Int((frame.time - blue) * 1000)) 毫秒。未发送画面。"
                }
            }
            throw ControlError("未读到连续变化的测试画面")
        } catch {
            return "录屏检查失败。\(error.localizedDescription)"
        }
    }
}

enum InputCheck {
    // Developer build only. No event contents, samples, transcription or model traffic.
    @MainActor static func run() async -> String {
        let gate = InputGate()
        defer { gate.stop() }
        do {
            for permission in [DevicePermission.accessibility, .input, .microphone] where !permission.allowed {
                throw ControlError("\(permission.name)未授权")
            }
            guard let dock = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock").first,
                attribute(AXUIElementCreateApplication(dock.processIdentifier), kAXRoleAttribute) as? String
                    == kAXApplicationRole
            else { throw ControlError("无法通过辅助功能访问 Dock") }
            try gate.monitor()
            let rate = try await Microphone.check(AVCaptureDevice.default(for: .audio))
            guard gate.available else { throw ControlError("接管监控未生效") }
            return "输入检查通过。已通过辅助功能访问 Dock，接管监控已启用，收到 \(Int(rate)) Hz 的麦克风采样。测试已停止，未保存或发送录音。"
        } catch {
            return "输入检查失败。\(error.localizedDescription)"
        }
    }
}
