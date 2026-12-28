import AVKit
import CoreMedia
import SwiftUI
import UIKit

/**
 The room floating in picture-in-picture, as Android's floating room: the stage alone (a share
 first, else the pins, else who's talking, else the first other person), with no controls. It
 floats when Cloche goes to the background during a call, or when asked from Layout.
 */
@MainActor
final class PictureFloat: NSObject, ObservableObject, AVPictureInPictureControllerDelegate {
    @Published private(set) var active = false
    @Published private(set) var possible = false

    private let shown = SampleView()
    private var layer: AVSampleBufferDisplayLayer { shown.sample }
    private var controller: AVPictureInPictureController?
    private var feeding: Timer?
    private var buffer: [UInt8] = []
    private var seen: UInt64 = 0
    private var member: String?
    private weak var source: UIView?
    /// Who floats, asked each frame: a member id, or nil for nobody.
    var pick: () -> String? = { nil }
    var door: () -> Door? = { nil }

    /// Sets the floating window up over `view`, the room on screen.
    func attach(_ view: UIView) {
        guard AVPictureInPictureController.isPictureInPictureSupported(), source !== view else { return }
        source = view
        layer.videoGravity = .resizeAspect
        let call = AVPictureInPictureVideoCallViewController()
        call.preferredContentSize = CGSize(width: 360, height: 480)
        shown.backgroundColor = UIColor(Cl.slate)
        shown.removeFromSuperview()
        shown.translatesAutoresizingMaskIntoConstraints = false
        call.view.addSubview(shown)
        NSLayoutConstraint.activate([
            shown.leadingAnchor.constraint(equalTo: call.view.leadingAnchor),
            shown.trailingAnchor.constraint(equalTo: call.view.trailingAnchor),
            shown.topAnchor.constraint(equalTo: call.view.topAnchor),
            shown.bottomAnchor.constraint(equalTo: call.view.bottomAnchor),
        ])
        let content = AVPictureInPictureController.ContentSource(activeVideoCallSourceView: view, contentViewController: call)
        let controller = AVPictureInPictureController(contentSource: content)
        controller.canStartPictureInPictureAutomaticallyFromInline = true
        controller.delegate = self
        self.controller = controller
        possible = true
        startFeeding()
    }

    /// Floats the room now.
    func float() { controller?.startPictureInPicture() }

    /// The room is over: no more floating.
    func detach() {
        controller?.stopPictureInPicture()
        controller = nil
        feeding?.invalidate()
        feeding = nil
        layer.flushAndRemoveImage()
        possible = false
        member = nil
        source = nil
    }

    private func startFeeding() {
        feeding?.invalidate()
        feeding = Timer.scheduledTimer(withTimeInterval: 1.0 / 15, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.feed() }
        }
    }

    private func feed() {
        guard let door = door() else { return }
        let who = pick()
        if who != member {
            member = who
            seen = 0
            if let who { door.show(who, true) }
        }
        guard let who, let frame = door.picture(who, after: seen, into: &buffer) else { return }
        seen = frame.seq
        guard let sample = sampleBuffer(width: frame.width, height: frame.height) else { return }
        if layer.status == .failed { layer.flush() }
        layer.enqueue(sample)
    }

    /// The latest BGRA picture as a sample buffer to show at once.
    private func sampleBuffer(width: Int, height: Int) -> CMSampleBuffer? {
        var pixels: CVPixelBuffer?
        let attrs = [kCVPixelBufferIOSurfacePropertiesKey: [:]] as CFDictionary
        guard CVPixelBufferCreate(kCFAllocatorDefault, width, height, kCVPixelFormatType_32BGRA, attrs, &pixels) == kCVReturnSuccess,
              let pixels else { return nil }
        CVPixelBufferLockBaseAddress(pixels, [])
        if let base = CVPixelBufferGetBaseAddress(pixels) {
            let row = CVPixelBufferGetBytesPerRow(pixels)
            buffer.withUnsafeBytes { src in
                for y in 0..<height {
                    memcpy(base.advanced(by: y * row), src.baseAddress!.advanced(by: y * width * 4), width * 4)
                }
            }
        }
        CVPixelBufferUnlockBaseAddress(pixels, [])
        var format: CMVideoFormatDescription?
        CMVideoFormatDescriptionCreateForImageBuffer(allocator: kCFAllocatorDefault, imageBuffer: pixels, formatDescriptionOut: &format)
        guard let format else { return nil }
        var timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        CMSampleBufferCreateReadyWithImageBuffer(allocator: kCFAllocatorDefault, imageBuffer: pixels, formatDescription: format, sampleTiming: &timing, sampleBufferOut: &sample)
        if let sample, let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true), CFArrayGetCount(attachments) > 0 {
            let dict = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(dict, Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(), Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        }
        return sample
    }

    nonisolated func pictureInPictureControllerDidStartPictureInPicture(_ c: AVPictureInPictureController) {
        Task { @MainActor in self.active = true }
    }

    nonisolated func pictureInPictureControllerDidStopPictureInPicture(_ c: AVPictureInPictureController) {
        Task { @MainActor in self.active = false }
    }
}

/// A view drawn by a sample buffer layer, sized with it.
final class SampleView: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
    var sample: AVSampleBufferDisplayLayer { layer as! AVSampleBufferDisplayLayer }
}

/// The view the floating window rises from: the room on screen.
struct FloatSource: UIViewRepresentable {
    let floating: PictureFloat

    func makeUIView(context: Context) -> UIView {
        let v = UIView()
        v.isUserInteractionEnabled = false
        v.backgroundColor = .clear
        DispatchQueue.main.async { floating.attach(v) }
        return v
    }

    func updateUIView(_ v: UIView, context: Context) {}
}
