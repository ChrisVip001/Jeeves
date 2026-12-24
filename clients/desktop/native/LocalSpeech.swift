import AVFoundation

// Two independent readings of one utterance. Only the primary transcript can
// supply a command. The second may stop it or locate a word in the audio.
struct LocalReading {
    let text: String
    var marks: [WordTime] = []
    var speech = true

    private var words: String {
        text.filter { $0.isLetter || $0.isNumber }.lowercased()
    }

    // Preserve only measured word times. Punctuation added by the sentence
    // decoder can shift UTF-16 offsets even if the words themselves agree.
    func aligned(with other: LocalReading) -> [WordTime] {
        guard words == other.words else { return [] }
        let indexes = text.indices.filter { text[$0].isLetter || text[$0].isNumber }
        let source = other.text.indices.filter { other.text[$0].isLetter || other.text[$0].isNumber }
        guard indexes.count == source.count else { return [] }
        return other.marks.compactMap { word in
            guard let range = Range(word.range, in: other.text),
                let start = source.firstIndex(of: range.lowerBound),
                let end = source.lastIndex(where: { $0 < range.upperBound }), start <= end
            else { return nil }
            let interval = indexes[start]..<text.index(after: indexes[end])
            return WordTime(NSRange(interval, in: text), measured: word.time)
        }
    }

    func check(_ other: LocalReading) -> (unclear: Bool, choices: [RecognitionChoice]) {
        let left = words, right = other.words
        guard !left.isEmpty, !right.isEmpty, left.count <= 512, right.count <= 512,
            speech && other.speech else { return (true, []) }
        if left == right { return (false, []) }
        // A short stop heard only on the second pass always vetoes an action.
        // It must never turn a negative into an instruction.
        if SpokenTurn().isStop(other.text) { return (true, []) }
        let prefix = zip(left, right).prefix { $0 == $1 }.count
        let suffix = zip(left.dropFirst(prefix).reversed(), right.dropFirst(prefix).reversed())
            .prefix { $0 == $1 }.count
        let a = String(left.dropFirst(prefix).dropLast(suffix))
        let b = String(right.dropFirst(prefix).dropLast(suffix))
        let sensitive = CharacterSet(charactersIn: "不没别停否勿无再左右上下前后大小增减开启关闭零〇一二两三四五六七八九十百千万亿点")
            .union(.decimalDigits)
        if left.prefix(prefix).suffix(4).contains(where: { "不没别勿".contains($0) })
            || a.rangeOfCharacter(from: sensitive) != nil || b.rangeOfCharacter(from: sensitive) != nil
            || a.count != 1 || b.count != 1
            || min(left.count, right.count) <= 3
        { return (true, []) }
        // Offer a single aligned substitution, never an insertion or a new
        // sentence. Respect original UTF-16 offsets even around punctuation.
        guard let start = text.indices.filter({
            text[$0].isLetter || text[$0].isNumber
        }).dropFirst(prefix).first, text[start...].lowercased().hasPrefix(a),
            let choice = RecognitionChoice(String(text[start...].prefix(a.count)),
                offset: start.utf16Offset(in: text), options: [b])
        else { return (true, []) }
        return (false, [choice])
    }
}

