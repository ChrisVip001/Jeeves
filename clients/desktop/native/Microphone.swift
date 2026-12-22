import AVFoundation

// One capture session per listening interval. Opening a device is not proof
// of input. Report readiness on the first PCM buffer and fail on a stalled route.
final class Microphone: NSObject, AVCaptureAudioDataOutputSampleBufferDelegate {
    private let queue = DispatchQueue(label: "jeeves.mic", qos: .userInitiated)
    private let session = AVCaptureSession()
    private let output = AVCaptureAudioDataOutput()
    private let status = AsyncThrowingStream<Double, Error>.makeStream()
    private var timer: DispatchSourceTimer?
    private var sampleRate: Double?
    private var receive: ((AVAudioPCMBuffer, TimeInterval?) -> Void)?

    func start(
        _ device: AVCaptureDevice?, receive: @escaping (AVAudioPCMBuffer, TimeInterval?) -> Void = { _, _ in }
    ) -> AsyncThrowingStream<Double, Error> {
        queue.async { [self] in
            do {
                guard let device else { throw ControlError("没有可用的麦克风。") }
                let input = try AVCaptureDeviceInput(device: device)
                guard self.session.canAddInput(input) else { throw ControlError("无法连接麦克风。") }
                self.session.addInput(input)
                self.output.audioSettings = [
                    AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMIsFloatKey: true, AVLinearPCMBitDepthKey: 32,
                    AVLinearPCMIsNonInterleaved: false, AVNumberOfChannelsKey: 1, AVLinearPCMIsBigEndianKey: false,
                ]
                self.output.setSampleBufferDelegate(self, queue: self.queue)
                guard self.session.canAddOutput(self.output) else { throw ControlError("无法读取麦克风。") }
                self.session.addOutput(self.output)
                self.receive = receive
                self.session.startRunning()
                let timer = DispatchSource.makeTimerSource(queue: self.queue)
                timer.setEventHandler { [weak self] in
                    self?.finish(ControlError("未收到麦克风声音。请检查输入设备并重新开启听写。"))
                }
                timer.schedule(deadline: .now() + 4)
                self.timer = timer
                timer.resume()
            } catch { self.finish(error) }
        }
        return status.stream
    }

    func stop() {
        queue.async { self.finish(nil) }
    }

    private func finish(_ error: Error?) {
        receive = nil
        timer?.cancel()
        timer = nil
        status.continuation.finish(throwing: error)
        output.setSampleBufferDelegate(nil, queue: nil)
        if session.isRunning { session.stopRunning() }
    }

    func captureOutput(
        _ output: AVCaptureOutput, didOutput sample: CMSampleBuffer, from connection: AVCaptureConnection
    ) {
        guard let receive, let description = sample.formatDescription, sample.numSamples > 0 else { return }
        let format = AVAudioFormat(cmAudioFormatDescription: description)
        guard format.commonFormat == .pcmFormatFloat32, format.channelCount == 1, format.sampleRate > 0,
            sampleRate == nil || sampleRate == format.sampleRate,
            let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(sample.numSamples))
        else { return finish(ControlError("麦克风格式已改变，请重新开启听写。")) }
        pcm.frameLength = AVAudioFrameCount(sample.numSamples)
        guard
            CMSampleBufferCopyPCMDataIntoAudioBufferList(
                sample, at: 0, frameCount: Int32(sample.numSamples), into: pcm.mutableAudioBufferList) == noErr
        else { return finish(ControlError("无法读取麦克风采样。")) }
        timer?.schedule(deadline: .now() + 2)
        if sampleRate == nil {
            sampleRate = format.sampleRate
            status.continuation.yield(format.sampleRate)
        }
        let start = session.synchronizationClock.map {
            CMSyncConvertTime(sample.presentationTimeStamp, from: $0, to: CMClockGetHostTimeClock()).seconds
        }
        receive(pcm, start)
    }

    static func check(_ device: AVCaptureDevice?) async throws -> Double {
        let mic = Microphone()
        defer { mic.stop() }
        for try await rate in mic.start(device) { return rate }
        throw ControlError("未收到麦克风采样。")
    }
}
