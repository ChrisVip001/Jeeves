import AVFoundation
import AppKit

// These checks run in the same signed process that captures and applies input.
// A switch left over from a different build need not grant this process access.
enum DevicePermission: String, CaseIterable {
    case screen = "ScreenCapture"
    case accessibility = "Accessibility"
    case input = "ListenEvent"
    case microphone = "Microphone"

    var name: String {
        switch self {
        case .screen: return "录屏与系统录音"
        case .accessibility:
            if #available(macOS 27, *) { return "设备控制和数据访问" }
            return "辅助功能"
        case .input: return "输入监控"
        case .microphone: return "麦克风"
        }
    }

    var allowed: Bool {
        switch self {
        case .screen: return CGPreflightScreenCaptureAccess()
        case .accessibility: return AXIsProcessTrusted()
        case .input: return CGPreflightListenEventAccess()
        case .microphone: return AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
        }
    }

    func openSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_\(rawValue)") {
            NSWorkspace.shared.open(url)
        }
    }

    // Choosing a permission never starts a capture, shares the screen or
    // enables control. macOS handles the actual approval.
    @MainActor func request() {
        if !allowed {
            switch self {
            case .screen:
                _ = Capture.requestAccess()
                return
            case .accessibility, .input:
                if requestControl() { return }
            case .microphone:
                if AVCaptureDevice.authorizationStatus(for: .audio) == .notDetermined {
                    AVCaptureDevice.requestAccess(for: .audio) { _ in }
                    return
                }
            }
        }
        openSettings()
    }

    func requestControl() -> Bool {
        switch self {
        case .accessibility:
            let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true]
            return AXIsProcessTrustedWithOptions(options as CFDictionary)
        case .input: return allowed || CGRequestListenEventAccess()
        default: return false
        }
    }
}
