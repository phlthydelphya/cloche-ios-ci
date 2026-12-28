import AVFoundation
import CoreImage
import SwiftUI
import UIKit

/**
 The phone's camera: one capture session for the preview in getting ready and for the call.
 Frames go to `onFrame` as NV12 pixel buffers, upright for a portrait phone; the preview layer
 shows the same session. Nothing is recorded.
 */
final class Camera: NSObject, ObservableObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "cloche.camera")
    private let output = AVCaptureVideoDataOutput()
    private var input: AVCaptureDeviceInput?
    private let frameLock = NSLock()
    private var frameSink: ((CVPixelBuffer, CMTime) -> Void)?
    /// The camera effects, on every frame before it goes anywhere.
    let effects = EffectsBox()
    private var previews = NSHashTable<SampleView>.weakObjects()
    private var shown: (on: Bool, flip: Bool) = (false, false)
    @Published private(set) var front = true
    @Published private(set) var running = false

    static var hasCamera: Bool {
        AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .front) != nil
            || AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back) != nil
    }

    static var canFlip: Bool {
        AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .front) != nil
            && AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back) != nil
    }

    /// Where each frame goes, on the camera's queue; nil drops them.
    func onFrame(_ sink: ((CVPixelBuffer, CMTime) -> Void)?) {
        frameLock.lock()
        frameSink = sink
        frameLock.unlock()
    }

    func start(front: Bool) {
        queue.async { [self] in
            configure(front: front)
            if !session.isRunning { session.startRunning() }
            let on = session.isRunning
            DispatchQueue.main.async { self.running = on; self.front = front }
        }
    }

    func stop() {
        queue.async { [self] in
            if session.isRunning { session.stopRunning() }
            DispatchQueue.main.async { self.running = false }
        }
    }

    func use(front: Bool) {
        queue.async { [self] in
            configure(front: front)
            DispatchQueue.main.async { self.front = front }
        }
    }

    private func configure(front: Bool) {
        let position: AVCaptureDevice.Position = front ? .front : .back
        if input?.device.position == position { return }
        guard let device = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: position),
              let newInput = try? AVCaptureDeviceInput(device: device) else { return }
        session.beginConfiguration()
        if session.canSetSessionPreset(.vga640x480) { session.sessionPreset = .vga640x480 }
        if let input { session.removeInput(input) }
        if session.canAddInput(newInput) {
            session.addInput(newInput)
            input = newInput
        }
        if !session.outputs.contains(output) {
            output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange]
            output.alwaysDiscardsLateVideoFrames = true
            output.setSampleBufferDelegate(self, queue: queue)
            if session.canAddOutput(output) { session.addOutput(output) }
        }
        if let connection = output.connection(with: .video) {
            if connection.isVideoOrientationSupported { connection.videoOrientation = .portrait }
            // The room sees you as you are; the preview alone is mirrored.
            if connection.isVideoMirroringSupported {
                connection.automaticallyAdjustsVideoMirroring = false
                connection.isVideoMirrored = false
            }
        }
        session.commitConfiguration()
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        guard let raw = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let e = effects.current
        let pixels = effects.process(raw)
        frameLock.lock()
        let sink = frameSink
        let views = previews.allObjects
        frameLock.unlock()
        // With effects on, the preview shows the frames as the room gets them.
        let state = (on: e.any, flip: (input?.device.position == .front) != e.mirror)
        if state != shown {
            shown = state
            DispatchQueue.main.async { views.forEach { Camera.style($0, state) } }
        }
        if e.any, !views.isEmpty, let sample = displaySample(pixels) {
            for v in views {
                if v.sample.status == .failed { v.sample.flush() }
                v.sample.enqueue(sample)
            }
        }
        sink?(pixels, CMSampleBufferGetPresentationTimeStamp(sampleBuffer))
    }

    /// Shows a preview the effects frames, as they are now.
    func addPreview(_ v: SampleView) {
        frameLock.lock()
        previews.add(v)
        frameLock.unlock()
        let e = effects.current
        Camera.style(v, (e.any, front != e.mirror))
    }

    private static func style(_ v: SampleView, _ state: (on: Bool, flip: Bool)) {
        v.isHidden = !state.on
        v.transform = state.flip ? CGAffineTransform(scaleX: -1, y: 1) : .identity
    }

    /// Sends one NV12 pixel buffer to the door's call.
    static func send(_ pixels: CVPixelBuffer, at time: CMTime, to door: Door) {
        guard CVPixelBufferGetPlaneCount(pixels) == 2 else { return }
        CVPixelBufferLockBaseAddress(pixels, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let y = CVPixelBufferGetBaseAddressOfPlane(pixels, 0),
              let uv = CVPixelBufferGetBaseAddressOfPlane(pixels, 1) else { return }
        let width = CVPixelBufferGetWidth(pixels)
        let height = CVPixelBufferGetHeight(pixels)
        let yStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 0)
        let uvStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 1)
        let yRows = CVPixelBufferGetHeightOfPlane(pixels, 0)
        let uvRows = CVPixelBufferGetHeightOfPlane(pixels, 1)
        let us = time.isValid ? Int64(CMTimeGetSeconds(time) * 1_000_000) : 0
        door.cameraFrame(
            y: y.assumingMemoryBound(to: UInt8.self), yLength: yStride * yRows, yStride: yStride,
            uv: uv.assumingMemoryBound(to: UInt8.self), uvLength: uvStride * uvRows, uvStride: uvStride,
            width: width, height: height, rotation: 0, timestampUs: us
        )
    }

    /// A small JPEG of the frame for the peephole, mirrored as the guest sees it.
    static func peek(_ pixels: CVPixelBuffer, mirror: Bool) -> Data? {
        var image = CIImage(cvPixelBuffer: pixels)
        let scale = 240 / max(image.extent.width, image.extent.height)
        image = image.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        if mirror { image = image.transformed(by: CGAffineTransform(scaleX: -1, y: 1).translatedBy(x: -image.extent.width, y: 0)) }
        let context = CIContext(options: [.useSoftwareRenderer: false])
        guard let cg = context.createCGImage(image, from: image.extent) else { return nil }
        return UIImage(cgImage: cg).jpegData(compressionQuality: 0.6)
    }
}

