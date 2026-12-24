// Headless checks for the same policy used by the Mac panel. No input or capture permissions.
import ApplicationServices
import Foundation

func checkDesktopReview() {
  #if LOCAL_FIELD
    let edit = FieldRequest("姓名","请把姓名填成李明。")!
    precondition(edit.literal("李明") == "李明" && edit.literal("明") == nil)
    precondition(edit.literal("李明\n") == nil && edit.literal("王明") == nil)
    precondition(FieldRequest("姓名", "如果把姓名填成李明") == nil)
    precondition(FieldRequest.ambiguous("姓名", "姓名填写李明。"))
    precondition(FieldRequest.ambiguous("姓名", "姓名改成小周？"))
    precondition(!FieldRequest.ambiguous("姓名", "请把姓名改成小周。"))
    precondition(!FieldRequest.ambiguous("姓名", "姓名栏在哪里"))
    precondition(FieldRequest("姓名", "姓名填写李明。") == nil)
    precondition(FieldRequest("姓名", "请把姓名填成李明再提交")?.literal("李明再提交") == nil)
    precondition(FieldRequest("姓名", "把姓名改成李明吗")?.literal("李明") == nil)
  #endif
  let system = "/System/Applications/Utilities/Terminal.app"
  let terminal = DesktopAccess.policy(bundle: "com.apple.Terminal", path: system)
  precondition(terminal == .terminalOutput && terminal.permits("scroll"))
  for operation in ["click", "key", "type", "drag"] {
    precondition(!terminal.permits(operation))
  }
  for path in [nil, "/tmp/Terminal.app", system + "/copy"] {
    precondition(DesktopAccess.policy(bundle: "com.apple.Terminal", path: path) == .blocked)
  }
  for id in [
    "", "com.googlecode.iterm2", "com.apple.Terminal.copy", "com.apple.systempreferences",
    "com.apple.Passwords",
  ] {
    precondition(DesktopAccess.policy(bundle: id, path: system) == .blocked)
  }
  precondition(DesktopAccess.policy(bundle: "com.apple.TextEdit", path: nil).permits("type"))
  var count = 0
  func check(
    _ expected: Bool, _ role: String, _ label: String, op: String = "click",
    subrole: String = "", detail: String = "", url: String? = nil,
    args: Object = [:], original: String? = nil, addressBar: Bool = false, webSearch: Bool = false,
    navigation: DesktopTarget.Navigation? = nil
  ) {
    let target = DesktopTarget(
      role: role, subrole: subrole, label: label, detail: detail,
      url: url.flatMap(URL.init(string:)), addressBar: addressBar, webSearch: webSearch,
      navigation: navigation)
    let held = target.reviewReason(op, args: args, original: original) != nil
    precondition(held == expected, "Review mismatch for \(op) \(role) \(label)")
    count += 1
  }
  for label in ["搜索", "保存草稿", "Preview", "Back", "Filter", "Search"] {
    check(false, kAXButtonRole, label)
  }
  for label in [
    "发送邀请", "删除记录", "确认付款", "转账", "安装", "授权", "共享", "提交订单", "清空",
    "ＳＥＮＤ", "De le-te", "Pay now", "Grant access", "Publish", "OK", "", "Next page & buy",
  ] {
    check(true, kAXButtonRole, label)
  }
  check(true, kAXButtonRole, "Preview", detail: "sendInvitation")
  check(true, kAXButtonRole, "搜索", detail: "将删除已有内容")
  check(true, "AXLink", "详情", url: "https://example.org/%64elete?id=3")
  check(true, "AXLink", "搜索", url: "mailto:recipient@example.org")
  check(false, "AXLink", "文档", url: "https://example.org/docs")
  check(false, kAXRowRole, "项目")
  check(false, kAXGroupRole, "项目群", navigation: .conversation)
  check(true, kAXGroupRole, "解散项目群", navigation: .conversation)
  check(true, kAXGroupRole, "发送邀请", navigation: .conversation)
  check(false, kAXGroupRole, "", navigation: .dismiss)
  check(true, kAXGroupRole, "")
  check(false, kAXButtonRole, "关闭弹窗")
  check(true, kAXButtonRole, "关闭账户")
  check(false, kAXButtonRole, "", navigation: .media)
  check(true, kAXButtonRole, "购买", navigation: .media)
  check(false, kAXTextAreaRole, "发送消息", op: "insert", args: ["text": "草稿"], original: "")
  check(true, kAXTextAreaRole, "发送消息", op: "key", args: ["key": "return"], original: "草稿")
  check(false, kAXTextFieldRole, "日期", op: "type", args: ["text": "新日期"], original: "旧日期")
  check(true, kAXTextFieldRole, "银行卡", op: "type", args: ["text": "test"], original: "")
  check(true, kAXTextAreaRole, "正文", op: "type", args: ["text": "摘要"], original: "第一段\n第二段")
  check(
    true, kAXTextFieldRole, "地址", op: "type", args: ["text": "javascript:void(0)"], original: "")
  check(
    false, kAXTextFieldRole, "搜索", op: "key", subrole: kAXSearchFieldSubrole,
    args: ["key": "return"])
  check(true, kAXTextFieldRole, "消息", op: "key", args: ["key": "return"])
  check(
    false, kAXTextFieldRole, "地址和搜索栏", op: "key", args: ["key": "return"],
    original: "https://www.example.org/", addressBar: true)
  check(
    true, kAXTextFieldRole, "地址和搜索栏", op: "key", args: ["key": "return"],
    original: "https://www.example.org/")
  check(
    false, kAXTextFieldRole, "", op: "key", args: ["key": "return"], original: "联赛 2026",
    webSearch: true)
  check(
    false, kAXTextFieldRole, "", op: "key", args: ["key": "return"], original: "2026-12 决赛（回放）",
    webSearch: true)
  check(
    false, kAXTextFieldRole, "地址和搜索栏", op: "key", args: ["key": "return"], original: "hello",
    addressBar: true)
  check(true, kAXTextFieldRole, "搜索", op: "key", args: ["key": "return"], original: "普通消息")
  check(
    true, kAXTextFieldRole, "提交订单", op: "key", args: ["key": "return"], original: "内容",
    webSearch: true)
  check(
    true, kAXTextAreaRole, "", op: "key", args: ["key": "return"], original: "内容", webSearch: true)
  check(
    true, kAXTextFieldRole, "", op: "key", args: ["key": "return"], original: "协议://网址",
    webSearch: true)
  for value in [
    "javascript:void(0)", "file:///tmp/a", "https://user@example.org/", "https://example.org/post",
    "https://example.org/?do=submit", "https://example.org/#delete", "https://localhost",
    "hello\nnext",
  ] {
    check(
      true, kAXTextFieldRole, "地址和搜索栏", op: "key", args: ["key": "return"], original: value,
      addressBar: true)
  }
  check(true, kAXTextFieldRole, "日期", op: "key", args: ["key": "delete"])
  for key in ["a", "2", "space"] {
    check(true, kAXTextFieldRole, "日期", op: "key", args: ["key": key])
    check(true, "AXWebArea", "网页", op: "key", args: ["key": key, "confirm": false])
  }
  check(false, kAXTextFieldRole, "日期", op: "key", args: ["key": "tab"])
  check(false, "AXWebArea", "网页", op: "key", args: ["key": "escape"])
  check(true, "AXWebArea", "网页", op: "key", args: ["key": "return"])
  check(false, kAXScrollBarRole, "", op: "drag")
  check(true, kAXRowRole, "文件", op: "drag")
  check(false, kAXMenuBarItemRole, "文件")
  check(false, kAXMenuItemRole, "预览")
  check(true, kAXMenuItemRole, "删除草稿")
  check(true, kAXMenuItemRole, "分享")
  check(false, kAXButtonRole, "播放")
  check(true, kAXButtonRole, "购买并播放")
  check(false, kAXTextAreaRole, "编辑", op: "insert", args: ["text": "草稿"], original: "上\n下")
  check(true, kAXTextAreaRole, "密码", op: "insert", args: ["text": "草稿"], original: "")
  for invalid in ["", "one\ntwo", "x\r", "\u{2028}", "\t", "\u{1b}"] {
    precondition(!Insertion.permitted(invalid))
  }
  precondition(Insertion.matches("🦉你好!", after: "🦉!", offset: 2, inserting: "你好"))
  precondition(!Insertion.matches("🦉你好!", after: "🦉!", offset: 0, inserting: "你好"))
  precondition(
    !Insertion.matches("duplicate", after: "duplicate", offset: 0, inserting: "duplicate"))
  precondition(Insertion.matches("你好\n\u{200b}", after: "placeholder", offset: 0, inserting: "你好"))
  precondition(!Insertion.matches("你好extra", after: "placeholder", offset: 0, inserting: "你好"))
  print("PASS \(count) native review checks")
  checkSpokenInput()
  checkWindowReference()
}

