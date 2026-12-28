import AVFoundation
import MediaToolbox
import VideoToolbox

/// Films and playlists played into the room as a share, with their sound: the room sees and
/// hears them as it would a shared screen, and this iPhone plays them too. The files stay where
/// they are; nothing is copied or kept.
@MainActor
final class Films: ObservableObject {
    @Published private(set) var playing = false
    @Published private(set) var paused = false
    @Published private(set) var title: String?
    @Published private(set) var left = 0

    var door: () -> Door? = { nil }
    var note: (String) -> Void = { _ in }

    /// The share's size: films are fitted into it, with bars where they don't fill it.
    static let size = (width: 1280, height: 720)

    private var player: AVQueuePlayer?
    private var outputs: [AVPlayerItem: AVPlayerItemVideoOutput] = [:]
    private var names: [AVPlayerItem: String] = [:]
    private var opened: [URL] = []
    private var tick: Timer?
    private var ended: NSObjectProtocol?
    private let pump = FilmPump()

    /// Plays `urls` in order into the room.
    func play(_ urls: [URL]) {
        guard !urls.isEmpty, !playing else { return }
        guard let door = door(), door.shareStart(width: Self.size.width, height: Self.size.height, sound: true) else {
            note(shareNoCall)
            return
        }
        pump.door = door
        opened = urls.filter { $0.startAccessingSecurityScopedResource() }
        playing = true
        paused = false
        Task {
            var items: [AVPlayerItem] = []
            for url in urls {
                let item = AVPlayerItem(asset: AVURLAsset(url: url))
                let output = AVPlayerItemVideoOutput(pixelBufferAttributes: [
                    kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
                ])
                item.add(output)
                outputs[item] = output
                names[item] = url.deletingPathExtension().lastPathComponent
                if let track = try? await item.asset.loadTracks(withMediaType: .audio).first {
                    item.audioMix = pump.mix(for: track)
                }
                items.append(item)
            }
            guard playing else { return }
            let p = AVQueuePlayer(items: items)
            p.actionAtItemEnd = .advance
            player = p
            left = items.count
            title = items.first.flatMap { names[$0] }
            ended = NotificationCenter.default.addObserver(forName: .AVPlayerItemDidPlayToEndTime, object: nil, queue: .main) { [weak self] n in
                Task { @MainActor in self?.itemEnded(n.object as? AVPlayerItem) }
            }
            p.play()
            tick = Timer.scheduledTimer(withTimeInterval: 1.0 / 30, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.frame() }
            }
        }
    }

    func pause() {
        guard let player else { return }
        if paused { player.play() } else { player.pause() }
        paused.toggle()
    }

    func next() {
        guard let player else { return }
        if player.items().count <= 1 { stop() } else { player.advanceToNextItem(); update() }
    }

    /// Stops the films and the share.
    func stop() {
        guard playing else { return }
        playing = false
        tick?.invalidate()
        tick = nil
        if let ended { NotificationCenter.default.removeObserver(ended) }
        ended = nil
        player?.pause()
        player?.removeAllItems()
        player = nil
        outputs = [:]
        names = [:]
        title = nil
        left = 0
        pump.door?.shareStop()
        pump.door = nil
        opened.forEach { $0.stopAccessingSecurityScopedResource() }
        opened = []
    }

    private func itemEnded(_ item: AVPlayerItem?) {
        guard let item, outputs[item] != nil else { return }
        outputs[item] = nil
        if player?.items().filter({ $0 != item }).isEmpty ?? true { stop() } else { update() }
    }

    private func update() {
        let now = player?.currentItem
        title = now.flatMap { names[$0] }
        left = player?.items().count ?? 0
    }

    private func frame() {
        guard playing, !paused, let item = player?.currentItem, let output = outputs[item] else { return }
        let t = output.itemTime(forHostTime: CACurrentMediaTime())
        guard output.hasNewPixelBuffer(forItemTime: t), let pixels = output.copyPixelBuffer(forItemTime: t, itemTimeForDisplay: nil) else { return }
        pump.send(pixels)
    }
}

/// The films' pictures fitted to the share and their sound chunked for it, off the main thread.
final class FilmPump: @unchecked Sendable {
    private let lock = NSLock()
    private weak var held: Door?
    var door: Door? {
        get { lock.lock(); defer { lock.unlock() }; return held }
        set { lock.lock(); held = newValue; lock.unlock() }
    }

    private let queue = DispatchQueue(label: "cloche.films")
    private var transfer: VTPixelTransferSession?
    private var pool: CVPixelBufferPool?
    private let resampler = Resampler()
    private var pending: [Int16] = []