#if LOCAL_SPEECH
// All native handles and C snapshots stay confined to the decoder actor.
// The microphone callback only hands over bounded copies of input buffers.
actor LocalDecoder {
    // The C runtime has process-level destructors. Let in-flight native
    // calls settle before normal shutdown, including a cancelled prewarm.
    private static let work = DispatchGroup()
    static func drain() { work.wait() }

    enum Kind { case qwen, sensevoice }
    private let handle: OpaquePointer

    init?(_ kind: Kind, language: String = "zh") {
        guard let dir = Bundle.main.resourceURL?.appendingPathComponent("Speech") else { return nil }
        var config = SherpaOnnxOfflineRecognizerConfig()
        config.feat_config.sample_rate = 16000
        config.feat_config.feature_dim = kind == .qwen ? 128 : 80
        config.model_config.num_threads = kind == .qwen ? 5 : 3
        // All C strings remain live until the constructor has copied its
        // configuration. They never depend on user input or environment paths.
        var paths: [UnsafeMutablePointer<CChar>] = []
        defer { paths.forEach { free($0) } }
        func file(_ name: String) -> UnsafePointer<CChar>? {
            let path = dir.appendingPathComponent(name).path
            guard FileManager.default.isReadableFile(atPath: path), let ptr = strdup(path) else { return nil }
            paths.append(ptr)
            return UnsafePointer(ptr)
        }
        switch kind {
        case .qwen:
            guard let frontend = file("conv_frontend.onnx"), let encoder = file("encoder.int8.onnx"),
                let decoder = file("decoder.int8.onnx"), let tokenizer = file("tokenizer")
            else { return nil }
            var asr = SherpaOnnxOfflineQwen3ASRModelConfig()
            asr.conv_frontend = frontend
            asr.encoder = encoder
            asr.decoder = decoder
            asr.tokenizer = tokenizer
            asr.max_total_len = 512
            asr.max_new_tokens = 192
            asr.temperature = 0.000001
            asr.top_p = 0.8
            asr.seed = 42
            config.model_config.qwen3_asr = asr
        case .sensevoice:
            guard let model = file("sensevoice.onnx"), let vocab = file("sensevoice.txt") else { return nil }
            config.model_config.tokens = vocab
            config.model_config.sense_voice.model = model
        }
        Self.work.enter()
        defer { Self.work.leave() }
        let model = language.withCString { lang in
            if kind == .sensevoice { config.model_config.sense_voice.language = lang }
            return SherpaOnnxCreateOfflineRecognizer(&config)
        }
        guard let model else { return nil }
        handle = model
    }

    deinit { SherpaOnnxDestroyOfflineRecognizer(handle) }

    func read(_ audio: [Float], origin: TimeInterval?) throws -> LocalReading {
        Self.work.enter()
        defer { Self.work.leave() }
        try Task.checkCancellation()
        guard (1600...480000).contains(audio.count), let stream = SherpaOnnxCreateOfflineStream(handle)
        else { throw ControlError("本句过短或过长，请分句再说。") }
        defer { SherpaOnnxDestroyOfflineStream(stream) }
        audio.withUnsafeBufferPointer {
            SherpaOnnxAcceptWaveformOffline(stream, 16000, $0.baseAddress, Int32($0.count))
        }
        SherpaOnnxDecodeOfflineStream(handle, stream)
        guard let result = SherpaOnnxGetOfflineStreamResult(stream) else {
            throw ControlError("离线识别未完成。")
        }
        defer { SherpaOnnxDestroyOfflineRecognizerResult(result) }
        let r = result.pointee
        var text = r.text.map { String(cString: $0) }?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if text.hasPrefix("<asr_text>") { text.removeFirst("<asr_text>".count) }
        let event = r.event.map { String(cString: $0) } ?? ""
        var marks: [WordTime] = []
        if let tokens = r.tokens_arr, let times = r.timestamps, (1...512).contains(r.count) {
            var cursor = text.startIndex
            for i in 0..<Int(r.count) {
                guard let raw = tokens[i] else { break }
                let token = String(cString: raw).replacingOccurrences(of: "▁", with: "")
                let start = Double(times[i])
                guard !token.isEmpty, start < Double(audio.count) / 16000,
                    let range = text.range(of: token, options: [.caseInsensitive], range: cursor..<text.endIndex)
                else { continue }
                cursor = range.upperBound
                if let mark = WordTime(NSRange(range, in: text), origin: origin,
                    start: start, duration: 0.06) { marks.append(mark) }
            }
        }
        return LocalReading(text: text, marks: marks, speech: event.isEmpty || event == "<|Speech|>")
    }
}

struct Mandarin {
    let primary: Task<LocalDecoder?, Never>
    let alignment: LocalDecoder

    static func load() async -> Mandarin? {
        // The larger sentence model starts in parallel with the captioner.
        // No microphone access, audio or service credentials are involved.
        let primary = Task.detached(priority: .userInitiated) { () -> LocalDecoder? in
            guard !Task.isCancelled else { return nil }
            return LocalDecoder(.qwen)
        }
        guard !Task.isCancelled, let alignment = LocalDecoder(.sensevoice) else {
            primary.cancel()
            return nil
        }
        return Mandarin(primary: primary, alignment: alignment)
    }
}

#endif

struct MonoInput {
    private let converter: AVAudioConverter
    private let target: AVAudioFormat

    init(_ input: AVAudioFormat) throws {
        guard input.channelCount == 1, input.sampleRate > 0,
            let target = AVAudioFormat(standardFormatWithSampleRate: 16000, channels: 1),
            let converter = AVAudioConverter(from: input, to: target)
        else { throw ControlError("音频格式不可用。") }
        self.converter = converter
        self.target = target
    }

    func convert(_ input: AVAudioPCMBuffer) throws -> [Float] {
        let capacity = AVAudioFrameCount(ceil(Double(input.frameLength) * 16000 / input.format.sampleRate)) + 32
        guard input.format == converter.inputFormat,
            let output = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity)
        else { throw ControlError("音频格式改变。") }
        var once = false
        var error: NSError?
        let status = converter.convert(to: output, error: &error) { _, flag in
            if once { flag.pointee = .noDataNow; return nil }
            once = true
            flag.pointee = .haveData
            return input
        }
        guard status != .error, let data = output.floatChannelData else {
            throw ControlError("音频转换失败。")
        }
        return Array(UnsafeBufferPointer(start: data[0], count: Int(output.frameLength)))
    }
}
