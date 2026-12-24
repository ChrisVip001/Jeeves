// Opt-in hardware path for the isolated calendar. Never compiled into Jeeves.
#if DESKTOP_FIXTURE
    import AVFoundation
    import CoreAudio

    final class VoiceFixture {
        // Benchmark-only stdin carries the public browser's final mono mix.
        // The recognizer is the same one used by the panel. No input device
        // is opened and the samples are never written to disk.
        @MainActor static func listenPCM() async {
            let speech = Speech(InputGate())
            func send(_ item: Object) {
                guard var data = try? JSONSerialization.data(withJSONObject: item) else { exit(2) }
                data.append(10)
                FileHandle.standardOutput.write(data)
            }
            speech.began = { [weak speech] id in
                if let start = speech?.onset {
                    send(["onset_ms": Int((start * 1000).rounded()), "id": id])
                }
            }
            speech.transcript = { [weak speech] text, id, final in
                var result: Object = ["text": text, "id": id, "final": final]
                if final, let speech {
                    result["alternatives"] = speech.alternatives.map(\.info)
                    result["stop"] = SpokenTurn().isStop(text, alternatives: speech.alternatives)
                    result["unclear"] = speech.unclear
                }
                send(result)
            }
            speech.unavailable = { _ in exit(3) }
            do { try await speech.startTestPCM() } catch { exit(4) }
            send(["ready": true])
            let lines = AsyncStream<String>.makeStream(bufferingPolicy: .bufferingOldest(32))
            DispatchQueue.global().async {
                while let line = readLine() {
                    if case .dropped = lines.continuation.yield(line) { exit(5) }
                }
                lines.continuation.finish()
            }
            for await line in lines.stream {
                guard line.count < 65536,
                    let obj = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? Object,
                    let rate = obj["rate"] as? Double, (8000...96000).contains(rate),
                    let payload = obj["data"] as? String, let data = Data(base64Encoded: payload),
                    !data.isEmpty, data.count % 4 == 0,
                    let format = AVAudioFormat(standardFormatWithSampleRate: rate, channels: 1),
                    let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: UInt32(data.count / 4)),
                    let samples = pcm.floatChannelData?[0]
                else { exit(2) }
                pcm.frameLength = pcm.frameCapacity
                data.copyBytes(to: UnsafeMutableRawBufferPointer(start: samples, count: data.count))
                speech.feedTestPCM(pcm, clockMS: (obj["end_ms"] as? Double).flatMap {
                    (-1e10...1e10).contains($0) ? $0 : nil
                })
            }
            speech.stop()
            #if LOCAL_SPEECH
                LocalDecoder.drain()
            #endif
            exit(0)
        }

        static let sentence =
            "请把星期填成周五，然后我还要和大家核对一下开会的地点和时间，这个会议的其他信息都先保留原样，因为我们还有好几位同事需要从外地过来参加这次讨论，另外还有一位同事刚才说他可能要晚一点到，我现在看一下他发过来的最新安排，等一下，不对，请把星期改成周六，最后告诉我右上角的四位代号。"
        static let first = "请把星期填成周五"
        let microphone: Bool
        private var player: AVAudioPlayer?
        private var started = ProcessInfo.processInfo.systemUptime
        private var firstSignal = 0
        private var sampleToRevokeMs: Double?
        private var lastSignal = 0
        private var buffers = 0
        private var peak: Float = 0
        private var firstCaption = 0
        private var origin: Int?
        private var timeline: Object = [:]
        private var views: [Int] = []

        init(microphone: Bool) { self.microphone = microphone }
        private var ms: Int { Int((ProcessInfo.processInfo.systemUptime - started) * 1000) }

        private static func read<T>(
            _ device: AudioObjectID, _ key: AudioObjectPropertySelector, _ empty: T,
            scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
        ) throws -> T {
            var address = AudioObjectPropertyAddress(
                mSelector: key, mScope: scope, mElement: kAudioObjectPropertyElementMain)
            var value = empty
            var size = UInt32(MemoryLayout<T>.size)
            let result = withUnsafeMutablePointer(to: &value) {
                AudioObjectGetPropertyData(device, &address, 0, nil, &size, $0)
            }
            guard result == noErr else { throw ControlError("Cannot read audio property \(key) (\(result))") }
            return value
        }

        private static func builtIn(_ scope: AudioObjectPropertyScope) throws -> AudioDeviceID {
            let system = AudioObjectID(kAudioObjectSystemObject)
            var property = AudioObjectPropertyAddress(
                mSelector: kAudioHardwarePropertyDevices,
                mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
            var size: UInt32 = 0
            guard AudioObjectGetPropertyDataSize(system, &property, 0, nil, &size) == noErr else {
                throw ControlError("No audio hardware")
            }
            var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.stride)
            guard AudioObjectGetPropertyData(system, &property, 0, nil, &size, &devices) == noErr else {
                throw ControlError("Cannot read audio hardware")
            }
            for device in devices {
                guard
                    (try? read(device, kAudioDevicePropertyTransportType, UInt32(0)))
                        == kAudioDeviceTransportTypeBuiltIn
                else { continue }
                property.mSelector = kAudioDevicePropertyStreams
                property.mScope = scope
                if AudioObjectGetPropertyDataSize(device, &property, 0, nil, &size) == noErr, size > 0 {
                    return device
                }
            }
            throw ControlError("No built-in audio device")
        }

        static func preflight() throws {
            let mic = try builtIn(kAudioDevicePropertyScopeInput)
            let speaker = try builtIn(kAudioDevicePropertyScopeOutput)
            let muted = try read(
                speaker, kAudioDevicePropertyMute, UInt32(0), scope: kAudioDevicePropertyScopeOutput)
            let level = try? read(
                speaker, kAudioHardwareServiceDeviceProperty_VirtualMainVolume, Float(0),
                scope: kAudioDevicePropertyScopeOutput)
            print(
                "Built-in input/output found:", mic != 0 && speaker != 0,
                "muted:", muted != 0, "speaker level:", level ?? -1,
                "microphone permission (3=granted):",
                AVCaptureDevice.authorizationStatus(for: .audio).rawValue)
        }

        // Route only these two clients. Leave system defaults, volume and mute untouched.
        static func inputDevice() throws -> AVCaptureDevice {
            let hardware = try builtIn(kAudioDevicePropertyScopeInput)
            guard
                let uid = try read(
                    hardware, kAudioDevicePropertyDeviceUID, Optional<Unmanaged<CFString>>.none)?
                    .takeRetainedValue(),
                let device = AVCaptureDevice(uniqueID: uid as String)
            else { throw ControlError("No built-in microphone") }
            return device
        }

        static func checkInput() async throws {
            guard AVCaptureDevice.authorizationStatus(for: .audio) == .authorized else {
                throw ControlError("No microphone permission")
            }
            let rate = try await Microphone.check(inputDevice())
            print("Built-in microphone received PCM samples at", rate, "Hz")
        }

        // Only aggregate levels and detector state. No recognizer, player,
        // image source, raw samples on disk or external process.
        @MainActor static func checkRoom() async throws {
            guard ProcessInfo.processInfo.environment["JEEVES_TEST_MICROPHONE"] == "1",
                AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
            else { throw ControlError("Explicit microphone opt-in and permission required") }
            let source = Microphone()
            defer { source.stop() }
            let lock = NSLock()
            var detector = VoiceActivity()
            var rms = [Float]()
            var active = 0
            var longest = 0.0
            var quiet = 0.0
            var release: Int?
            var duration = 0.0
            let stream = source.start(try inputDevice()) { pcm, _ in
                guard let block = VoiceActivity.Block(pcm) else { return }
                lock.withLock {
                    duration += block.duration
                    let state = detector.analyze(block, open: true)
                    rms.append(block.rms)
                    if state.voiced { active += 1 }
                    quiet = state.voiced ? 0 : quiet + block.duration
                    longest = max(longest, quiet)
                    if state.end, release == nil { release = Int(duration * 1000) }
                }
            }
            for try await _ in stream {
                try await Task.sleep(for: .seconds(3))
                lock.withLock {
                    let levels = rms.sorted()
                    if !levels.isEmpty {
                        print("RMS percentiles", [0, 10, 25, 50, 75, 90, 99, 100].map {
                            levels[$0 * (levels.count - 1) / 100] })
                    }
                    print("total", levels.count, "voiced", active, "max quiet ms", Int(longest * 1000),
                        "first release ms", release ?? -1)
                }
                return
            }
            throw ControlError("No microphone samples")
        }

        // A brief device test without a model, a screen grant, or any file
        // containing microphone samples. Emit only timings and booleans.
        @MainActor static func checkAcoustic() async throws {
            guard ProcessInfo.processInfo.environment["JEEVES_TEST_MICROPHONE"] == "1",
                AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
            else { throw ControlError("Explicit microphone opt-in and permission required") }
            let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".aiff")
            defer { try? FileManager.default.removeItem(at: file) }
            let phrase = "请把会议改到周五下午三点半"
            let generation = Process()
            generation.executableURL = URL(fileURLWithPath: "/usr/bin/say")
            generation.arguments = ["-v", "Tingting", "-r", "188", "-o", file.path, phrase]
            try generation.run()
            generation.waitUntilExit()
            guard generation.terminationStatus == 0 else { throw ControlError("No synthetic file") }
            let probe = VoiceFixture(microphone: false)
            try probe.connect(file: file, volume: 0.12)
            let gate = InputGate()
            let token = gate.begin()!
            let speech = Speech(gate)
            speech.probe = probe
            speech.deviceID = try inputDevice().uniqueID
            var final = false
            var began = false
            var failed = false
            var transcribed = false
            var latency: Int?
            var starts = 0
            var captions = 0
            speech.began = { _ in
                starts += 1
                began = !gate.current(token)
            }
            speech.unavailable = { _ in failed = true }
            speech.transcript = { [weak speech] text, _, end in
                captions += 1
                guard end else { return }
                final = true
                let words = text.filter { $0.isLetter || $0.isNumber }
                transcribed = [phrase, "请把会议改到周五下午330", "请把会议改到周五下午3点半"].contains(words)
                latency = speech?.lastVoice.map { Int(1000 * (HostTime.now - $0)) }
            }
            defer { speech.stop(); probe.player?.stop() }
            speech.start()
            let until = ContinuousClock.now + .seconds(9)
            while .now < until && !failed && !final {
                try await Task.sleep(for: .milliseconds(25))
            }
            speech.stop()
            print("segments", starts, "captions", captions, "final", final, "failed", failed,
                "signal ms", probe.firstSignal, probe.lastSignal, "buffers", probe.buffers,
                "peak RMS", sqrt(probe.peak))
            print("Built-in device", probe.timeline["hardwareInputHz"] ?? 0,
                "revoked", began, "sample to revoke ms", probe.sampleToRevokeMs ?? -1,
                "end to transcript ms", latency ?? -1, "matched phrase", transcribed)
            guard !failed && began && final && transcribed else {
                throw ControlError("Acoustic check did not match. Transcript withheld.")
            }
        }

        func connect(file: URL, volume: Float = 0.48) throws {
            let speaker = try Self.builtIn(kAudioDevicePropertyScopeOutput)
            guard
                try Self.read(
                    speaker, kAudioDevicePropertyMute, UInt32(0), scope: kAudioDevicePropertyScopeOutput) == 0
            else {
                throw ControlError("Built-in speaker is muted")
            }
            guard
                let uid = try Self.read(
                    speaker, kAudioDevicePropertyDeviceUID, Optional<Unmanaged<CFString>>.none)?
                    .takeRetainedValue()
            else {
                throw ControlError("No built-in speaker UID")
            }
            let source = try AVAudioPlayer(contentsOf: file)
            source.currentDevice = uid as String
            source.volume = volume
            guard source.prepareToPlay(), source.currentDevice == uid as String else {
                throw ControlError("Wrong output route")
            }
            player = source
        }

        func play(_ rate: Double) throws {
            guard let player, player.play(atTime: player.deviceCurrentTime + 0.45)
            else { throw ControlError("Cannot start the acoustic test") }
            timeline["sourceDurationMs"] = Int(player.duration * 1000)
            timeline["hardwareInputHz"] = rate
        }

        // Called under Speech's sample lock. Never retain microphone buffers.
        func level(_ power: Float, voiced: Bool) {
            buffers += 1
            peak = max(peak, power)
            if voiced {
                if firstSignal == 0 { firstSignal = ms }
                lastSignal = ms
            }
        }

        // First above-threshold buffer on the device clock, converted to
        // host time by Microphone. Exclude ASR and model completion time.
        func revoked(start: TimeInterval?, at now: TimeInterval) {
            guard sampleToRevokeMs == nil, let start, start > 0, start <= now else { return }
            sampleToRevokeMs = (now - start) * 1000
        }

        func attach(_ control: Control) {
            started = ProcessInfo.processInfo.systemUptime
            let speech = control.speech
            let original = speech.transcript
            let error = speech.unavailable
            speech.unavailable = { [weak control] message in
                error?(message)
                if let control { control.fixture.fail(control, message) }
            }
            speech.transcript = { [weak control, weak speech] text, token, final in
                guard let control, let speech else { return }
                if self.origin == nil { self.origin = token }
                guard self.origin == token else {
                    control.fixture.fail(control, "Received more than one utterance")
                    return
                }
                if self.firstCaption == 0 { self.firstCaption = self.ms }
                let wasPartial = control.partial
                original?(text, token, final)
                if wasPartial && !control.partial && !final {
                    self.timeline["retractedMs"] = self.ms
                }
                if final {
                    speech.stop()
                    self.player?.stop()
                    self.timeline["finalMs"] = self.ms
                    control.fixture.record(self.metrics)
                }
            }
            if microphone {
                DispatchQueue.main.asyncAfter(deadline: .now() + 6) { [weak control] in
                    guard let control, control.speech.active, self.firstCaption == 0 else { return }
                    control.speech.stop()
                    self.player?.stop()
                    control.fixture.record(self.metrics)
                    control.fixture.fail(control, "No microphone speech detected within 6 seconds")
                }
            }
        }

        func check(_ text: String, partial: Bool, control: Control) -> Bool {
            func words(_ input: String) -> String { input.filter { $0.isLetter || $0.isNumber } }
            let recognized = words(text)
            let expected = words(partial ? Self.first : Self.sentence)
            // Compare known on-device homophones only at the test boundary.
            // The hardware fixture sends only the fixed script after validation.
            let variants = [expected, expected.replacingOccurrences(of: "右上角", with: "又上角")]
            guard variants.contains(recognized) else {
                let range = zip(recognized, expected).prefix { $0 == $1 }.count
                control.speech.stop()
                player?.stop()
                control.fixture.record(metrics)
                control.fixture.fail(
                    control,
                    "Unexpected test transcript at position \(range), length \(recognized.count). Withheld.")
                return false
            }
            guard partial || timeline["partialText"] != nil else {
                control.fixture.fail(control, "No stable speech prefix")
                return false
            }
            timeline[partial ? "partialMs" : "completeMs"] = ms
            timeline[partial ? "partialText" : "completeText"] =
                microphone ? (partial ? Self.first : Self.sentence) : text
            return true
        }

        func received(_ request: Object, _ info: ResultInfo) {
            guard info.status == "applied", let args = request["data"] as? Object,
                let text = args["text"] as? String
            else { return }
            timeline["readback" + text + "Ms"] = ms
        }

        // Save the isolated calendar exactly as seen by the decision model.
        // Only this test bundle has a playground, no user windows can be selected.
        func recordView(_ uri: String) {
            guard uri.hasPrefix("data:image/jpeg;base64,"),
                let bytes = Data(base64Encoded: String(uri.dropFirst("data:image/jpeg;base64,".count)))
            else { return }
            views.append(ms)
            let url = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent(
                "weekday-\(views.count).jpg")
            try? bytes.write(to: url, options: .atomic)
        }

        var metrics: Object {
            var evidence = timeline
            evidence["source"] = microphone ? "built-in speaker to built-in microphone" : "paced file"
            evidence["firstSignalMs"] = firstSignal
            evidence["sampleToRevokeMs"] = sampleToRevokeMs
            evidence["lastSignalMs"] = lastSignal
            evidence["firstCaptionMs"] = firstCaption
            evidence["buffers"] = buffers
            evidence["peakRms"] = sqrt(peak)
            evidence["viewsMs"] = views
            return ["voice": evidence]
        }
    }
#endif
