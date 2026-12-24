#if LOCAL_FIELD
  import AppKit
  import ApplicationServices

  // A local suggestion must quote the user's literal, for the *current* field.
  // This is an authorization check. It never manufactures a value on rejection.
  struct FieldRequest {
    let label: String
    let words: String
    private static let verbs = [
      "填成", "填为", "填写", "填入", "填", "改成", "改为", "设为", "设置成", "设置为", "换成", "写成", "写", "输入", "里输入",
    ]

    // Speech recognition can leave a full stop where the speaker asked a
    // question. Pause a bare label + assignment even if both decoders agree.
    static func ambiguous(_ label: String, _ speech: String) -> Bool {
      guard !label.isEmpty, speech.hasPrefix(label) else { return false }
      let rest = speech.dropFirst(label.count)
      return verbs.contains(where: rest.hasPrefix)
    }

    init?(_ label: String, _ speech: String) {
      var words = speech
      if let last = words.last, "。！.!".contains(last) { words.removeLast() }
      guard !label.isEmpty, label.count <= 16, words.count <= 56,
        words.allSatisfy({ $0.isLetter || $0.isNumber }),
        let span = words.range(of: label),
        ["把", "请把", "帮我把", "请帮我把", "将", "请将", "请在"].contains(
          String(words[..<span.lowerBound]))
      else { return nil }
      self.label = label
      self.words = words
    }

    func literal(_ suggestion: String) -> String? {
      guard let range = words.range(of: label) else { return nil }
      let value =
        suggestion.hasPrefix(label + "：")
        ? String(suggestion.dropFirst(label.count + 1)) : suggestion
      let tail = words[range.upperBound...]
      guard !value.isEmpty, value.count <= 32, tail.hasSuffix(value),
        Self.verbs.contains(String(tail.dropLast(value.count))),
        ![
          "然后", "接着", "并", "再", "之后", "以后", "不对", "不是", "算了", "取消", "别", "不要", "停止", "如果",
          "还是", "等一下", "提交", "保存", "发送", "删除", "吗", "呢",
        ].contains(where: value.contains)
      else { return nil }
      return value
    }
  }

  // The decoder has no authority over the target. Keep the AX handle, its
  // original value and identity here, from voice onset until the first view.
  struct SpokenField {
    let focus: Focus
    let node: AXUIElement
    let target: DesktopTarget
    let original: String

    init?(_ focus: Focus) {
      guard focus.binding == nil, focus.access == .interactive,
        let node = focus.field, !isSecure(node),
        let target = DesktopTarget.read(node), target.role == kAXTextFieldRole,
        !target.label.isEmpty, let text = attribute(node, kAXValueAttribute) as? String,
        text.count <= 64, !text.contains(where: \.isNewline), target.concern(editing: true) == nil
      else { return nil }
      self.focus = focus
      self.node = node
      self.target = target
      self.original = text
    }

    func matches(_ current: Focus, _ scene: Scene) -> Bool {
      focus.sameWindow(current) && same(current.field, node)
        && current.editableField(in: scene.frames) != nil
        && DesktopTarget.read(node) == target
        && attribute(node, kAXValueAttribute) as? String == original
    }
  }

  final class FieldReader {
    private var child: Process?
    private let input = Pipe()
    private let output = Pipe()
    private var buffer = Data()
    private(set) var ready = false
    private var sent = false
    private var suggestion: String?

    // Messages are short and newline delimited. Only one request can be
    // outstanding. A timeout closes this decoder for the current grant.
    @MainActor func prepare() {
      guard child == nil, let app = Bundle.main.executableURL else { return }
      let process = Process()
      process.executableURL = app.deletingLastPathComponent().appendingPathComponent("JeevesField")
      process.standardInput = input
      process.standardOutput = output
      process.standardError = FileHandle.nullDevice
      guard fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) != -1 else {
        return
      }
      output.fileHandleForReading.readabilityHandler = { [weak self] file in
        let bytes = file.availableData
        if bytes.isEmpty { file.readabilityHandler = nil }
        DispatchQueue.main.async { self?.receive(bytes) }
      }
      do {
        try process.run()
        child = process
      } catch { stop() }
    }

    private func receive(_ bytes: Data) {
      guard !bytes.isEmpty, bytes.count + buffer.count <= 1024 else {
        stop()
        return
      }
      buffer.append(bytes)
      guard buffer.last == 10 else { return }
      defer { buffer.removeAll(keepingCapacity: true) }
      if !ready, buffer == Data("ready\n".utf8) {
        ready = true
      } else if ready && sent && suggestion == nil,
        let word = try? JSONDecoder().decode(String.self, from: buffer)
      {
        suggestion = word
      } else {
        stop()
      }
    }

    @MainActor func read(_ request: FieldRequest, whileCurrent: () -> Bool) async -> String? {
      guard ready, !sent, child?.isRunning == true, whileCurrent() else { return nil }
      sent = true
      defer {
        sent = false
        suggestion = nil
      }
      do {
        var line = try JSONEncoder().encode([request.label, request.words])
        line.append(10)
        try input.fileHandleForWriting.write(contentsOf: line)
        let deadline = HostTime.now + 0.35
        while ready, whileCurrent(), HostTime.now < deadline {
          if let suggestion { return request.literal(suggestion) }
          try await Task.sleep(for: .milliseconds(5))
        }
      } catch {}
      stop()
      return nil
    }

    func stop() {
      ready = false
      output.fileHandleForReading.readabilityHandler = nil
      try? input.fileHandleForWriting.close()
      // EOF lets the decoder release Metal resources before backend shutdown.
      if let process = child {
        child = nil
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
          if process.isRunning { process.terminate() }
        }
      }
    }
  }
#endif