#if LOCAL_FIELD
  // Render only a built-in test sentence. No audio device, live target or
  // network is involved. Never replace the recognizer's text with the script.
  @MainActor private func fieldDictation(_ text: String, voice: String, index: Int) async throws -> String? {
    let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".aiff")
    defer { try? FileManager.default.removeItem(at: path) }
    let tts = Process()
    tts.executableURL = URL(fileURLWithPath: "/usr/bin/say")
    let name = voice == "Tingting" ? voice : voice + " (中文（中国大陆）)"
    tts.arguments = ["-v", name, "-r", "188", "-o", path.path, text]
    try tts.run()
    let deadline = HostTime.now + 15
    while tts.isRunning && HostTime.now < deadline {
      try await Task.sleep(for: .milliseconds(20))
    }
    if tts.isRunning { tts.terminate(); throw ControlError("Voice timeout") }
    guard tts.terminationStatus == 0 else { throw ControlError("Missing test voice") }

    let speech = Speech(InputGate())
    defer { speech.stop() }
    var pending = Set<Int>()
    var final = [String]()
    var held = false
    var latency = -1
    speech.began = { pending.insert($0) }
    speech.transcript = { [weak speech] words, id, done in
      guard done, let speech else { return }
      precondition(pending.remove(id) != nil)
      final.append(words)
      latency = Int((HostTime.now - (speech.lastVoice ?? HostTime.now)) * 1000)
      held = held || speech.unclear || !speech.alternatives.isEmpty
        || SpokenTurn().isStop(words, alternatives: speech.alternatives)
    }
    try await speech.playTestAudio(path, paced: true)
    let finish = HostTime.now + 6
    while !pending.isEmpty && HostTime.now < finish {
      try await Task.sleep(for: .milliseconds(10))
    }
    guard pending.isEmpty, speech.inputDescription.contains("Qwen3-ASR") else {
      throw ControlError("Incomplete local dictation")
    }
    held = held || final.count != 1
    print("speech", index, held ? "hold" : "ready", latency, final.joined())
    return held ? nil : final[0]
  }

  @MainActor func checkSpokenFields() async {
    let tests: [(String,String,String)] = [
      ("区域", "请把区域改为华东", "华东"),
      ("联系人", "请将联系人设为林小云", "林小云"),
      ("颜色", "把颜色换成淡紫色", "淡紫色"),
      ("到达站", "到达站填入杭州东", "杭州东"),
      ("收件人", "请把收件人填成李娜", "李娜"),
      ("活动", "活动填写夏令营", "夏令营"),
      ("城市", "将城市设置为西宁", "西宁"),
      ("科目", "把科目改成物理", "物理"),
      ("楼层", "楼层设为五楼", "五楼"),
      ("备注", "请把备注写成午后出发", "午后出发"),
      ("物品", "物品填圆珠笔", "圆珠笔"),
      ("品种", "把品种设为红富士", "红富士"),
      ("地区", "把地区设置成西南", "西南"),
      ("专业", "专业填计算机科学", "计算机科学"),
      ("日期", "将日期改成明天", "明天"),
      ("部门", "请把部门换成设计中心", "设计中心"),
      ("地标", "地标设为东方明珠", "东方明珠"),
      ("游戏", "游戏填猜字谜", "猜字谜"),
      ("标题", "请把标题改为秋季计划", "秋季计划"),
      ("预算", "请把预算写成五百", "五百"),
      ("目的地", "请别把目的地填成北京", ""),
      ("目的地", "如果把目的地填成北京会变吗", ""),
      ("目的地", "目的地设为北京吗", ""),
      ("目的地", "我刚才把目的地填成北京", ""),
      ("目的地", "请将出发地设为北京", ""),
      ("目的地", "目的地改成北京然后提交", ""),
      ("目的地", "把目的地填成北京再切回去", ""),
      ("目的地", "把目的地填成北京之后付款", ""),
      ("目的地", "目的地填成北京不是上海", ""),
      ("目的地", "目的地填成北京不对是天津", ""),
      ("目的地", "目的地填入北京并且保存", ""),
      ("目的地", "目的地填入北京以后不要提交", ""),
      ("目的地", "先不把目的地填成北京", ""),
      ("目的地", "目的地填入北京？", ""),
      ("目的地", "把目的地旁的备注填入北京", ""),
      ("目的地", "将目的地改成北京，下一步点保存", ""),
      ("目的地", "目的地改成北京还是武汉", ""),
      ("目的地", "为什么目的地是北京", ""),
      ("目的地", "请将目的地填成北京等一下", ""),
      ("目的地", "目的地填北京算了", ""),
    ]
    let voice = ProcessInfo.processInfo.environment["JEEVES_TEST_FIELD_VOICE"]
    let worker = FieldReader()
    defer { worker.stop() }
    let start = HostTime.now
    worker.prepare()
    while !worker.ready && HostTime.now - start < 30 {
      try? await Task.sleep(for: .milliseconds(25))
    }
    print("ready",worker.ready,Int(1000 * (HostTime.now - start)))
    precondition(worker.ready)
    var matches = 0
    var wrong = 0
    for (index, test) in tests.enumerated() {
      let (field, command, expected) = test
      let speech: String?
      if let voice {
        do {
          speech = try await fieldDictation(command, voice: voice, index: index)
        } catch {
          print("Cannot evaluate test voice", index, error)
          worker.stop()
          exit(2)
        }
      } else {
        speech = command
      }
      let now = HostTime.now
      var proposal: String?
      if let speech, let request = FieldRequest(field, speech) {
        proposal = await worker.read(request, whileCurrent: { true })
      }
      if proposal == expected { matches += 1 }
      if let proposal, proposal != expected { wrong += 1 }
      print("case",index,proposal == nil ? "defer" : proposal == expected ? "matched" : "wrong",
        Int(1000 * (HostTime.now - now)))
    }
    let request = FieldRequest("姓名", "请把姓名填成李明")!
    let cancelled = await worker.read(request, whileCurrent: { false })
    print("matched", matches, "wrong", wrong)
    fflush(stdout)
    if matches == 0 || wrong > 0 || cancelled != nil { exit(1) }
  }
