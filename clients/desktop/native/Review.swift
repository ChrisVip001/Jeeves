import AppKit
import ApplicationServices

// Only local accessibility evidence can make an input eligible for automatic
// dispatch. Keep the evidence with the proposal so a changed action cannot
// inherit a previous classification or a human approval.
struct DesktopTarget: Equatable {
  let role: String
  let subrole: String
  let label: String
  let detail: String
  let url: URL?
  var addressBar = false
  var webSearch = false
  enum Navigation { case conversation, dismiss, media, search }
  var navigation: Navigation?

  static let fields = [kAXTextFieldRole, kAXTextAreaRole, kAXComboBoxRole]

  // During an unfinished sentence, limit input to navigation and a
  // short, single-line field. No button presses, key events or approvals.
  func permitsPartial(_ op: String, args: Object, original: String?) -> Bool {
    switch op {
    case "click": return role == kAXTextFieldRole || role == kAXScrollBarRole
    case "type":
      guard role == kAXTextFieldRole, let original, let text = args["text"] as? String else {
        return false
      }
      return [original, text].allSatisfy {
        $0.count <= 128 && $0.rangeOfCharacter(from: .controlCharacters) == nil
          && !$0.contains(where: \.isNewline)
      }
    default: return false
    }
  }

  // Return the actionable owner as well as its local identity. Web views
  // often expose a label nested several groups below the press action.
  static func resolve(_ item: AXUIElement?) -> (node: AXUIElement, identity: Self)? {
    var node = item
    var caption = ""
    // Hit testing can return the icon or text inside a button or link.
    // Inspect the actual control, never classify such a child as inert.
    for _ in 0..<12 {
      guard let current = node, let role = attribute(current, kAXRoleAttribute) as? String,
        role != kAXWindowRole && role != kAXApplicationRole
      else { return nil }
      func string(_ key: String) -> String { attribute(current, key) as? String ?? "" }
      if [kAXStaticTextRole, kAXImageRole, kAXGroupRole, "AXHeading", "AXUnknown"].contains(role) {
        if role == kAXStaticTextRole && caption.isEmpty {
          caption = String(string(kAXValueAttribute).prefix(160))
        }
        if role == "AXHeading" && caption.isEmpty {
          caption = String(string(kAXTitleAttribute).prefix(160))
        }
        var actions: CFArray?
        let press =
          AXUIElementCopyActionNames(current, &actions) == .success
          && (actions as? [String])?.contains(kAXPressAction) == true
        if !press {
          node = element(current, kAXParentAttribute)
          continue
        }
      }
      let title = string(kAXTitleAttribute)
      let description = string(kAXDescriptionAttribute)
      let label = !title.isEmpty ? title : (!description.isEmpty ? description : caption)
      var detail = [description, string(kAXHelpAttribute), string(kAXIdentifierAttribute)]
      if fields.contains(role) { detail.append(string(kAXPlaceholderValueAttribute)) }
      if !fields.contains(role), !caption.isEmpty && caption != label { detail.append(caption) }
      let link = attribute(current, kAXURLAttribute)
      var identity = Self(
        role: role, subrole: string(kAXSubroleAttribute), label: label,
        detail: detail.joined(separator: " "),
        url: (link as? URL) ?? (link as? String).flatMap(URL.init(string:)))
      if role == kAXTextFieldRole,
        ["地址和搜索栏", "地址栏", "address and search bar", "address bar", "smart search field"]
          .contains(label.lowercased())
      {
        identity.addressBar = nativeToolbar(current)
      }
      if role == kAXTextFieldRole, !identity.addressBar {
        identity.webSearch = searchForm(current)
      }
      if role == kAXGroupRole || role == kAXButtonRole {
        identity.navigation = identity.navigationKind(current, caption: caption)
      }
      return (current, identity)
    }
    return nil
  }

  static func read(_ item: AXUIElement?) -> Self? { resolve(item)?.identity }

  // Match whole tokens. For instance, "disclose" is not a close control.
  private static func tokens(_ node: AXUIElement) -> Set<String> {
    let raw = attribute(node, "AXDOMClassList")
    let classes = raw as? [String] ?? [raw as? String ?? ""]
    let name = attribute(node, "AXDOMIdentifier") as? String ?? ""
    return Set(
      (classes + [name]).flatMap {
        $0.lowercased().split(whereSeparator: { !$0.isLetter && !$0.isNumber }).map(String.init)
      })
  }

