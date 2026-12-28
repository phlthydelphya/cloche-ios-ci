import AVFoundation
import AppKit
import SwiftUI

/// The Mac's camera: a preview for getting ready and the room, and NV12 frames for the
/// door to send once the call starts. Frames go nowhere until `door` is set.
final class MacCamera: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "cloche.camera")
    private let lock = NSLock()
    private var sink: Door?
    private var configured = false

    /// The door that sends this camera's frames, or nil to keep them on this Mac.
    var door: Door? {
        get { lock.lock(); defer { lock.unlock() }; return sink }
        set { lock.lock(); sink = newValue; lock.unlock() }
    }

    /// Whether the Mac has a camera at all.
    static var available: Bool { AVCaptureDevice.default(for: .video) != nil }

    /// Asks for the camera and the mic the first time; true when both may be used.
    static func askAccess() async -> (camera: Bool, mic: Bool) {
        async let camera = AVCaptureDevice.requestAccess(for: .video)
        async let mic = AVCaptureDevice.requestAccess(for: .audio)
        return await (camera, mic)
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

    private func configure() {
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device) else { return }
        session.beginConfiguration()
        session.sessionPreset = .high
        if session.canAddInput(input) { session.addInput(input) }
        let output = AVCaptureVideoDataOutput()
        // NV12, as cloche_video_camera_frame takes it.
        output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: queue)
        if session.canAddOutput(output) { session.addOutput(output) }
        session.commitConfiguration()
        configured = true
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        guard let door, let pixels = CMSampleBufferGetImageBuffer(sampleBuffer),
              CVPixelBufferGetPlaneCount(pixels) == 2 else { return }
        CVPixelBufferLockBaseAddress(pixels, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let y = CVPixelBufferGetBaseAddressOfPlane(pixels, 0),
              let uv = CVPixelBufferGetBaseAddressOfPlane(pixels, 1) else { return }
        let yStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 0)
        let uvStride = CVPixelBufferGetBytesPerRowOfPlane(pixels, 1)
        let time = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        door.cameraFrame(
            y: y.assumingMemoryBound(to: UInt8.self), yLength: yStride * CVPixelBufferGetHeightOfPlane(pixels, 0), yStride: yStride,
            uv: uv.assumingMemoryBound(to: UInt8.self), uvLength: uvStride * CVPixelBufferGetHeightOfPlane(pixels, 1), uvStride: uvStride,
            width: CVPixelBufferGetWidth(pixels), height: CVPixelBufferGetHeight(pixels),
            // A Mac's camera is always upright.
            rotation: 0, timestampUs: Int64(CMTimeGetSeconds(time) * 1_000_000)
        )
    }
}

/// The camera's live picture, mirrored as people expect to see themselves.
struct CameraPreview: NSViewRepresentable {
    let session: AVCaptureSession

    func makeNSView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.preview.session = session
        return view
    }

    func updateNSView(_ view: PreviewView, context: Context) {}

    final class PreviewView: NSView {
        let preview = AVCaptureVideoPreviewLayer()

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            preview.videoGravity = .resizeAspectFill
            layer = preview
        }

        required init?(coder: NSCoder) { nil }

        override func layout() {
            super.layout()
            if let connection = preview.connection, connection.isVideoMirroringSupported {
                connection.automaticallyAdjustsVideoMirroring = false
                connection.isVideoMirrored = true
            }
        }
    }
}