/// The camera's picture, mirrored for the front camera as a mirror would.
struct CameraPreview: UIViewRepresentable {
    let camera: Camera

    final class PreviewView: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
        /// The camera with its effects on, over the plain preview while any are on.
        let processed = SampleView()
    }

    func makeUIView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.preview.session = camera.session
        view.preview.videoGravity = .resizeAspectFill
        view.isAccessibilityElement = false
        view.processed.sample.videoGravity = .resizeAspectFill
        view.processed.frame = view.bounds
        view.processed.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(view.processed)
        camera.addPreview(view.processed)
        return view
    }

    func updateUIView(_ view: PreviewView, context: Context) {}
}

/// The audio session for a call: play and record, voice processing on, the speaker by default.
enum CallAudio {
    static func begin() {
        let s = AVAudioSession.sharedInstance()
        try? s.setCategory(.playAndRecord, mode: .videoChat, options: [.allowBluetooth, .allowBluetoothA2DP, .defaultToSpeaker])
        try? s.setActive(true)
    }

    static func end() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    /// The speaker or headset the sound plays through now, in words.
    static var route: String {
        AVAudioSession.sharedInstance().currentRoute.outputs.first?.portName ?? "iPhone"
    }
}

/// The camera and microphone permissions.
enum Permissions {
    static var camera: AVAuthorizationStatus { AVCaptureDevice.authorizationStatus(for: .video) }
    static var mic: AVAuthorizationStatus { AVCaptureDevice.authorizationStatus(for: .audio) }

    static func ask() async -> (camera: Bool, mic: Bool) {
        let c = await AVCaptureDevice.requestAccess(for: .video)
        let m = await AVCaptureDevice.requestAccess(for: .audio)
        return (c, m)
    }
}

/// A member's camera in the room, pulled from the engine about 15 times a second.
@MainActor
final class TilePicture: ObservableObject {
    @Published private(set) var image: CGImage?
    @Published private(set) var degrees = 0
    private var seen: UInt64 = 0
    private var buffer: [UInt8] = []
    private var timer: Timer?
    private weak var door: Door?
    private let member: String

    init(member: String) { self.member = member }

    func start(_ door: Door) {
        guard timer == nil else { return }
        self.door = door
        door.show(member, true)
        timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 15, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.pull() }
        }
    }

    func stop() {
        timer?.invalidate()
        timer = nil
        door?.show(member, false)
        image = nil
    }

    private func pull() {
        guard let door, let p = door.picture(member, after: seen, into: &buffer) else { return }
        seen = p.seq
        degrees = p.degrees
        let bytes = p.width * p.height * 4
        guard bytes <= buffer.count, let provider = CGDataProvider(data: Data(buffer[0..<bytes]) as CFData) else { return }
        image = CGImage(
            width: p.width, height: p.height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: p.width * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
        )
    }
}
