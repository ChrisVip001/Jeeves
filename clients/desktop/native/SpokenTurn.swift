import Foundation

// Only finalized lexical spans count. A punctuation mark, a provisional
// revision or a single unusual name should not interrupt a clear sentence.
struct RecognitionQuality {
    private var position = 0
    private var previous: Int?
    private(set) var unclear = false

    mutating func record(_ text: String, confidence: Double?) {
        guard text.contains(where: { $0.isLetter || $0.isNumber }) else { return }
        position += 1
        guard let confidence, (0..<0.5).contains(confidence) else { return }
        if let previous, position - previous < 8 { unclear = true }
        previous = position
    }
}

// Keep short, genuinely different word choices indexed into the transcript.
// These are uncertain observations, never additional instructions.
struct RecognitionChoice {
    let offset: Int
    let heard: String
    let other: String

    init?(_ heard: String, offset: Int, options: [String]) {
        func letters(_ s: String) -> String { s.filter { $0.isLetter || $0.isNumber } }
        let word = letters(heard)
        guard offset >= 0, !word.isEmpty, heard.utf8.count <= 64,
            let other = options.first(where: {
                $0.utf8.count <= 64 && !letters($0).isEmpty && letters($0) != word
            })
        else { return nil }
        self.offset = offset
        self.heard = heard
        self.other = other
    }

    var info: Object { ["start_utf16": offset, "heard": heard, "alternative": other] }
}

// Coalesce captions, not actions. A clause needs a stable recognition pass
// and speech beyond its boundary. The model chooses the actual operation.
struct SpokenTurn {
    enum Change: Equatable {
        case caption
        case start(String)
        case retract
        case stop
        case unclear
        case complete
    }

    private var sample = ""
    private var stable = ""
    private var sampledAt = -Double.infinity
    private var previous = ""
    private var updatedAt = -Double.infinity
    private var issued = ""
    private var continuation = ""
    private var revisedAfter = 0
    private var waiting = false
    private(set) var started = false

    private static let stops = [
        "停", "停下", "先停", "停一下", "先停一下", "暂停", "暂停一下", "停止", "停止操作",
        "停下来", "别动", "别动了", "等一下", "等一等", "等等", "算了", "取消操作", "我来", "我来操作", "我来接管",
        "我自己来", "我自己操作", "我们来操作", "我们接管", "交给我", "让我来", "stop", "pause",
        "不要动", "先等会", "先等等", "先别操作", "先别动", "等一会儿", "别点了", "别操作了", "取消", "停住", "停手", "打住",
    ]
    private static let corrections =
        stops + [
            "不对", "说错", "不是", "不要", "先别", "别再", "换成", "改成", "改为", "还是", "应该是",
        ]
    private static let separators = CharacterSet(charactersIn: "，。；！？,;!?\n")
    private static let joins = ["然后", "接着", "再帮我", "接下来", "顺便", "再把"]

    private static func words(_ text: String) -> String {
        text.filter { $0.isLetter || $0.isNumber }.lowercased()
    }

    // Only an explicit next step can start another provisional decision.
    // A long explanation with many commas should cost no extra requests.
    private func clause(_ text: String) -> String? {
        var boundary: String.Index?
        if !started { boundary = text.rangeOfCharacter(from: Self.separators)?.lowerBound }
        for join in Self.joins {
            guard let split = text.range(of: join, options: started ? .backwards : []) else { continue }
            if let prior = boundary {
                boundary = started ? max(split.lowerBound, prior) : min(split.lowerBound, prior)
            } else {
                boundary = split.lowerBound
            }
        }
        guard let boundary else { return nil }
        return text[..<boundary].trimmingCharacters(in: .whitespacesAndNewlines.union(Self.separators))
    }

    mutating func received() { waiting = false }

    func isStop(_ text: String, alternatives: [RecognitionChoice] = []) -> Bool {
        let words = Self.words(text)
        // A short ambiguous homophone should leave execution paused.
        // Don't match it within a longer request to listen to something.
        let shortNegative = words.count <= 5 && ["不要", "先别", "先不要"].contains(where: words.hasPrefix)
        if words.isEmpty || shortNegative || words.hasSuffix("不对")
            || Self.stops.contains(where: words.hasSuffix)
            || ["听", "听一下", "先听一下", "听一听", "听下"].contains(words)
        { return true }
        // A local alternative may only revoke authority, never grant it.
        // Require a single, aligned replacement matching an entire command.
        guard words.count <= 6 else { return false }
        return alternatives.contains { item in
            let length = item.heard.utf16.count
            guard item.offset <= text.utf16.count - length,
                let range = Range(NSRange(location: item.offset, length: length), in: text),
                text[range] == item.heard
            else { return false }
            let other = text.replacingCharacters(in: range, with: item.other)
            return Self.stops.contains(Self.words(other))
        }
    }

    mutating func update(
        _ text: String, final: Bool, now: TimeInterval, unclear: Bool = false,
        alternatives: [RecognitionChoice] = []
    ) -> Change {
        let words = Self.words(text)
        if final {
            if isStop(text, alternatives: alternatives) { return .stop }
            return unclear ? .unclear : .complete
        }
        if unclear { return started ? .retract : .caption }
        // The recognizer may emit a burst of single-character extensions
        // within a few milliseconds. Count the burst as a single pass.
        if now - sampledAt >= 0.22 {
            stable = now - updatedAt >= 0.22 ? previous : sample
            sample = words
            sampledAt = now
        }
        previous = words
        updatedAt = now
        if !continuation.isEmpty {
            let suffix = String(words.dropFirst(issued.count))
            let rewritten = !words.hasPrefix(issued) || !suffix.hasPrefix(continuation)
            if rewritten || Self.corrections.contains(where: suffix.contains) {
                revisedAfter = rewritten ? 0 : words.count
                continuation = ""
                stable = ""
                sample = words
                sampledAt = now
                waiting = false
                return .retract
            }
        }
        guard !waiting, !stable.isEmpty, let clause = clause(text) else { return .caption }
        let prefix = Self.words(clause)
        let tail = String(words.dropFirst(prefix.count))
        let offset = continuation.isEmpty ? revisedAfter : issued.count
        guard prefix != issued, prefix.count >= offset + 3, stable.hasPrefix(prefix), tail.count >= 2,
            !Self.stops.contains(where: prefix.hasSuffix),
            !Self.corrections.contains(where: tail.contains)
        else { return .caption }
        issued = prefix
        continuation = String(tail.prefix(2))
        started = true
        waiting = true
        return .start(clause)
    }
}