  // A pressable web group is often a conversation row or an icon.
  // Require independent structural evidence before treating it as navigation.
  private func navigationKind(_ node: AXUIElement, caption: String) -> Navigation? {
    guard let rect = geometry(node) else { return nil }
    let title = caption.trimmingCharacters(in: .whitespacesAndNewlines)
    let row =
      role == kAXGroupRole && !title.isEmpty && title.count <= 96
      && rect.height <= 128 && rect.width > rect.height * 1.5
    let icon = rect.width <= 80 && rect.height <= 80
    guard row || icon else { return nil }
    let words = Self.tokens(node)
    guard
      words.isDisjoint(with: [
        "send", "pay", "buy", "delete", "remove", "share", "grant", "invite", "join", "leave",
        "publish", "subscribe",
      ])
    else { return nil }
    let closing =
      ["×", "✕", "✖", "✗", "x", "关闭", "close"].contains(label.lowercased())
      || (label.isEmpty && !words.isDisjoint(with: ["dismiss", "close"]))
    if row
      && (title.hasSuffix("群") || title.hasSuffix("群聊")
        || (!words.isDisjoint(with: ["conversation", "chat", "channel", "session"])
          && !words.isDisjoint(with: ["item", "row", "entry"])))
    {
      return .conversation
    }
    let playing = !words.isDisjoint(with: ["play", "pause", "resume"])
    guard row || closing || (label.isEmpty && (playing || words.contains("search"))) else {
      return nil
    }
    var current = node
    for _ in 0..<4 {
      guard let parent = element(current, kAXParentAttribute),
        let kind = attribute(parent, kAXRoleAttribute) as? String,
        ![kAXWindowRole, "AXWebArea"].contains(kind)
      else { break }
      let context = Self.tokens(parent)
      if row
        && ([kAXListRole, kAXOutlineRole, kAXRowRole].contains(kind)
          || (!context.isDisjoint(with: ["conversation", "chat", "channel", "session"])
            && !context.isDisjoint(with: ["list", "sidebar", "item"])))
      {
        return .conversation
      }
      if icon && closing
        && (attribute(parent, kAXSubroleAttribute) as? String == "AXDialog"
          || !context.isDisjoint(with: ["dialog", "modal", "popup", "mask", "overlay"]))
      {
        return .dismiss
      }
      if icon && label.isEmpty {
        if playing
          && (!context.isDisjoint(with: ["video", "media", "player"]) || kind == "AXVideo")
        {
          return .media
        }
        if words.contains("search") && !context.isDisjoint(with: ["search", "searchform"]) {
          return .search
        }
      }
      current = parent
    }
    return nil
  }

  // A page can label its own textbox or toolbar like the browser's.
  // Only the browser chrome can have a toolbar outside all web content.
  private static func nativeToolbar(_ item: AXUIElement) -> Bool {
    var node = item
    var toolbar = false
    for _ in 0..<16 {
      guard let next = element(node, kAXParentAttribute),
        let role = attribute(next, kAXRoleAttribute) as? String, role != "AXWebArea"
      else { return false }
      if role == kAXWindowRole { return toolbar }
      if role == kAXToolbarRole { toolbar = true }
      node = next
    }
    return false
  }

  // Return is bound to the value that was read from this exact field.
  // A location bar also accepts commands, URLs and local paths.
  private func navigates(_ original: String?) -> Bool {
    guard role == kAXTextFieldRole else { return false }
    if !addressBar && subrole == kAXSearchFieldSubrole { return true }
    guard addressBar || webSearch, let text = original, text.count <= 256,
      !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      !text.contains(where: \.isNewline), text.rangeOfCharacter(from: .controlCharacters) == nil
    else { return false }
    if !addressBar { return !text.contains(":") }
    if text.allSatisfy({ $0.isLetter || $0.isNumber || $0 == " " }) { return true }
    guard let url = URL(string: text),
      url.scheme == "https", let host = url.host, host.contains("."),
      text == "https://" + host || text == "https://" + host + "/"
    else { return false }
    return true
  }

  // Some sites expose a plain textbox inside a search form. Neither a
  // placeholder nor a field name alone identifies what Return will do.
  private static func searchForm(_ field: AXUIElement) -> Bool {
    let words = tokens(field)
    let searchInput =
      words.contains("search") && !words.isDisjoint(with: ["input", "field", "box"])
    var node = field
    for _ in 0..<5 {
      guard let parent = element(node, kAXParentAttribute),
        let role = attribute(parent, kAXRoleAttribute) as? String,
        role == kAXGroupRole
      else { return false }
      if attribute(parent, kAXSubroleAttribute) as? String == "AXLandmarkSearch" { return true }
      if let description = attribute(parent, kAXRoleDescriptionAttribute) as? String,
        ["form", "表单"].contains(description.lowercased())
      {
        let form = tokens(parent)
        return searchInput && (form.contains("searchform") || form.contains("search"))
      }
      node = parent
    }
    return false
  }

  private static func normalized(_ text: String) -> String {
    text.folding(
      options: [.caseInsensitive, .diacriticInsensitive, .widthInsensitive], locale: nil
    )
    .filter { $0.isLetter || $0.isNumber }
  }

