import AVFoundation
import AppKit
import Speech

// The audio callback revokes the previous instruction at speech onset.
// Every subsequent recognition result belongs to that same physical utterance.
final class Speech {
    private typealias Samples = AsyncStream<AVAudioPCMBuffer>
    private let gate: InputGate
    private var microphone: Microphone?
    private let lock = NSLock()
    private var input: Samples.Continuation?
    private var lead: [AVAudioPCMBuffer] = []
    private var leadDuration = 0.0
    private var detector = VoiceActivity()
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
    var transcript: ((String, Int, Bool) -> Void)?
    var unavailable: ((String) -> Void)?

    init(_ gate: InputGate) { self.gate = gate }

    @MainActor private func configure(_ id: Int) async throws {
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

    private func setRunning(_ value: Bool) {
        lock.lock()
        running = value
        if value {
            if waitForSentence { detector.release = 0.88 }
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
                while let first = lead.first, leadDuration > 0.32, lead.count > 1 {
                    leadDuration -= Double(first.frameLength) / first.format.sampleRate
                    lead.removeFirst()
                }
                return
            }
            let id = gate.pause("正在听，请继续", force: true, voice: true)
            #if DESKTOP_FIXTURE
                probe?.revoked(start: start, at: HostTime.now)
            #endif
            let pair = Samples.makeStream(bufferingPolicy: .bufferingOldest(256))
            input = pair.continuation
            let origin = start.map { $0 - leadDuration }
            for b in lead { input?.yield(b) }
            lead.removeAll()
            leadDuration = 0
            DispatchQueue.main.async {
                self.onset = start
                self.recognize(pair.stream, id, buffer.format, origin: origin)
            }
        }
        if case .dropped = input?.yield(buffer) {
            running = false
            gate.pause("音频积压，听写已暂停", force: true)
            DispatchQueue.main.async { self.fail("音频积压，请重新开启听写。") }
        }
        if state.end || !running {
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
                for await buffer in audio { request.append(buffer) }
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
            let samples = audio.map { input -> AnalyzerInput in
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
        setRunning(false)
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