    init() {
        VTPixelTransferSessionCreate(allocator: nil, pixelTransferSessionOut: &transfer)
        if let transfer {
            VTSessionSetProperty(transfer, key: kVTPixelTransferPropertyKey_ScalingMode, value: kVTScalingMode_Letterbox)
        }
        let attributes: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
            kCVPixelBufferWidthKey: Films.size.width,
            kCVPixelBufferHeightKey: Films.size.height,
            kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
        ]
        CVPixelBufferPoolCreate(nil, nil, attributes as CFDictionary, &pool)
    }

    func send(_ pixels: CVPixelBuffer) {
        queue.async { [self] in
            guard let door, let transfer, let pool else { return }
            var out: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBuffer(nil, pool, &out)
            guard let out, VTPixelTransferSessionTransferImage(transfer, from: pixels, to: out) == noErr else { return }
            CVPixelBufferLockBaseAddress(out, .readOnly)
            defer { CVPixelBufferUnlockBaseAddress(out, .readOnly) }
            guard let y = CVPixelBufferGetBaseAddressOfPlane(out, 0), let uv = CVPixelBufferGetBaseAddressOfPlane(out, 1) else { return }
            let ys = CVPixelBufferGetBytesPerRowOfPlane(out, 0), uvs = CVPixelBufferGetBytesPerRowOfPlane(out, 1)
            let w = Films.size.width, h = Films.size.height
            door.screenFrame(
                y: y.assumingMemoryBound(to: UInt8.self), yLength: ys * CVPixelBufferGetHeightOfPlane(out, 0), yStride: ys,
                uv: uv.assumingMemoryBound(to: UInt8.self), uvLength: uvs * CVPixelBufferGetHeightOfPlane(out, 1), uvStride: uvs,
                width: w, height: h, timestampUs: Int64(CACurrentMediaTime() * 1_000_000)
            )
        }
    }

    /// The sound as the player plays it, a copy of each piece taken for the share.
    func sound(_ pcm: AVAudioPCMBuffer) {
        queue.async { [self] in
            guard let door else { return }
            pending.append(contentsOf: resampler.convert(pcm))
            let feed = Door.soundFeed
            var at = 0
            while pending.count - at >= feed {
                door.screenSound(Array(pending[at..<(at + feed)]))
                at += feed
            }
            pending.removeFirst(at)
            if pending.count > feed * 50 { pending.removeAll() }
        }
    }

    /// An audio mix whose tap hands the track's sound to `sound`, leaving it to play as it is.
    func mix(for track: AVAssetTrack) -> AVAudioMix? {
        let context = TapContext(pump: self)
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: UnsafeMutableRawPointer(Unmanaged.passRetained(context).toOpaque()),
            init: { _, clientInfo, storage in storage.pointee = clientInfo },
            finalize: { tap in
                Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).release()
            },
            prepare: { tap, _, format in
                let c = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
                c.format = AVAudioFormat(streamDescription: format)
            },
            unprepare: nil,
            process: { tap, frames, _, list, framesOut, flagsOut in
                guard MTAudioProcessingTapGetSourceAudio(tap, frames, list, flagsOut, nil, framesOut) == noErr else { return }
                let c = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
                c.take(list, Int(framesOut.pointee))
            }
        )
        var tap: MTAudioProcessingTap?
        guard MTAudioProcessingTapCreate(kCFAllocatorDefault, &callbacks, kMTAudioProcessingTapCreationFlag_PostEffects, &tap) == noErr,
              let tap else { return nil }
        let params = AVMutableAudioMixInputParameters(track: track)
        params.audioTapProcessor = tap
        let mix = AVMutableAudioMix()
        mix.inputParameters = [params]
        return mix
    }
}

/// What the audio tap knows: where the sound goes, and in what format it comes.
final class TapContext {
    let pump: FilmPump
    var format: AVAudioFormat?
    init(pump: FilmPump) { self.pump = pump }

    func take(_ list: UnsafeMutablePointer<AudioBufferList>, _ frames: Int) {
        guard let format, frames > 0, let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)) else { return }
        pcm.frameLength = AVAudioFrameCount(frames)
        let from = UnsafeMutableAudioBufferListPointer(list)
        let to = UnsafeMutableAudioBufferListPointer(pcm.mutableAudioBufferList)
        for i in 0..<min(from.count, to.count) {
            guard let src = from[i].mData, let dst = to[i].mData else { continue }
            memcpy(dst, src, Int(min(from[i].mDataByteSize, to[i].mDataByteSize)))
        }
        pump.sound(pcm)
    }
}
