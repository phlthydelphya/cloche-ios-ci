import AVFoundation
import CoreMedia
import ScreenCaptureKit

/// Sharing this Mac's screen, a window or an app with the room, through ScreenCaptureKit and
/// macOS's own content picker, so the person always chooses what is shared. Frames go to the
/// door as NV12 at up to 1920 on the long side and 15 a second; with sound, the shared app's
/// sound goes as 16-bit stereo at 48 kHz, Cloche's own left out.
final class ScreenShare: NSObject, SCContentSharingPickerObserver, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private let queue = DispatchQueue(label: "cloche.screen")
    private let lock = NSLock()
    private var stream: SCStream?
    private var door: Door?
    private var sound = false
    private var pending: [Int16] = []

    /// On the main actor: sharing started (true) or stopped (false), with a note to show.
    var changed: (Bool, String?) -> Void = { _, _ in }

    var sharing: Bool { lock.lock(); defer { lock.unlock() }; return stream != nil }

    /// Opens macOS's picker; the share starts once the person picks something.
    func pick(for door: Door, sound: Bool) {
        lock.lock()
        self.door = door
        self.sound = sound
        lock.unlock()
        let picker = SCContentSharingPicker.shared
        picker.add(self)
        var config = SCContentSharingPickerConfiguration()
        config.allowedPickerModes = [.singleDisplay, .singleWindow, .singleApplication]
        config.excludedBundleIDs = [Bundle.main.bundleIdentifier ?? ""]
        picker.defaultConfiguration = config
        picker.isActive = true
        picker.present()
    }

    func stop(note: String? = nil) {
        lock.lock()
        let stream = self.stream
        let door = self.door
        self.stream = nil
        pending = []
        lock.unlock()
        stream?.stopCapture { _ in }
        door?.shareStop()
        SCContentSharingPicker.shared.isActive = false
        DispatchQueue.main.async { self.changed(false, note) }
    }

    // MARK: The picker

    func contentSharingPicker(_ picker: SCContentSharingPicker, didUpdateWith filter: SCContentFilter, for stream: SCStream?) {
        if let stream {
            stream.updateContentFilter(filter) { _ in }
            return
        }
        start(filter)
    }

    func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        if stream == nil { picker.isActive = false }
    }

    func contentSharingPickerStartDidFailWithError(_ error: Error) {
        DispatchQueue.main.async { self.changed(false, "Cloche couldn't share your screen. Check Screen Recording for Cloche in System Settings.") }
    }

    private func start(_ filter: SCContentFilter) {
        lock.lock()
        let door = self.door
        let sound = self.sound
        lock.unlock()
        guard let door else { return }
        let size = Self.size(filter.contentRect.size, scale: CGFloat(filter.pointPixelScale))
        let config = SCStreamConfiguration()
        config.width = size.width
        config.height = size.height
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        config.minimumFrameInterval = CMTime(value: 1, timescale: 15)
        config.showsCursor = true
        config.capturesAudio = sound
        config.sampleRate = 48_000
        config.channelCount = 2
        config.excludesCurrentProcessAudio = true
        guard door.shareStart(width: size.width, height: size.height, sound: sound) else {
            DispatchQueue.main.async { self.changed(false, "The room didn't take your screen just now.") }
            return
        }
        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        do {
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
            if sound { try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: queue) }
        } catch {
            door.shareStop()
            DispatchQueue.main.async { self.changed(false, "Cloche couldn't share your screen.") }
            return
        }
        lock.lock()
        self.stream = stream
        lock.unlock()
        stream.startCapture { [weak self] error in
            guard let self else { return }
            if error != nil {
                self.stop(note: "Cloche couldn't share your screen. Check Screen Recording for Cloche in System Settings.")
            } else {
                DispatchQueue.main.async { self.changed(true, nil) }
            }
        }
    }

    /// The share's size in pixels: the content's, the long side at most 1920, both even.
    static func size(_ points: CGSize, scale: CGFloat) -> (width: Int, height: Int) {
        var w = max(points.width * max(scale, 1), 2)
        var h = max(points.height * max(scale, 1), 2)
        let long = max(w, h)
        if long > 1920 {
            w = w * 1920 / long
            h = h * 1920 / long
        }
        return (Int(w) & ~1, Int(h) & ~1)
    }

    // MARK: The stream

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        stop(note: "Screen sharing stopped.")
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        lock.lock()
        let door = self.door
        lock.unlock()
        guard let door, sampleBuffer.isValid else { return }
        switch type {
        case .screen: frame(sampleBuffer, door)
        case .audio: audio(sampleBuffer, door)
        default: break
        }
    }

    private func frame(_ sample: CMSampleBuffer, _ door: Door) {
        // Only frames with new pixels: ScreenCaptureKit also sends idle and blank ones.
        guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let raw = attachments.first?[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete,
              let pixels = CMSampleBufferGetImageBuffer(sample), CVPixelBufferGetPlaneCount(pixels) == 2 else { return }
        CVPixelBufferLockBaseAddress(pixels, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let y = CVPixelBufferGetBaseAddressOfPlane(pixels, 0),
              let uv = CVPixelBufferGetBaseAddressOfPlane(pixels, 1) else { return }
        let yStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 0)
        let uvStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 1)
        let time = CMSampleBufferGetPresentationTimeStamp(sample)
        door.screenFrame(
            y: y.assumingMemoryBound(to: UInt8.self), yLength: yStride * CVPixelBufferGetHeightOfPlane(pixels, 0), yStride: yStride,
            uv: uv.assumingMemoryBound(to: UInt8.self), uvLength: uvStride * CVPixelBufferGetHeightOfPlane(pixels, 1), uvStride: uvStride,
            width: CVPixelBufferGetWidth(pixels), height: CVPixelBufferGetHeight(pixels),
            timestampUs: time.isValid ? Int64(CMTimeGetSeconds(time) * 1_000_000) : 0
        )
    }

    /// The shared sound as 16-bit stereo, handed over in the engine's 10 ms pieces.
    private func audio(_ sample: CMSampleBuffer, _ door: Door) {
        guard let format = CMSampleBufferGetFormatDescription(sample),
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee,
              asbd.mFormatID == kAudioFormatLinearPCM, asbd.mBitsPerChannel == 32 else { return }
        let interleaved = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved == 0
        let channels = Int(asbd.mChannelsPerFrame)
        var out: [Int16] = []
        try? sample.withAudioBufferList { list, _ in
            let frames = CMSampleBufferGetNumSamples(sample)
            out.reserveCapacity(frames * 2)
            func clamp(_ f: Float) -> Int16 { Int16(max(-1, min(1, f)) * 32767) }
            if interleaved, let data = list.first?.mData {
                let p = data.assumingMemoryBound(to: Float.self)
                for i in 0..<frames {
                    let l = p[i * channels]
                    let r = channels > 1 ? p[i * channels + 1] : l
                    out.append(clamp(l))
                    out.append(clamp(r))
                }
            } else if let left = list.first?.mData {
                let l = left.assumingMemoryBound(to: Float.self)
                let r = (list.count > 1 ? list[1].mData : left)?.assumingMemoryBound(to: Float.self) ?? l
                for i in 0..<frames {
                    out.append(clamp(l[i]))
                    out.append(clamp(r[i]))
                }
            }
        }
        let feed = Door.soundFeed
        guard feed > 0 else { return }
        lock.lock()
        pending.append(contentsOf: out)
        var pieces: [[Int16]] = []
        while pending.count >= feed {
            pieces.append(Array(pending.prefix(feed)))
            pending.removeFirst(feed)
        }
        lock.unlock()
        for piece in pieces { door.screenSound(piece) }
    }
}