  // A title can be localized, incomplete or misleading. Names can escalate
  // risk. An unfamiliar command does not become safe just by omitting a verb.
  private func concern(editing: Bool) -> String? {
    let words = Self.normalized(
      [label, detail, subrole, url?.absoluteString.removingPercentEncoding ?? ""]
        .joined(separator: " "))
    func mentions(_ terms: [String]) -> Bool { terms.contains(where: words.contains) }
    if mentions([
      "删除", "移除", "清空", "抹掉", "废纸篓", "覆盖", "丢弃", "卸载", "清除数据", "解散", "退出群", "退群", "注销",
      "delete", "remove", "erase", "trash", "overwrite", "discard", "uninstall", "wipe", "reset",
      "leavegroup", "leavechat", "disband", "closeaccount",
    ]) {
      return "这一步可能删除或覆盖已有内容"
    }
    if mentions([
      "支付", "付款", "购买", "下单", "转账", "订阅", "开通", "交易", "银行卡", "结账",
      "checkout", "purchase", "pay", "transfer", "subscribe", "buy", "placeorder", "creditcard",
    ]) {
      return "这一步可能产生费用或转移资金"
    }
    if mentions([
      "授权", "允许", "同意", "权限", "验证码", "密码", "密钥", "安装", "执行", "运行", "退出登录", "登录",
      "grant", "allow", "authorize", "permission", "password", "passcode", "verificationcode",
      "secretkey",
      "install", "execute", "logout", "signout", "signin", "login",
    ]) {
      return "这一步可能涉及敏感信息、权限或系统变更"
    }
    // A composer can say "Send a message" even when only placing
    // the caret or editing the draft. Return and buttons still submit.
    if !editing
      && mentions([
        "发送", "提交", "发布", "转发", "共享", "分享", "上传", "邀请", "外发", "公开",
        "加入群", "加入该群", "创建群", "新建群", "退出该群", "send", "submit", "publish", "share", "upload",
        "invite",
        "forwardmessage", "postmessage", "joingroup", "creategroup",
      ])
    {
      return "这可能会把内容发给他人或公开发布"
    }
    return nil
  }

  // Repeating a known navigation button can be an intentional sequence.
  // Never apply this to a link, a field, a toggle or a draft/save action.
  var repeatableButton: Bool {
    role == kAXButtonRole && url == nil && navigation == nil && [
      "上一页", "下一页", "放大", "缩小", "previouspage", "nextpage", "zoomin", "zoomout",
    ].contains(Self.normalized(label))
  }

  private var routineClick: Bool {
    if repeatableButton { return true }
    if let url {
      guard ["https", "http"].contains(url.scheme?.lowercased() ?? "") else { return false }
      if role == "AXLink" { return true }
    }
    if navigation != nil || Self.fields.contains(role)
      || [
        kAXRowRole, kAXCellRole, kAXScrollBarRole, kAXDisclosureTriangleRole, kAXTabGroupRole,
        kAXPopUpButtonRole, kAXMenuButtonRole, kAXMenuBarItemRole,
      ].contains(role)
    {
      return true
    }
    if subrole == "AXTabButton" { return true }
    return [
      "播放", "暂停", "继续播放", "播放视频", "开始播放", "全屏", "退出全屏", "新建窗口", "新建标签页", "打开菜单",
      "play", "pause", "resume", "playvideo", "fullscreen", "exitfullscreen", "newwindow", "newtab",
      "openmenu",
      "关闭弹窗", "关闭对话框", "关闭广告", "跳过广告", "稍后再说", "暂不", "关闭提示",
      "closepopup", "closedialog", "closead", "skipad", "dismiss", "notnow",
      "搜索", "查找", "筛选", "预览", "查看", "更多", "返回", "后退", "前进", "上一步",
      "展开", "收起", "刷新", "保存草稿", "取消", "关闭菜单", "排序", "编辑", "新建草稿",
      "search", "find", "filter", "preview", "view", "more", "back", "forward", "previous",
      "expand", "collapse", "refresh", "savedraft", "cancel", "closemenu",
      "sort", "edit",
    ].contains(Self.normalized(label))
  }

  func reviewReason(_ op: String, args: Object, original: String?) -> String? {
    let editing =
      ["type", "insert", "click"].contains(op)
      && [kAXTextFieldRole, kAXTextAreaRole].contains(role)
    if let reason = concern(editing: editing) { return reason }
    switch op {
    case "drag":
      return role == kAXScrollBarRole ? nil : "拖放可能移动、覆盖或外发内容"
    case "click":
      return routineClick ? nil : "无法确定这个控件会执行什么操作"
    case "type", "insert":
      guard Self.fields.contains(role), let original, let text = args["text"] as? String else {
        return "无法确定输入的影响"
      }
      let existing = original.trimmingCharacters(
        in: .newlines.union(CharacterSet(charactersIn: "\u{200b}")))
      if op == "type",
        !existing.isEmpty && !text.contains(existing)
          && (existing.contains(where: \.isNewline) || original.count > 512)
      {
        return "将覆盖已有的多行或长文本"
      }
      let value = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
      return ["javascript:", "data:", "file:"].contains(where: value.hasPrefix)
        ? "输入可能会触发程序或本地资源" : nil
    case "key":
      if let key = args["key"] as? String, key.count == 1 || key == "space" {
        return "单个按键可能会触发应用快捷操作"
      }
      if args["key"] as? String == "escape" && role == "AXWebArea" { return nil }
      if args["key"] as? String == "return" {
        return navigates(original) ? nil : "回车可能会发送或提交内容"
      }
      if args["key"] as? String == "delete" { return "删除可能会移除选中的内容" }
      return Self.fields.contains(role) ? nil : "按键可能会触发控件动作"
    default: return "此操作可能改变目标应用的数据"
    }
  }
}
