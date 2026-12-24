import AVFoundation
import AppKit
import Speech

// Silence nominates a boundary. Until the decoder actually commits it, a
// resumed voice keeps the same samples and invalidates only the nomination.
struct SpeechBoundary {
    private(set) var tentative: Int?
    private var next = 0

    mutating func sample(voiced: Bool, end: Bool) -> Int? {
        if voiced { tentative = nil }
        guard end, !voiced, tentative == nil else { return nil }
        next += 1
        tentative = next
        return next
    }
}

// The audio callback revokes the previous instruction at speech onset.
// Every subsequent recognition result belongs to that same physical utterance.
final class Speech {
    private struct Block {
        let pcm: AVAudioPCMBuffer
        let voiced: Bool
        var boundary: Int?
    }
    private typealias Samples = AsyncStream<Block>
    private let gate: InputGate
    private var microphone: Microphone?
    private var playback: PlaybackLeak?

    func watchPlayback(_ reference: PlaybackLeak?) {
        lock.withLock {
            playback?.watch(false)
            playback = reference
            reference?.watch(true)
        }
    }
    private let lock = NSLock()
    private var input: Samples.Continuation?
    private var lead: [AVAudioPCMBuffer] = []
    private var leadDuration = 0.0
    private var detector = VoiceActivity()
    private var localLevels = false
    private var boundary = SpeechBoundary()
    private var recording = 0
    #if LOCAL_SPEECH
        private var chinese: Mandarin?
        private var preparingChinese: Task<Mandarin?, Never>?
    #endif
    private var prepared: AnyObject?
    private var preparer: Task<Void, Never>?
    private var locale = Locale(identifier: "zh-CN")
    var deviceID: String?
    var waitForSentence = false
    var level: ((Float) -> Void)?
    private(set) var lastVoice: TimeInterval?
    private var lastSignal: TimeInterval?
    private var running = false
    private var generation = 0
    private var current = 0
    private var listener: Task<Void, Never>?
    private var legacy: SFSpeechRecognizer?
    private var legacyTask: SFSpeechRecognitionTask?
    #if DESKTOP_FIXTURE
        var probe: VoiceFixture?
    #endif
    private(set) var active = false
    private(set) var onset: TimeInterval?
    var ready: (() -> Void)?
    var began: ((Int) -> Void)?
    private(set) var wordTimes: [WordTime] = []
    private(set) var alternatives: [RecognitionChoice] = []
    private(set) var unclear = false
    private(set) var deviceName = ""
    var inputDescription: String {
        #if LOCAL_SPEECH
            if chinese != nil { return deviceName + " · 本机 SenseVoice + Qwen3-ASR" }
        #endif
        return deviceName + " · 系统本机听写"
    }
    var transcript: ((String, Int, Bool) -> Void)?
    var unavailable: ((String) -> Void)?

    init(_ gate: InputGate) { self.gate = gate }

    // Load local weights while the voice grant is on screen. Never open an
    // input device or start inference until the grant and audio both arrive.
    func prepareDictation() {
        #if LOCAL_SPEECH
            guard preparingChinese == nil, chinese == nil else { return }
            preparingChinese = Task.detached(priority: .userInitiated) { await Mandarin.load() }
        #endif
    }

    @MainActor private func configure(_ id: Int) async throws {
        #if LOCAL_SPEECH
            prepareDictation()
            let ready = await preparingChinese?.value
            guard generation == id, active else { throw CancellationError() }
            preparingChinese = nil
            if let decoders = ready {
                chinese = decoders
                setRunning(true, local: true)
                return
            }
        #endif
        let language = Locale(identifier: "zh-CN")
        if #available(macOS 26, *), SpeechTranscriber.isAvailable,
            let locale = await SpeechTranscriber.supportedLocale(equivalentTo: language),
            await SpeechTranscriber.installedLocales.contains(locale)
        {
            self.locale = locale
            legacy = nil
            warm()
        } else {
            guard let recognizer = SFSpeechRecognizer(locale: language),
                recognizer.supportsOnDeviceRecognition
            else {
                throw ControlError("本机缺少中文离线听写资源，仍可键入指令。")
            }
            let authorized = await withCheckedContinuation { callback in
                SFSpeechRecognizer.requestAuthorization { callback.resume(returning: $0 == .authorized) }
            }
            guard authorized else { throw ControlError("未授权语音识别，请键入指令。") }
            legacy = recognizer
        }
        guard generation == id, active else { throw CancellationError() }
        setRunning(true)
    }

