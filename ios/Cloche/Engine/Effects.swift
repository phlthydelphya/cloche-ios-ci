import AVFoundation
import CoreImage
import Vision

/// Who Follow keeps in the picture.
enum Follow: String, CaseIterable, Codable, Identifiable {
    case off, me, group
    var id: String { rawValue }
    var label: String {
        switch self {
        case .off: return "Off"
        case .me: return "Follow me"
        case .group: return "Group follow"
        }
    }
}

/// The camera effects that are on (the web's and Windows' `Effects`). All off at first.
struct CameraEffects: Codable, Equatable {
    var blur = false
    var lowLight = false
    var grain = false
    var mirror = false
    var light = false
    var follow = Follow.off

    var any: Bool { blur || lowLight || grain || mirror || light || follow != .off }
    var count: Int { [blur, lowLight, grain, mirror, light, follow != .off].filter { $0 }.count }
}

/// The camera effects on the camera's NV12 frames before they go to the room and the preview:
/// Blur background, Auto low light, Reduce grain, Portrait light, Mirror my video and Follow.
/// The person mask and the faces come from Vision on this iPhone, on their own queue, so the
/// camera never waits for them. Blur fails closed: while there is no mask, the whole frame is
/// blurred. Nothing is kept beyond the latest mask.
final class EffectsBox: @unchecked Sendable {
    private let lock = NSLock()
    private var on = CameraEffects()
    private var mask: CIImage?
    private var faces: [CGRect] = []
    private var looking = false
    private var crop: CGRect?
    private var dim = false
    private var frames = 0
    private var pool: CVPixelBufferPool?
    private var poolSize = (0, 0)
    private let context = CIContext(options: [.cacheIntermediates: false])
    private let vision = DispatchQueue(label: "cloche.effects")

    var current: CameraEffects {
        get { lock.lock(); defer { lock.unlock() }; return on }
        set {
            lock.lock()
            on = newValue
            if !newValue.blur && !newValue.light { mask = nil }
            if newValue.follow == .off { faces = []; crop = nil }
            lock.unlock()
        }
    }

    /// The frame with the effects on it, or the same frame when none are on.
    func process(_ pixels: CVPixelBuffer) -> CVPixelBuffer {
        let e = current
        guard e.any else { return pixels }
        let w = CVPixelBufferGetWidth(pixels), h = CVPixelBufferGetHeight(pixels)
        let extent = CGRect(x: 0, y: 0, width: w, height: h)
        if e.blur || e.light || e.follow != .off { look(pixels, e) }
        lock.lock()
        let mask = self.mask.map { m in
            m.transformed(by: CGAffineTransform(scaleX: CGFloat(w) / m.extent.width, y: CGFloat(h) / m.extent.height))
        }
        let faces = self.faces
        lock.unlock()

        var image = CIImage(cvPixelBuffer: pixels)
        if e.grain {
            image = image.applyingFilter("CINoiseReduction", parameters: ["inputNoiseLevel": 0.03, "inputSharpness": 0.4])
        }
        if e.lowLight {
            frames += 1
            if frames % 15 == 1 { dim = luma(image) < 0.38 }
            if dim {
                image = image
                    .applyingFilter("CIHighlightShadowAdjust", parameters: ["inputShadowAmount": 0.7])
                    .applyingFilter("CIExposureAdjust", parameters: ["inputEV": 0.5])
            }
        }
        if e.light, let mask {
            let lit = image.applyingFilter("CIExposureAdjust", parameters: ["inputEV": 0.35])
                .applyingFilter("CIVibrance", parameters: ["inputAmount": 0.15])
            image = lit.applyingFilter("CIBlendWithMask", parameters: [kCIInputBackgroundImageKey: image, kCIInputMaskImageKey: mask])
        }
        if e.blur {
            let blurred = image.clampedToExtent().applyingGaussianBlur(sigma: 16).cropped(to: extent)
            if let mask {
                image = image.applyingFilter("CIBlendWithMask", parameters: [kCIInputBackgroundImageKey: blurred, kCIInputMaskImageKey: mask])
            } else {
                image = blurred
            }
        }
        if e.follow != .off {
            let r = follow(faces, e.follow, CGFloat(w), CGFloat(h))
            image = image.cropped(to: r)
                .transformed(by: CGAffineTransform(translationX: -r.minX, y: -r.minY))
                .transformed(by: CGAffineTransform(scaleX: CGFloat(w) / r.width, y: CGFloat(h) / r.height))
        }
        if e.mirror {
            image = image.transformed(by: CGAffineTransform(scaleX: -1, y: 1).translatedBy(x: -CGFloat(w), y: 0))
        }
        guard let out = buffer(w, h) else { return pixels }
        context.render(image.cropped(to: extent), to: out)
        return out
    }

