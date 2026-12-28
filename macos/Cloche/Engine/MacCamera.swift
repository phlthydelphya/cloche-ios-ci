import AVFoundation
import AppKit
import CoreImage
import SwiftUI

/// The Mac's camera: its frames through the camera effects (Effects.swift, shared with iOS),
/// then to the previews on screen and, once the call starts, to the door. Frames go nowhere
/// until `door` is set. While knocking, a small picture now and then goes to the host's
/// peephole when the room shows one.
final class MacCamera: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    let session = AVCaptureSession()
    let effects = EffectsBox()
    private let queue = DispatchQueue(label: "cloche.camera")
    private let lock = NSLock()
    private var sink: Door?
    private var peeking = false
    private var lastPeek = Date.distantPast
    private var input: AVCaptureDeviceInput?
    private var configured = false
    private let previews = NSHashTable<SampleLayerView>.weakObjects()

    /// The door that sends this camera's frames, or nil to keep them on this Mac.
    var door: Door? {
        get { lock.lock(); defer { lock.unlock() }; return sink }
        set { lock.lock(); sink = newValue; lock.unlock() }
    }

    /// While knocking: send the host's peephole a small picture every few seconds.
    var peephole: Bool {
        get { lock.lock(); defer { lock.unlock() }; return peeking }
        set { lock.lock(); peeking = newValue; lock.unlock() }
    }

    /// The cameras this Mac has, built in and attached (Continuity Camera included).
    static var devices: [AVCaptureDevice] {
        AVCaptureDevice.DiscoverySession(
            deviceTypes: [.builtInWideAngleCamera, .external, .continuityCamera, .deskViewCamera],
            mediaType: .video, position: .unspecified
        ).devices
    }

    /// Whether the Mac has a camera at all.
    static var available: Bool { !devices.isEmpty }

    /// Asks for the camera and the mic the first time; true when each may be used.
    static func askAccess() async -> (camera: Bool, mic: Bool) {
        async let camera = AVCaptureDevice.requestAccess(for: .video)
        async let mic = AVCaptureDevice.requestAccess(for: .audio)
        return await (camera, mic)
    }

    /// The camera chosen in Settings, else the Mac's own.
    private static func chosen() -> AVCaptureDevice? {
        let id = UserDefaults.standard.string(forKey: "camera_id")
        return devices.first(where: { $0.uniqueID == id }) ?? AVCaptureDevice.default(for: .video) ?? devices.first
    }

    func start() {
        queue.async { [self] in
            if !configured { configure() }
            if configured && !session.isRunning { session.startRunning() }
        }
    }

    func stop() {
        queue.async { [self] in
            if session.isRunning { session.stopRunning() }
        }
    }

    /// Switches to the camera now chosen in Settings.
    func reselect() {
        queue.async { [self] in
            guard configured, let device = Self.chosen(), device.uniqueID != input?.device.uniqueID,
                  let next = try? AVCaptureDeviceInput(device: device) else { return }
            session.beginConfiguration()
            if let input { session.removeInput(input) }
            if session.canAddInput(next) {
                session.addInput(next)
                input = next
            }
            session.commitConfiguration()
        }
    }

    private func configure() {
        guard let device = Self.chosen(), let input = try? AVCaptureDeviceInput(device: device) else { return }
        session.beginConfiguration()
        if session.canSetSessionPreset(.hd1280x720) { session.sessionPreset = .hd1280x720 }
        if session.canAddInput(input) {
            session.addInput(input)
            self.input = input
        }
        let output = AVCaptureVideoDataOutput()
        // NV12, as cloche_video_camera_frame and the effects take it.
        output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: queue)
        if session.canAddOutput(output) { session.addOutput(output) }
        session.commitConfiguration()
        configured = true
    }

    /// A preview on screen: the frames as the room gets them, mirrored unless Mirror my video is on.
    func addPreview(_ view: SampleLayerView) {
        lock.lock()
        previews.add(view)
        lock.unlock()
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        guard let raw = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let e = effects.current
        let pixels = effects.process(raw)
        lock.lock()
        let door = sink
        let views = previews.allObjects
        let peek = peeking && Date().timeIntervalSince(lastPeek) > 3
        if peek { lastPeek = Date() }
        lock.unlock()
        if !views.isEmpty, let sample = displaySample(pixels) {
            let flip = !e.mirror
            DispatchQueue.main.async {
                for v in views { v.show(sample, mirrored: flip) }
            }
        }
        guard let door else { return }
        if peek { door.peekImage(Self.peek(pixels)) }
        Self.send(pixels, at: CMSampleBufferGetPresentationTimeStamp(sampleBuffer), to: door)
    }

    /// Sends one NV12 pixel buffer to the door's call. A Mac's camera is always upright.
    static func send(_ pixels: CVPixelBuffer, at time: CMTime, to door: Door) {
        guard CVPixelBufferGetPlaneCount(pixels) == 2 else { return }
        CVPixelBufferLockBaseAddress(pixels, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let y = CVPixelBufferGetBaseAddressOfPlane(pixels, 0),
              let uv = CVPixelBufferGetBaseAddressOfPlane(pixels, 1) else { return }
        let yStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 0)
        let uvStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 1)
        let us = time.isValid ? Int64(CMTimeGetSeconds(time) * 1_000_000) : 0
        door.cameraFrame(
            y: y.assumingMemoryBound(to: UInt8.self), yLength: yStride * CVPixelBufferGetHeightOfPlane(pixels, 0), yStride: yStride,
            uv: uv.assumingMemoryBound(to: UInt8.self), uvLength: uvStride * CVPixelBufferGetHeightOfPlane(pixels, 1), uvStride: uvStride,
            width: CVPixelBufferGetWidth(pixels), height: CVPixelBufferGetHeight(pixels),
            rotation: 0, timestampUs: us
        )
    }

    /// A small JPEG of the frame for the host's peephole, mirrored as the guest sees it.
    static func peek(_ pixels: CVPixelBuffer) -> Data? {
        var image = CIImage(cvPixelBuffer: pixels)
        let scale = 240 / max(image.extent.width, image.extent.height)
        image = image.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        image = image.transformed(by: CGAffineTransform(scaleX: -1, y: 1).translatedBy(x: -image.extent.width, y: 0))
        let context = CIContext()
        guard let cg = context.createCGImage(image, from: image.extent) else { return nil }
        return NSBitmapImageRep(cgImage: cg).representation(using: .jpeg, properties: [.compressionFactor: 0.6])
    }
}

/// An NSView that shows sample buffers: the camera's frames after the effects.
final class SampleLayerView: NSView {
    let sample = AVSampleBufferDisplayLayer()

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer = CALayer()
        sample.videoGravity = .resizeAspectFill
        layer?.addSublayer(sample)
    }

    required init?(coder: NSCoder) { nil }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        sample.frame = bounds
        CATransaction.commit()
    }

    func show(_ buffer: CMSampleBuffer, mirrored: Bool) {
        if sample.status == .failed { sample.flush() }
        let flip = mirrored ? CATransform3DMakeScale(-1, 1, 1) : CATransform3DIdentity
        if !CATransform3DEqualToTransform(sample.transform, flip) {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            sample.transform = flip
            CATransaction.commit()
        }
        sample.enqueue(buffer)
    }
}

/// The camera's live picture, with its effects, as people expect to see themselves.
struct CameraPreview: NSViewRepresentable {
    let camera: MacCamera

    func makeNSView(context: Context) -> SampleLayerView {
        let view = SampleLayerView()
        camera.addPreview(view)
        return view
    }

    func updateNSView(_ view: SampleLayerView, context: Context) {}
}