    func start() {
        guard !active else { return }
        prepareDictation()
        generation += 1
        let id = generation
        active = true
        Task { @MainActor [self] in
            do {
                guard await AVCaptureDevice.requestAccess(for: .audio) else {
                    throw ControlError("未授权麦克风，请键入指令。")
                }
                try await self.configure(id)
                var device = deviceID.map { AVCaptureDevice(uniqueID: $0) } ?? AVCaptureDevice.default(for: .audio)
                #if DESKTOP_FIXTURE
                    if let probe, probe.microphone {
                        device = try VoiceFixture.inputDevice()
                        try probe.connect(
                            file: Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent(
                                "spoken.aiff"))
                    }
                #endif
                let source = Microphone()
                deviceName = device?.localizedName ?? ""
                lock.withLock { microphone = source }
                let input = source.start(device) { [weak self, weak source] buffer, start in
                    guard let source else { return }
                    self?.append(buffer, from: source, start: start)
                }
                for try await rate in input {
                    guard self.generation == id else { return }
                    #if DESKTOP_FIXTURE
                        try self.probe?.play(rate)
                    #endif
                    self.ready?()
                }
            } catch {
                if id == self.generation { self.fail(error.localizedDescription) }
            }
        }
    }

    private func setRunning(_ value: Bool, local: Bool = false) {
        lock.lock()
        running = value
        localLevels = local
        if value {
            detector.release = waitForSentence ? 0.88 : (local ? 0.51 : 0.60)
            lastSignal = nil
        } else {
            input?.finish()
            input = nil
            lead.removeAll()
            leadDuration = 0
            detector = VoiceActivity()
        }
        lock.unlock()
    }

    // Keep a short pre-roll for quiet initial consonants. The audio callback
    // never waits on model inference, the screen pipeline or the main thread.
    private func append(_ buffer: AVAudioPCMBuffer, from source: Microphone? = nil, start: TimeInterval?) {
        guard let block = VoiceActivity.Block(buffer) else { return }
        lock.lock()
        defer { lock.unlock() }
        guard running, source === microphone else { return }
        if let start {
            playback?.record(microphone: true, power: block.power, start: start, duration: block.duration)
        }
        if input != nil, localLevels, !gate.hearing(recording) {
            input?.finish()
            input = nil
        }
        let state = detector.analyze(block, open: input != nil)
        if let rms = state.level {
            DispatchQueue.main.async { [weak self, weak source] in
                guard let self, self.active, self.microphone === source else { return }
                self.level?(rms)
            }
        }
        if state.voiced { lastSignal = start.map { $0 + block.duration } }
        detector.normalize(block, buffer, voiced: state.voiced)
        #if DESKTOP_FIXTURE
            probe?.level(block.power, voiced: state.voiced)
        #endif
        if input == nil {
            if !state.begin {
                lead.append(buffer)
                leadDuration += block.duration
                while let first = lead.first, leadDuration > (localLevels ? 0.26 : 0.32), lead.count > 1 {
                    leadDuration -= Double(first.frameLength) / first.format.sampleRate
                    lead.removeFirst()
                }
                return
            }
            let id = gate.pause("正在听，请继续", force: true, voice: true)
            recording = id
            boundary = SpeechBoundary()
            #if DESKTOP_FIXTURE
                probe?.revoked(start: start, at: HostTime.now)
            #endif
            let pair = Samples.makeStream(bufferingPolicy: .bufferingOldest(256))
            input = pair.continuation
            let origin = start.map { $0 - leadDuration }
            for b in lead { input?.yield(Block(pcm: b, voiced: false)) }
            lead.removeAll()
            leadDuration = 0
            DispatchQueue.main.async {
                self.onset = start
                self.recognize(pair.stream, id, buffer.format, origin: origin)
            }
        }
        if state.voiced, boundary.tentative != nil {
            gate.resumeSpeech(recording)
        }
        let end = localLevels ? boundary.sample(voiced: state.voiced, end: state.end) : nil
        if case .dropped = input?.yield(Block(pcm: buffer, voiced: state.voiced, boundary: end)) {
            running = false
            gate.pause("音频积压，听写已暂停", force: true)
            DispatchQueue.main.async { self.fail("音频积压，请重新开启听写。") }
        }
        if (state.end && !localLevels) || !running {
            input?.finish()
            input = nil
        }
    }