    /// Asks Vision for the person mask and the faces, when it isn't already busy.
    private func look(_ pixels: CVPixelBuffer, _ e: CameraEffects) {
        lock.lock()
        if looking {
            lock.unlock()
            return
        }
        looking = true
        lock.unlock()
        vision.async { [weak self] in
            guard let self else { return }
            var requests: [VNRequest] = []
            let person = VNGeneratePersonSegmentationRequest()
            person.qualityLevel = .balanced
            person.outputPixelFormat = kCVPixelFormatType_OneComponent8
            if e.blur || e.light { requests.append(person) }
            let face = VNDetectFaceRectanglesRequest()
            if e.follow != .off { requests.append(face) }
            try? VNImageRequestHandler(cvPixelBuffer: pixels, options: [:]).perform(requests)
            let mask = (person.results?.first?.pixelBuffer).map { CIImage(cvPixelBuffer: $0) }
            let faces = (face.results ?? []).map(\.boundingBox)
            self.lock.lock()
            if e.blur || e.light, let mask { self.mask = mask }
            if e.follow != .off { self.faces = faces }
            self.looking = false
            self.lock.unlock()
        }
    }

    /// Where Follow looks: around the biggest face, or every face, eased toward it each frame.
    private func follow(_ faces: [CGRect], _ who: Follow, _ w: CGFloat, _ h: CGFloat) -> CGRect {
        let full = CGRect(x: 0, y: 0, width: w, height: h)
        let picked = who == .me ? faces.max { $0.width * $0.height < $1.width * $1.height }.map { [$0] } ?? [] : faces
        var target = full
        if let first = picked.first {
            let box = picked.dropFirst().reduce(first) { $0.union($1) }
            let around = CGRect(x: box.minX * w, y: box.minY * h, width: box.width * w, height: box.height * h)
            let width = min(w, max(w * 0.5, around.width * 3, around.height * 3 * w / h))
            let height = width * h / w
            let x = min(max(around.midX - width / 2, 0), w - width)
            let y = min(max(around.midY - height * 0.45, 0), h - height)
            target = CGRect(x: x, y: y, width: width, height: height)
        }
        let was = crop ?? full
        let k: CGFloat = 0.12
        let now = CGRect(
            x: was.minX + (target.minX - was.minX) * k, y: was.minY + (target.minY - was.minY) * k,
            width: was.width + (target.width - was.width) * k, height: was.height + (target.height - was.height) * k
        )
        crop = now
        return now
    }

    /// The frame's mean brightness, 0 to 1.
    private func luma(_ image: CIImage) -> Double {
        let avg = image.applyingFilter("CIAreaAverage", parameters: [kCIInputExtentKey: CIVector(cgRect: image.extent)])
        var px = [UInt8](repeating: 0, count: 4)
        context.render(avg, toBitmap: &px, rowBytes: 4, bounds: CGRect(x: 0, y: 0, width: 1, height: 1), format: .RGBA8, colorSpace: nil)
        return (0.299 * Double(px[0]) + 0.587 * Double(px[1]) + 0.114 * Double(px[2])) / 255
    }

    private func buffer(_ w: Int, _ h: Int) -> CVPixelBuffer? {
        if pool == nil || poolSize != (w, h) {
            let attributes: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
                kCVPixelBufferWidthKey: w,
                kCVPixelBufferHeightKey: h,
                kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
            ]
            pool = nil
            CVPixelBufferPoolCreate(nil, nil, attributes as CFDictionary, &pool)
            poolSize = (w, h)
        }
        guard let pool else { return nil }
        var out: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, pool, &out)
        return out
    }
}

/// A frame wrapped for a sample buffer layer, shown at once.
func displaySample(_ pixels: CVPixelBuffer) -> CMSampleBuffer? {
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