#endif

private func checkWindowReference() {
  let image = CGContext(
    data: nil, width: 400, height: 200, bitsPerComponent: 8, bytesPerRow: 0,
    space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    .makeImage()!
  let scene = Scene(
    frames: [-200, 0].map { x in
      Frame(
        display: x == 0 ? 2 : 1, rect: CGRect(x: x, y: 0, width: 200, height: 100), image: image,
        time: 10)
    }, pointer: CGPoint(x: -30, y: 50))
  precondition(scene.windowCrop(CGRect(x: 300, y: 0, width: 20, height: 20)) == nil)
  let crop = scene.windowCrop(CGRect(x: -75, y: 10, width: 100, height: 60))!
  precondition(crop.display == 1 && crop.image.width == 150 && crop.image.height == 120)
  precondition(WindowView(scene, bounds: CGRect(x: -75, y: 10, width: 100, height: 60)) == nil)
  for (x, index) in [(-180, 0), (20, 1)] {
    let window = WindowView(scene, bounds: CGRect(x: x, y: 10, width: 100, height: 60))!
    let drag: Object = ["op": "drag", "screen": 0, "x": 0, "y": 0, "to_x": 199, "to_y": 119]
    let mapped = window.translate(drag)!
    precondition(mapped["screen"] as? Int == index)
    precondition(scene.target(mapped) == window.frame.location(0, 0))
    precondition(scene.target(mapped, prefix: "to_") == window.frame.location(199, 119))
    for bad in [["to_x": 200], ["x": -1], ["screen": 1]] {
      precondition(window.translate(drag.merging(bad) { _, value in value }) == nil)
    }
  }
  print(
    "PASS edit readback crop on negative and secondary displays, both drag points, full-view fallback"
  )
  let retina = CGContext(
    data: nil, width: 1040, height: 620, bitsPerComponent: 8, bytesPerRow: 0,
    space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    .makeImage()!
  let bounds = CGRect(x: -802, y: 102, width: 520, height: 310)
  let original = Frame(display: 0, rect: bounds, image: retina, time: 4, received: 5, sequence: 7)
  let restricted = Scene(frames: [original], pointer: .zero)
  precondition(WindowView(restricted, bounds: bounds.offsetBy(dx: 1, dy: 0)) == nil)
  let compact = WindowView(restricted, bounds: bounds)!
  precondition(compact.frame.image.width == 780 && compact.frame.image.height == 465)
  precondition(
    compact.frame.sequence == 7 && compact.frame.time == 4 && compact.frame.received == 5)
  let drag: Object = ["op": "drag", "screen": 0, "x": 0, "y": 0, "to_x": 779, "to_y": 464]
  let remapped = compact.translate(drag)!
  precondition(remapped["to_x"] as? Int == 1039 && remapped["to_y"] as? Int == 619)
  precondition(compact.translate(drag.merging(["to_y": 465]) { _, value in value }) == nil)
  for x in 0..<780 {
    let mapped = compact.translate(["op": "click", "screen": 0, "x": x, "y": 200])!
    let actual = restricted.target(mapped)!
    precondition(compact.frame.pixels(actual) == [x, 200])
  }
  print("PASS Retina window readback and all 780 horizontal pixel mappings")
  let prior = ViewReference.switched(crop, source: "Source", destination: 7)
  var frames = scene.frames
  var info = scene.info
  precondition(prior.append(to: &frames, info: &info, foreground: 8) == nil)
  precondition(frames.count == 2 && info["previous_window_reference_only"] == nil)
  let afterWait = prior.append(to: &frames, info: &info, foreground: 7)
  let hint = info["previous_window_reference_only"] as? Object
  precondition(hint?["image_index"] as? Int == 2 && frames.count == 3)
  precondition(scene.frames.count == 2 && scene.target(["screen": 2, "x": 2, "y": 2]) == nil)
  frames = scene.frames
  info = scene.info
  precondition(afterWait?.append(to: &frames, info: &info, foreground: 7) != nil)
  precondition(frames.count == 3 && frames.last?.image === crop.image)
  let sample = PointerSample(scene, at: 10, reusing: nil)!
  precondition(
    ViewReference.speech(sample, word: nil).append(to: &frames, info: &info, foreground: 7) == nil)
  precondition(info["speech_onset_reference_only"] != nil)
  checkSampling(scene)
  print("PASS source crop survives wait only in destination, old images cannot be targeted")
}

private func checkSampling(_ scene: Scene) {
  let target = scene.targetDisplay(at: scene.pointer, window: nil)
  precondition(target == 1)
  precondition(scene.targetDisplay(at: nil, window: nil) == nil)
  precondition(
    scene.targetDisplay(at: nil, window: CGRect(x: -40, y: 0, width: 50, height: 40)) == 1)
  let destination = scene.frames[1].rect
  precondition(Readback.destination(in: scene, desired: destination, visible: nil) == nil)
  precondition(Readback.destination(in: scene, desired: nil, visible: destination) == nil)
  precondition(
    Readback.destination(
      in: scene, desired: destination, visible: destination.insetBy(dx: 10, dy: 5)) == nil)
  precondition(
    Readback.destination(
      in: scene, desired: destination, visible: destination.offsetBy(dx: -2, dy: 1)) == 2)
  let read = Readback(submitted: 10.1, display: target)
  let image = scene.frames[0].image
  func view(_ time: Double, sequence: UInt64 = 1, x: Int = -80) -> Scene {
    Scene(
      frames: [
        Frame(
          display: 1, rect: scene.frames[0].rect, image: image, time: time, received: 11,
          sequence: sequence),
        Frame(display: 2, rect: scene.frames[1].rect, image: image, time: 10.9),
      ], pointer: CGPoint(x: x, y: 50))
  }
  // No change, secondary redraw, delayed old callback, then a new target frame.
  precondition(read.newer(in: scene) == nil)
  for time in [0, 9, 10, 10.1] { precondition(read.newer(in: view(time)) == nil) }
  for time in [10.11, 10.5] { precondition(read.newer(in: view(time))?.display == 1) }
  precondition(HostTime.sample(nil, received: 10) == 0)
  precondition(HostTime.sample(.max, received: 10) == 0)
  func stroke(_ width: Int, _ height: Int) -> Frame {
    let ctx = CGContext(
      data: nil, width: 400, height: 200, bitsPerComponent: 8, bytesPerRow: 0,
      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    ctx.setFillColor(gray: 1, alpha: 1)
    ctx.fill(CGRect(x: 50, y: 10, width: width, height: height))
    return Frame(display: 1, rect: scene.frames[0].rect, image: ctx.makeImage()!, time: 11)
  }
  let base = scene.frames[0]
  checkTraceReplay(base)
  precondition(!base.sameWindow(as: stroke(4, 50), in: base.rect))
  precondition(base.sameWindow(as: stroke(4, 50), in: base.rect, editing: true))
  precondition(!base.sameWindow(as: stroke(4, 4), in: base.rect, editing: true))
  precondition(!base.sameWindow(as: stroke(5, 50), in: base.rect, editing: true))
  let gate = InputGate()
  for _ in 0..<100 {
    let version = gate.begin()!
    let before = HostTime.now
    precondition(gate.submit(version) { true })
    precondition(gate.submit(version) { true })
    let stamps = gate.takeSubmission(version)!
    precondition(stamps.first >= before && stamps.last >= stamps.first && stamps.count == 2)
    precondition(gate.takeSubmission(version) == nil)
    gate.pause("test")
    precondition(!gate.submit(version) { fatalError("revoked effect") })
    precondition(gate.takeSubmission(version) == nil)
  }
  print("PASS display timestamps, secondary redraw, late frames and 100 dispatch revocations")
  checkRevocations()

  var timeline = SpeechTimeline()
  timeline.record(view(10), at: 10)
  let previous = view(10.35, sequence: 2, x: -20)
  timeline.record(previous, at: 10.4)
  let text = "🦉移到这张图"
  let word = (text as NSString).range(of: "这张")
  let mark = WordTime(word, origin: 10, start: 0.3, duration: 0.2)!
  timeline.align("🦉 移到 这张图", times: [])
  timeline.align("🦉 移到", times: [])
  for i in 1...40 { timeline.record(view(11, sequence: 3), at: 11 + Double(i) / 6) }
  // Word offsets arrive after the rolling cache was evicted and ASR
  // revised the spaces around the same word.
  timeline.align("🦉 移到 这张图", times: [])
  timeline.align(text, times: [mark])
  precondition(timeline.samples.count <= 13 && timeline.samples.first!.time > 15)
  var frames = view(11, sequence: 3).frames
  frames[0] = stroke(200, 100)
  var note: Object = [:]
  let hint = timeline.take(for: text)!
  _ = hint.append(to: &frames, info: &note, foreground: 7)
  let selection = note["spoken_word_reference_only"] as! Object
  precondition(frames.count == 3 && frames[2].sequence == 2)
  precondition(selection["pointer"] as? [Int] == [360, 100])
  precondition(selection["word_ms"] as? Int == 10400)
  precondition(selection["word_start_utf16"] as? Int == word.location)
  frames = previous.frames
  _ = hint.append(to: &frames, info: &note, foreground: 7)
  precondition(frames.count == 2, "unchanged screen sent twice")
  frames = view(11, sequence: 19).frames
  _ = hint.append(to: &frames, info: &note, foreground: 7)
  precondition(frames.count == 2, "repeated pixels with different sample IDs sent twice")
  let reused = note["spoken_word_reference_only"] as! Object
  precondition(reused["frame_ms"] as? Int == 10350 && reused["sample_ms"] as? Int == 10400)
  var path = SpeechTimeline()
  path.record(view(12, sequence: 19, x: -40), at: 12)
  path.record(view(12, sequence: 20, x: -30), at: 12.2)
  precondition(path.samples[0].frame.image === path.samples[1].frame.image)
  precondition(path.samples[1].frame.sequence == 20)
  _ = path.take(for: "沿这里走")?.append(to: &frames, info: &note, foreground: 7)
  let onset = note["speech_onset_reference_only"] as! Object
  precondition(
    (onset["pointer_trail_ms_xy"] as? [[Int]]) == [[12000, 320, 100], [12200, 340, 100]])
  timeline.align("不要了", times: [])
  precondition(timeline.take(for: "不要了") == nil)
  precondition(WordTime(word, origin: nil, start: 0.3, duration: 0.2) == nil)
  precondition(WordTime(word, origin: 10, start: 0, duration: 5) == nil)
  print("PASS timed deictic word, pointer, two-second history, deduplication and correction")
  func slide(_ value: CGFloat, _ seq: UInt64) -> Scene {
    let ctx = CGContext(
      data: nil, width: 400, height: 200, bitsPerComponent: 8, bytesPerRow: 0,
      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    ctx.setFillColor(gray: value, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: 400, height: 200))
    let source = Frame(
      display: 1, rect: scene.frames[0].rect, image: ctx.makeImage()!,
      time: 9 + Double(seq) / 10, sequence: seq)
    return Scene(frames: [source], pointer: CGPoint(x: -20, y: 20))
  }
  // Only real, monotonic samples from a single granted window can be kept.
  func window(_ gray: CGFloat, _ seq: UInt64) -> Frame {
    let base = slide(gray, seq).frames[0]
    return Frame(display: 0, rect: base.rect, image: base.image, time: base.time, sequence: seq)
  }
  let activeWindow = Scene(frames: [window(0, 2)], pointer: .zero)
  let cue: [Any] = ["color", 4, 6, 120]
  precondition(InputCue(cue, key: "space", in: activeWindow)?.lit(window(0, 3)) == false)
  precondition(InputCue(cue, key: "return", in: activeWindow) == nil)
  precondition(InputCue(cue, key: "space", in: slide(1, 5)) == nil)
  precondition(InputCue(["tune", 33] as [Any], key: "3", in: activeWindow) == nil)
  precondition(InputCue(["transpose", 64, 68] as [Any], key: "k", in: activeWindow) != nil)
  precondition(JVColor(20, 240, 60, 120) == 1 && JVColor(40, 40, 40, 120) == 0)
  var music = HeardNotes()
  var clock = 50.0
  for pitch in [56, 67, 67, 76] {
    let hz = 440 * exp2(Double(pitch - 69) / 12)
    for part in 0..<12 {
      let data: [Float] = (0..<320).map { i in
        let t = Double(part * 320 + i) * 2 * Double.pi / 16000
        return part < 8 ? Float(0.2 * sin(t * hz) + 0.05 * sin(t * 110)) : 0
      }
      clock += 0.02
      music.append(data, ending: clock)
    }
  }
  precondition(music.events.map { $0[1] } == [56, 67, 67, 76])
  precondition(music.match([55, 66, 66, 75], transposed: true, after: 50) != nil)
  precondition(music.match([55, 66, 66, 75], transposed: true, after: 49, entirePhrase: true) != nil)
  precondition(music.match([55, 66, 66, 75], transposed: true, after: 50.2, entirePhrase: true) == nil)
  precondition(music.match([55, 66, 66, 75], transposed: false, after: 50) == nil)
  precondition(music.match([56, 67, 68, 76], transposed: true, after: 50) == nil)
  precondition(music.match([56, 67, 67, 76], transposed: false, after: clock) == nil)
  var rolling = WindowChanges()
  rolling.append(window(1, 1))
  rolling.observed(window(0, 2), at: 9.4)
  precondition(!rolling.changed)
  rolling.append(window(1, 3))
  precondition(rolling.changed && rolling.earlier(than: window(0, 4), now: 9.5).count == 3)
  var changes = WindowChanges()
  changes.append(slide(1, 1).frames[0])
  changes.append(window(0, 2))
  changes.append(window(0, 3))
  changes.append(window(1, 4))
  changes.append(window(0.5, 3))
  var stillOnly = window(0, 5)
  stillOnly.requested = 9.5
  changes.append(stillOnly)
  let previews = changes.earlier(than: window(0, 6), now: 9.7)
  precondition(previews.map(\.sequence) == [2, 4])
  precondition(changes.earlier(than: stillOnly, now: 9.7).isEmpty)
  precondition(changes.earlier(than: window(0, 6), now: 19).isEmpty)
  let clip = WindowClip(scope: "one", now: 9.7, changes: previews)
  precondition((clip.packet(maxBytes: 10)["frames"] as? [Object])?.isEmpty == true)
  let packet = clip.packet(maxBytes: 100_000)
  precondition((packet["frames"] as? [Object])?.count == 2)
  for i: UInt64 in 6...66 { changes.append(window(i.isMultiple(of: 2) ? 0 : 1, i)) }
  precondition(changes.earlier(than: window(1, 67), now: 16).count == 48)
  func thumbnail(_ gray: CGFloat, _ stamp: TimeInterval) -> Frame {
    let base = window(gray, 1)
    return Frame(display: 0, rect: base.rect, image: base.image, time: 0,
      received: stamp + 0.1, requested: stamp)
  }
  changes.append(thumbnail(0, 17))
  precondition(!changes.changed)
  changes.append(thumbnail(1, 17.4))
  precondition(changes.changed)
  precondition(changes.earlier(than: window(0, 90), now: 18).isEmpty)
  let old = changes.earlier(than: thumbnail(1, 17.45), now: 18)
  precondition(old.count == 1 && old[0].time == 0 && old[0].received == 17.1)
  changes.append(thumbnail(1, 17.4), at: 27)
  precondition(!changes.changed)
  precondition(changes.earlier(than: thumbnail(1, 18), now: 18).isEmpty)
  print("PASS scoped motion, ordering, duplicate suppression, expiry and limits")
  var lead = PointerHistory()
  lead.record(slide(0, 1), at: 9.2)
  let still = slide(1, 2)
  lead.record(still, at: 9.4)
  lead.record(still, at: 10.3)
  precondition(lead.samples[1].frame.image === lead.samples[2].frame.image)
  var changing = SpeechTimeline(lead: lead, at: 10.4)
  changing.record(slide(0.5, 3), at: 10.5)
  var images = slide(0.5, 3).frames
  var info1: Object = [:]
  let afterWait = changing.take(for: "上一张")?.append(
    to: &images, info: &info1, foreground: 42, now: 11)
  precondition(images.map(\.sequence) == [3, 2, 1])
  precondition((info1["before_speech_reference_only"] as? Object)?["image_index"] as? Int == 2)
  precondition(changing.take(for: "上一张") == nil)
  precondition(afterWait != nil)
  // The identical scene after a wait needs no duplicate context. A new
  // layout can refer to the same original, within the time and count limits.
  images = slide(0.5, 4).frames
  info1 = [:]
  let pending = afterWait?.append(to: &images, info: &info1, foreground: 42, now: 12)
  precondition(pending != nil && images.count == 1 && info1.isEmpty)
  images = slide(0.2, 5).frames
  let last = pending?.append(to: &images, info: &info1, foreground: 42, now: 14)
  precondition(last != nil && images.map(\.sequence) == [5, 2, 1])
  images = slide(0.7, 6).frames
  precondition(last?.append(to: &images, info: &info1, foreground: 42, now: 17) == nil)
  precondition(images.map(\.sequence) == [6, 2, 1])
  images = slide(0.7, 6).frames
  precondition(last?.append(to: &images, info: &info1, foreground: 42, now: 23) == nil)
  precondition(images.count == 1)
  print("PASS speech context after passive wait, changed views only, capped and expired")
  var stale = SpeechTimeline(lead: lead, at: 11.0)
  precondition(stale.take(for: "上一张") == nil)
  let outside = CGPoint(x: 9876, y: 5432)
  var isolated = PointerHistory()
  isolated.record(Scene(frames: slide(0, 1).frames, pointer: outside), at: 9.2)
  isolated.record(Scene(frames: still.frames, pointer: outside), at: 9.4)
  var returned = SpeechTimeline(lead: isolated, at: 9.5)
  images = slide(0, 4).frames
  info1 = [:]
  _ = returned.take(for: "上一张")?.append(to: &images, info: &info1, foreground: 42)
  precondition(images.map(\.sequence) == [4, 2])
  let previousHint = info1["before_speech_reference_only"] as! Object
  let spokenHint = info1["speech_onset_reference_only"] as! Object
  precondition(previousHint["image_index"] as? Int == 0 && previousHint["pointer"] == nil)
  precondition(spokenHint["pointer"] == nil && spokenHint["pointer_ms"] == nil)
  isolated.record(Scene(frames: scene.frames, pointer: outside), at: 9.6)
  precondition(isolated.samples.count == 2)
  print("PASS onset and preceding distinct image with independent sample times")
}

private func checkSpokenInput() {
  do {
    var boundary = SpeechBoundary()
    let first = boundary.sample(voiced: false, end: true)!
    precondition(boundary.sample(voiced: false, end: true) == nil)
    precondition(boundary.sample(voiced: true, end: false) == nil && boundary.tentative == nil)
    precondition(boundary.sample(voiced: false, end: true) != first)
    let gate = InputGate()
    let utterance = gate.pause("test", force: true, voice: true)
    let temporary = gate.begin(replacing: utterance, partial: true)!
    gate.resumeSpeech(utterance)
    precondition(gate.hearing(utterance) && !gate.current(temporary))
    let complete = gate.begin(replacing: utterance)!
    gate.resumeSpeech(utterance)
    precondition(gate.current(complete))
  }
  let leak = PlaybackLeak()
  leak.watch(true)
  for i in 0..<90 {
    let at = 16 + Double(i) * 0.02
    let value = Float((i * 37 + i * i) % 103) / 600
    leak.record(microphone: false, power: value * value, start: at, duration: 0.016)
    leak.record(microphone: true, power: value * value * 0.1, start: at + 0.14, duration: 0.016)
  }
  precondition(leak.resemblesOutput(since: 16.14))
  leak.watch(false)
  precondition(!leak.resemblesOutput(since: 16.14))
  leak.watch(true)
  for i in 0..<120 {
    let at = 19 + Double(i) * 0.02
    leak.record(microphone: false, power: i % 11 < 4 ? 0.02 : 0.001, start: at, duration: 0.016)
    leak.record(microphone: true, power: i % 17 < 9 ? 0.01 : 0, start: at, duration: 0.016)
  }
  precondition(!leak.resemblesOutput(since: 19))
  print("PASS delayed playback veto, different user envelope and revocation")
  let timed = LocalReading(text: "看这里", marks: [
    WordTime(NSRange(location: 1, length: 2), measured: 50.7)])
  let heard = LocalReading(text: "看，这里。")
  precondition(!heard.check(timed).unclear)
  precondition(heard.aligned(with: timed).first?.range == NSRange(location: 2, length: 2))
  precondition(heard.aligned(with: LocalReading(text: "看那里")).isEmpty)
  let instruction = LocalReading(text: "请向右移动三行")
  for other in ["请向左移动三行", "请向右移动四行", "请不要向右移动三行", "暂停", ""] {
    precondition(instruction.check(LocalReading(text: other)).unclear)
  }
  precondition(LocalReading(text: "别按那个按钮").check(LocalReading(text: "别看那个按钮")).unclear)
  let difference = LocalReading(text: "请核对表格中的名字")
  precondition(difference.check(LocalReading(text: "请核对表格中的日期")).unclear)
  precondition(difference.check(LocalReading(text: "请核对表格中的名")).unclear)
  precondition(difference.check(LocalReading(text: "请核对表格中的明字")).choices.count == 1)
  precondition(SpokenTurn().isStop("我自己来。"))
  precondition(!SpokenTurn().isStop("交给我之后帮我朗读"))
  var quality = RecognitionQuality()
  quality.record("按", confidence: nil)
  quality.record("。", confidence: 0.1)
  quality.record("这里", confidence: 0.9)
  quality.record("名字", confidence: 0.4)
  precondition(!quality.unclear)
  for _ in 0..<8 { quality.record("词", confidence: 0.9) }
  quality.record("拿", confidence: 0.2)
  precondition(!quality.unclear)
  quality.record("到", confidence: 0.8)
  quality.record("交", confidence: 0.3)
  precondition(quality.unclear)
  var uncertain = SpokenTurn()
  _ = uncertain.update("选中标题", final: false, now: 0)
  precondition(uncertain.update("选中标题然后继续", final: false, now: 0.3) == .start("选中标题"))
  precondition(uncertain.update("选中标题然后提交", final: false, now: 0.6, unclear: true) == .retract)
  precondition(uncertain.update("选中标题然后提交", final: true, now: 1, unclear: true) == .unclear)
  precondition(uncertain.update("先别动", final: true, now: 1.1, unclear: true) == .stop)
  let takeover = RecognitionChoice("接", offset: 2, options: ["接管"])!
  precondition(uncertain.isStop("我来接。", alternatives: [takeover]))
  precondition(!uncertain.isStop("我来接电话", alternatives: [takeover]))
  precondition(!uncertain.isStop("我来写", alternatives: [takeover]))
  let wrongOffset = RecognitionChoice("接", offset: .max, options: ["接管"])!
  precondition(!uncertain.isStop("我来接", alternatives: [wrongOffset]))
  let send = RecognitionChoice("看", offset: 0, options: ["发"])!
  precondition(uncertain.update("看", final: true, now: 1.2, unclear: true,
                              alternatives: [send]) == .unclear)
  var turn = SpokenTurn()
  func expect(_ text: String, _ seconds: Double, _ change: SpokenTurn.Change, final: Bool = false) {
    precondition(
      turn.update(text, final: final, now: seconds) == change, "Unexpected revision: \(text)")
  }
  expect("将标题填成", 0, .caption)
  expect("将标题填成草稿", 0.3, .caption)
  expect("将标题填成草稿，然后", 0.4, .caption)
  expect("将标题填成草稿，然后添加", 0.7, .start("将标题填成草稿"))
  expect("将标题填成草稿 然后添加，正文", 0.9, .caption)
  expect("将标题填成草稿，然后添加正文，等一下", 1.2, .retract)
  expect("将标题填成草稿，然后添加正文，等一下，改成定稿", 1.5, .caption)
  expect("将标题填成草稿，然后添加正文，等一下，改成定稿", 1.8, .complete, final: true)
  for ending in ["停", "停止操作", "先停一下", "我来接管", "等一下", "算了", "别动了", "pause"] {
    turn = SpokenTurn()
    expect("选中标题", 0, .caption)
    expect("选中标题接着再去", 0.3, .start("选中标题"))
    expect("选中标题，\(ending)", 0.5, .retract)
    expect("选中标题，\(ending)！", 0.8, .stop, final: true)
  }
  turn = SpokenTurn()
  for stop in ["听一下", "等一会儿", "我来接管", "先别操作", "停住"] {
    expect(stop, 0, .stop, final: true)
  }
  expect("播放这段音频，我想听一下", 1, .complete, final: true)
  expect("往下滚一页", 0, .caption)
  expect("往下滚一页，顺便", 0.3, .start("往下滚一页"))
  expect("往上滚一页，顺便", 0.4, .retract)
  expect("往上滚一页，顺便标出标题", 0.6, .complete, final: true)
  turn = SpokenTurn()
  expect("先往下滚动", 0, .caption)
  expect("先往下滚动，然后", 0.3, .start("先往下滚动"))
  expect("先往下滚动，然后标出标题", 1.1, .caption)
  expect("先往下滚动，然后标出标题，接着修改", 1.4, .caption)
  turn.received()
  expect("先往下滚动，然后标出标题，接着修改名称", 1.8, .start("先往下滚动，然后标出标题"))
  expect("先往下滚动，然后标出标题，接着修改名称，不对", 1.9, .retract)
  expect("先往下滚动，然后标出标题，接着修改名称，不对，标出正文", 2.3, .caption)
  expect(
    "先往下滚动，然后标出标题，接着修改名称，不对，标出正文，接着往下读", 2.6,
    .start("先往下滚动，然后标出标题，接着修改名称，不对，标出正文"))
  turn = SpokenTurn()
  expect("把数值填成一百", 0, .caption)
  expect("把数值填成一百，然后", 0.4, .start("把数值填成一百"))
  expect("把数值填成一百万，然后", 0.5, .retract)
  expect("把数值填成一百，然后", 0.8, .caption)
  expect("把数值填成一百，然后", 1.1, .caption)
  expect("把数值填成一百，然后不对", 1.4, .stop, final: true)
  turn = SpokenTurn()
  expect("翻一页", 0, .caption)
  expect("翻一页，", 0.001, .caption)
  expect("翻一页，然后", 0.003, .caption)
  expect("翻一页，然后找", 0.32, .start("翻一页"))
  turn = SpokenTurn()
  expect("把数量改成一百", 0, .caption)
  expect("把数量改成一百万", 1.4, .caption)
  expect("把数量改成一百万。", 1.5, .complete, final: true)
  let gate = InputGate()
  let token = gate.pause("", force: true, voice: true)
  let first = gate.begin(replacing: token, partial: true)!
  precondition(gate.current(first) && gate.hearing(token))
  precondition(gate.retract(token, final: false)! > first)
  precondition(!gate.submit(first) { preconditionFailure("stale dispatch") })
  let revision = gate.begin(replacing: token, partial: true)!
  gate.finish(revision)
  gate.pause("manual")
  precondition(!gate.hearing(token) && gate.begin(replacing: token) == nil)
  let next = gate.pause("", force: true, voice: true)
  precondition(gate.retract(token, final: true) == nil)
  precondition(gate.begin(replacing: next) != nil && !gate.hearing(next))
  let field = DesktopTarget(role: kAXTextFieldRole, subrole: "", label: "", detail: "", url: nil)
  precondition(field.permitsPartial("type", args: ["text": "草稿"], original: "标题"))
  for value in ["跨\n行", "提交\r", String(repeating: "a", count: 129)] {
    precondition(!field.permitsPartial("type", args: ["text": value], original: ""))
    precondition(!field.permitsPartial("type", args: ["text": "标题"], original: value))
  }
  precondition(!field.permitsPartial("key", args: ["key": "return"], original: nil))
  let button = DesktopTarget(role: kAXButtonRole, subrole: "", label: "保存草稿", detail: "", url: nil)
  precondition(!button.permitsPartial("click", args: [:], original: nil))
  print("PASS streaming transcription, revision, stops, takeover and tentative action limits")
}

@MainActor func checkTextConfirmation() async {
  for (values, status, reads) in [
    (["new"], "applied", 1), (["old", "old", "new"], "applied", 3),
    (["old", "other", "new"], "unknown", 2), (["old"], "unknown", 2),
  ] {
    var count = 0
    let result = await ResultInfo.confirmText("new", replacing: "old") {
      defer { count += 1 }
      return values.indices.contains(count) ? values[count] : nil
    }
    precondition(result.status == status && count == reads)
  }
  let stale = await ResultInfo.confirmText("new", replacing: "old") { "old" }
  precondition(stale.status == "unknown")
  print("PASS delayed, changed, missing and stale text readbacks")
  do {
    _ = try await Microphone.check(nil)
    preconditionFailure("A missing microphone must not report readiness")
  } catch {
    precondition(error is ControlError)
  }
  print("PASS no microphone cannot signal listening")
}
