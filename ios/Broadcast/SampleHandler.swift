import AVFoundation
import CoreVideo
import ReplayKit
import VideoToolbox

/// The screen broadcast iOS starts from Cloche's share tile. It scales each
/// picture of the screen to at most 1280 on its long side, about 15 a second,
/// and hands it to the app, which sends it to the room, with the sound other
/// apps play.
final class SampleHandler: RPBroadcastSampleHandler {
    private var fd: Int32 = -1
    private var last: CFTimeInterval = 0
    private var transfer: VTPixelTransferSession?
    private var pool: CVPixelBufferPool?
    private var poolSize = (width: 0, height: 0)
    private var packed: [UInt8] = []
    private let resampler = Resampler()

    override func broadcastStarted(withSetupInfo setupInfo: [String: NSObject]?) {
        fd = ScreenPipe.path.map { ScreenPipe.socket($0, listen: false) } ?? -1
        if fd < 0 {
            stop("Open Cloche in a room, then share your screen from there.")
            return
        }
        VTPixelTransferSessionCreate(allocator: nil, pixelTransferSessionOut: &transfer)
    }

    override func broadcastFinished() { hangUp() }

    override func processSampleBuffer(_ sampleBuffer: CMSampleBuffer, with type: RPSampleBufferType) {
        if type == .audioApp, fd >= 0 {
            sound(sampleBuffer)
            return
        }
        guard type == .video, fd >= 0, let source = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let now = CACurrentMediaTime()
        guard now - last >= 1.0 / 15 else { return }
        last = now
        let size = ScreenPipe.size(CVPixelBufferGetWidth(source), CVPixelBufferGetHeight(source))
        guard let picture = scale(source, size) else { return }
        if !send(picture, size) {
            hangUp()
            stop("Cloche stopped sharing your screen.")
        }
    }

    /// The sound other apps play, as the share sends it.
    private func sound(_ sample: CMSampleBuffer) {
        guard let desc = CMSampleBufferGetFormatDescription(sample),
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc),
              let format = AVAudioFormat(streamDescription: asbd) else { return }
        let frames = AVAudioFrameCount(CMSampleBufferGetNumSamples(sample))
        guard frames > 0, let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return }
        pcm.frameLength = frames
        guard CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(frames), into: pcm.mutableAudioBufferList) == noErr else { return }
        let samples = resampler.convert(pcm)
        guard !samples.isEmpty else { return }
        var head = [UInt32](repeating: 0, count: ScreenPipe.headerSize / 4)
        head[0] = ScreenPipe.soundMagic
        head[1] = UInt32(samples.count)
        let ok = head.withUnsafeBytes { ScreenPipe.write(fd, $0.baseAddress!, ScreenPipe.headerSize) }
            && samples.withUnsafeBytes { ScreenPipe.write(fd, $0.baseAddress!, $0.count) }
        if !ok {
            hangUp()
            stop("Cloche stopped sharing your screen.")
        }
    }

    private func hangUp() {
        if fd >= 0 { close(fd) }
        fd = -1
    }

    private func stop(_ why: String) {
        finishBroadcastWithError(NSError(domain: "app.getcloche.cloche", code: 1, userInfo: [NSLocalizedDescriptionKey: why]))
    }

    private func scale(_ source: CVPixelBuffer, _ size: (width: Int, height: Int)) -> CVPixelBuffer? {
        guard let transfer else { return nil }
        if pool == nil || poolSize != size {
            let attributes: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
                kCVPixelBufferWidthKey: size.width,
                kCVPixelBufferHeightKey: size.height,
                kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
            ]
            pool = nil
            CVPixelBufferPoolCreate(nil, nil, attributes as CFDictionary, &pool)
            poolSize = size
        }
        guard let pool else { return nil }
        var out: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, pool, &out)
        guard let out, VTPixelTransferSessionTransferImage(transfer, from: source, to: out) == noErr else { return nil }
        return out
    }

    /// The header and both planes packed without row padding, in one write.
    private func send(_ picture: CVPixelBuffer, _ size: (width: Int, height: Int)) -> Bool {
        let (w, h) = size
        let total = ScreenPipe.headerSize + ScreenPipe.body(w, h)
        if packed.count != total { packed = [UInt8](repeating: 0, count: total) }
        CVPixelBufferLockBaseAddress(picture, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(picture, .readOnly) }
        guard let y = CVPixelBufferGetBaseAddressOfPlane(picture, 0),
              let uv = CVPixelBufferGetBaseAddressOfPlane(picture, 1) else { return true }
        let yStride = CVPixelBufferGetBytesPerRowOfPlane(picture, 0)
        let uvStride = CVPixelBufferGetBytesPerRowOfPlane(picture, 1)
        return packed.withUnsafeMutableBytes { out -> Bool in
            guard let base = out.baseAddress else { return false }
            let head = base.assumingMemoryBound(to: UInt32.self)
            head.update(repeating: 0, count: ScreenPipe.headerSize / 4)
            head[0] = ScreenPipe.magic
            head[1] = UInt32(w)
            head[2] = UInt32(h)
            var at = base + ScreenPipe.headerSize
            for row in 0..<h {
                memcpy(at, y + row * yStride, w)
                at += w
            }
            for row in 0..<(h / 2) {
                memcpy(at, uv + row * uvStride, w)
                at += w
            }
            return ScreenPipe.write(fd, base, total)
        }
    }
}