    @MainActor private func recognize(
        _ audio: Samples, _ token: Int, _ format: AVAudioFormat, origin: TimeInterval?
    ) {
        guard active, gate.hearing(token) else { return }
        listener?.cancel()
        legacyTask?.cancel()
        current = token
        began?(token)
        #if LOCAL_SPEECH
            if let chinese {
                let lead = (self.onset ?? 0) - (origin ?? 0)
                listener = Task {
                    do {
                        try await self.local(audio, token, format, origin: origin, lead: lead, using: chinese)
                    } catch {
                        guard !Task.isCancelled, self.current == token, self.active else { return }
                        self.fail("听写未完成，请重说或键入指令。")
                    }
                }
                return
            }
        #endif
        if let legacy {
            let request = SFSpeechAudioBufferRecognitionRequest()
            request.requiresOnDeviceRecognition = true
            request.shouldReportPartialResults = true
            legacyTask = legacy.recognitionTask(with: request) { [weak self] result, error in
                DispatchQueue.main.async {
                    guard let self, self.current == token, self.active else { return }
                    if let result {
                        let best = result.bestTranscription
                        let times = best.segments.compactMap {
                            WordTime(
                                $0.substringRange, origin: origin, start: $0.timestamp, duration: $0.duration)
                        }
                        let variants = best.segments.compactMap {
                            RecognitionChoice($0.substring, offset: $0.substringRange.location,
                                              options: $0.alternativeSubstrings)
                        }
                        self.accept(best.formattedString, token, result.isFinal, times, variants)
                    } else if let error = error as NSError? {
                        // Silence after a false start isn't a failed device.
                        if error.domain == "kAFAssistantErrorDomain" && error.code == 1110 {
                            self.accept("", token, true, [])
                        } else {
                            self.fail("听写未完成，请重试或键入指令。")
                        }
                    }
                }
            }
            listener = Task {
                for await buffer in audio { request.append(buffer.pcm) }
                request.endAudio()
            }
        } else if #available(macOS 26, *) {
            // Consume the prepared analyzer on the same actor as warm() and
            // stop(). A cancelled older task must never take its successor.
            let session = prepared as? Recognition ?? Recognition(locale)
            let preparation = preparer
            prepared = nil
            preparer = nil
            listener = Task {
                do {
                    try await self.transcribe(audio, token, format, origin: origin, session, preparation)
                } catch {
                    if !Task.isCancelled && self.active && token == self.current {
                        self.fail("本机听写未完成，请键入或重新开启。")
                    }
                }
            }
        }
    }

    #if LOCAL_SPEECH
        @MainActor private func overflow(_ token: Int) {
            guard active, current == token, gate.hearing(token) else { return }
            // Do not interpret the tail as a second command. Only a fresh
            // click on the microphone can start another utterance.
            gate.pause("本句过长，听写已暂停", force: true)
            fail("本句超过 30 秒，请重新开启听写并分句说。")
        }

        private func close(_ token: Int, boundary id: Int?) -> Bool {
            lock.withLock {
                guard recording == token, gate.hearing(token),
                    id == nil || boundary.tentative == id else { return false }
                input?.finish()
                input = nil
                return true
            }
        }

        private func local(
            _ audio: Samples, _ token: Int, _ format: AVAudioFormat, origin: TimeInterval?,
            lead: Double, using recognizers: Mandarin
        ) async throws {
            let converter = try MonoInput(format)
            var samples: [Float] = []
            var previous = ""
            // Include the microphone pre-roll for plosives, but don't spend
            // a decoding pass reporting silence before the voice starts.
            var silence = 0.0
            var final: Task<LocalReading, Error>?
            defer { final?.cancel() }
            func sentence(_ input: [Float]) -> Task<LocalReading, Error> {
                Task {
                    guard let model = await recognizers.primary.value else { throw ControlError("本机听写资源不完整。") }
                    try Task.checkCancellation()
                    return try await model.read(input, origin: origin)
                }
            }
            func finish(_ id: Int?) async throws -> Bool {
                try Task.checkCancellation()
                guard gate.hearing(token) else { return true }
                guard samples.count >= 1600 else {
                    if close(token, boundary: id) { await accept("", token, true, [], unclear: true) }
                    return true
                }
                let pending = final ?? sentence(samples)
                let timed = try await recognizers.alignment.read(samples, origin: origin)
                let heard = try await pending.value
                try Task.checkCancellation()
                // Check against the microphone callback under its lock. A
                // newer voiced block may still be queued behind this read.
                guard close(token, boundary: id) else { return false }
                let check = heard.check(timed)
                let marks = heard.aligned(with: timed)
                await accept(heard.text, token, true, marks, check.choices, unclear: check.unclear)
                return true
            }
            var next = Int(16000 * (min(0.34, max(0, lead)) + 0.28))
            var speaking = false
            for await block in audio {
                try Task.checkCancellation()
                guard gate.hearing(token) else { return }
                let pcm = try converter.convert(block.pcm)
                samples += pcm
                if block.voiced {
                    speaking = true
                    silence = 0
                    final?.cancel()
                    final = nil
                } else if speaking {
                    silence += Double(pcm.count) / 16000
                }
                guard samples.count <= 480000 else {
                    await overflow(token)
                    return
                }
                // Spend the endpoint hangover decoding locally. A new voiced
                // block invalidates this exact prefix, even if text looks equal.
                if silence >= 0.14, final == nil, samples.count >= 4000 {
                    // Pad the analysis window without waiting for a longer
                    // pause or treating zeroes as observed speech samples.
                    final = sentence(samples + [Float](repeating: 0, count: min(1600, 480000 - samples.count)))
                }
                if let id = block.boundary, try await finish(id) { return }
                if samples.count < next || final != nil { continue }
                next = samples.count + max(3520, samples.count / 12)
                let rolling = try await recognizers.alignment.read(samples, origin: origin)
                if gate.hearing(token), rolling.speech && !rolling.text.isEmpty, previous != rolling.text {
                    previous = rolling.text
                    await accept(previous, token, false, [])
                }
            }
            _ = try await finish(nil)
        }
    #endif

    @MainActor private func accept(
        _ text: String, _ token: Int, _ final: Bool, _ times: [WordTime],
        _ choices: [RecognitionChoice] = [], unclear: Bool = false
    ) {
        guard active, token == current else { return }
        if final {
            lastVoice = lock.withLock { lastSignal }
            current = 0
            warm()
        }
        wordTimes = times
        alternatives = Array(choices.suffix(12))
        self.unclear = unclear
        transcript?(text, token, final)
        self.unclear = false
        wordTimes = []
        alternatives = []
    }

    @available(macOS 26, *)
    private final class Recognition {
        let transcriber: SpeechTranscriber
        let analyzer: SpeechAnalyzer
        init(_ locale: Locale) {
            transcriber = SpeechTranscriber(
                locale: locale, transcriptionOptions: [],
                reportingOptions: [.volatileResults, .fastResults, .alternativeTranscriptions],
                attributeOptions: [.audioTimeRange, .transcriptionConfidence])
            analyzer = SpeechAnalyzer(modules: [transcriber])
        }
    }

    // Load the on-device recognizer while the microphone starts. Never
    // block capture waiting for resources, and use each analyzer only once.
    @MainActor private func warm() {
        #if LOCAL_SPEECH
            guard chinese == nil else { return }
        #endif
        guard #available(macOS 26, *), legacy == nil, active else { return }
        preparer?.cancel()
        let session = Recognition(locale)
        prepared = session
        preparer = Task { try? await session.analyzer.prepareToAnalyze(in: nil) }
    }

    @available(macOS 26, *)
    private func transcribe(
        _ audio: Samples, _ token: Int, _ format: AVAudioFormat, origin: TimeInterval?,
        _ session: Recognition, _ preparation: Task<Void, Never>?
    ) async throws {
        let transcriber = session.transcriber
        let analyzer = session.analyzer
        await preparation?.value
        try Task.checkCancellation()
        guard
            let output = await SpeechAnalyzer.bestAvailableAudioFormat(
                compatibleWith: [transcriber], considering: format),
            let converter = AVAudioConverter(from: format, to: output)
        else { throw ControlError("无法转换音频") }
        let captions = Task {
            var committed = ""
            var times: [WordTime] = []
            var choices: [RecognitionChoice] = []
            var quality = RecognitionQuality()
            var shownThrough = 0.0
            for try await result in transcriber.results {
                let chunk = String(result.text.characters)
                var next = times
                var offset = committed.utf16.count
                for run in result.text.runs {
                    let piece = String(result.text[run.range].characters)
                    let length = piece.utf16.count
                    if result.isFinal {
                        quality.record(piece, confidence: run.transcriptionConfidence)
                    }
                    if let range = run.audioTimeRange,
                        let mark = WordTime(
                            NSRange(location: offset, length: length), origin: origin,
                            start: range.start.seconds, duration: range.duration.seconds)
                    {
                        next.append(mark)
                    }
                    offset += length
                }
                // Apple may finalize the start of a phrase word by word
                // after already displaying a much longer provisional result.
                // Keep the committed words for the final transcript. Do not
                // report an older audio prefix as a new spoken correction.
                let end = result.range.end.seconds
                if !result.isFinal || end >= shownThrough {
                    await self.accept(committed + chunk, token, false, next, unclear: quality.unclear)
                    if end.isFinite { shownThrough = max(shownThrough, end) }
                }
                if result.isFinal {
                    if let choice = RecognitionChoice(
                        chunk, offset: committed.utf16.count,
                        options: result.alternatives.map { String($0.characters) })
                    {
                        choices.append(choice)
                    }
                    committed += chunk
                    times = next
                }
            }
            return (committed, times, choices, quality.unclear)
        }
        do {
            let samples = audio.map { block -> AnalyzerInput in
                let input = block.pcm
                let capacity =
                    AVAudioFrameCount(ceil(Double(input.frameLength) * output.sampleRate / format.sampleRate))
                    + 32
                guard let pcm = AVAudioPCMBuffer(pcmFormat: output, frameCapacity: capacity) else {
                    throw ControlError("音频格式不可用")
                }
                var sent = false
                var error: NSError?
                let result = converter.convert(to: pcm, error: &error) { _, status in
                    if sent {
                        status.pointee = .noDataNow
                        return nil
                    }
                    sent = true
                    status.pointee = .haveData
                    return input
                }
                guard result != .error, pcm.frameLength > 0 else { throw ControlError("音频转换失败") }
                return AnalyzerInput(buffer: pcm)
            }
            _ = try await analyzer.analyzeSequence(samples)
            try await analyzer.finalizeAndFinishThroughEndOfInput()
            let (text, times, choices, unclear) = try await captions.value
            if !Task.isCancelled { await self.accept(text, token, true, times, choices, unclear: unclear) }
        } catch {
            captions.cancel()
            await analyzer.cancelAndFinishNow()
            throw error
        }
    }

    private func fail(_ reason: String) {
        stop()
        unavailable?(reason)
    }

    func stop() {
        generation += 1
        current = 0
        active = false
        onset = nil
        lastVoice = nil
        preparer?.cancel()
        preparer = nil
        prepared = nil
        #if LOCAL_SPEECH
            preparingChinese?.cancel()
            preparingChinese = nil
            chinese?.primary.cancel()
            chinese = nil
        #endif
        setRunning(false)
        watchPlayback(nil)
        lock.withLock {
            microphone?.stop()
            microphone = nil
        }
        listener?.cancel()
        legacyTask?.cancel()
        legacy = nil
    }

    #if DESKTOP_FIXTURE
        func checkRevocation(_ buffer: AVAudioPCMBuffer) {
            precondition(!active)
            setRunning(true)
            append(buffer, start: HostTime.now)
            setRunning(false)
        }

        @MainActor func startTestPCM() async throws {
            generation += 1
            active = true
            try await configure(generation)
        }

        func feedTestPCM(_ buffer: AVAudioPCMBuffer, clockMS: Double? = nil) {
            let length = Double(buffer.frameLength) / buffer.format.sampleRate
            append(buffer, start: (clockMS.map { $0 / 1000 } ?? HostTime.now) - length)
        }

        @MainActor func playTestAudio(_ file: URL, paced: Bool = false) async throws {
            try await startTestPCM()
            if paced { ready?() }
            let source = try AVAudioFile(forReading: file)
            let origin = HostTime.now
            while source.framePosition < source.length {
                guard let buffer = AVAudioPCMBuffer(pcmFormat: source.processingFormat, frameCapacity: 1024)
                else {
                    throw ControlError("Bad PCM data")
                }
                let rate = buffer.format.sampleRate
                let start = origin + Double(source.framePosition) / rate
                try source.read(into: buffer)
                if paced {
                    // Use the recording's timeline. Sleeping for each chunk
                    // accumulates scheduler jitter on long synthetic phrases.
                    let remaining = origin + Double(source.framePosition) / rate - HostTime.now
                    if remaining > 0 { try await Task.sleep(for: .seconds(remaining)) }
                }
                append(buffer, start: paced ? start : nil)
            }
            // A live microphone keeps delivering silence. End-of-file
            // must not bypass the release threshold of the actual detector.
            if paced {
                let rate = source.processingFormat.sampleRate
                for _ in 0..<110 {
                    guard lock.withLock({ input != nil }) else { break }
                    let frames = AVAudioFrameCount(rate / 100)
                    guard let silence = AVAudioPCMBuffer(
                        pcmFormat: source.processingFormat, frameCapacity: frames),
                        let samples = silence.floatChannelData?[0] else { throw ControlError("Bad PCM data") }
                    silence.frameLength = frames
                    samples.update(repeating: 0, count: Int(frames))
                    try await Task.sleep(for: .milliseconds(10))
                    feedTestPCM(silence)
                }
            }
            setRunning(false)
        }
    #endif
}
