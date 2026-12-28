import CoreGraphics
import Foundation

/// The room's cameras as images: each member's newest frame from the door, as a `CGImage`.
/// A first pass that copies frames on the main thread at 24 a second; a Metal layer fed
/// straight from the engine's buffers is the step after this framework.
@MainActor
final class Pictures: ObservableObject {
    struct Frame {
        let image: CGImage
        let degrees: Int
    }

    @Published private(set) var frames: [String: Frame] = [:]
    /// The room's cameras and shares now, as the engine counts them.
    @Published private(set) var tiles: [Tile] = []
    /// This member's own mic, 0 to 1, while it is on.
    @Published private(set) var myLevel: Double = 0
    private var seen: [String: UInt64] = [:]
    private var shown = Set<String>()
    private var buffer = [UInt8]()
    private var timer: Timer?
    private weak var door: Door?

    func start(_ door: Door) {
        stop()
        self.door = door
        timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 24, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
    }

    func stop() {
        timer?.invalidate()
        timer = nil
        door = nil
        frames = [:]
        tiles = []
        myLevel = 0
        seen = [:]
        shown = []
    }

    private func tick() {
        guard let door else { return }
        let tiles = door.tiles()
        if tiles.map(\.member) != self.tiles.map(\.member) { self.tiles = tiles }
        let level = door.micLevel() ?? 0
        if abs(level - myLevel) > 0.05 { myLevel = level }
        let members = Set(tiles.map(\.member))
        for member in members.subtracting(shown) { door.show(member, true) }
        for member in shown.subtracting(members) {
            frames[member] = nil
            seen[member] = nil
        }
        shown = members
        for member in members {
            guard let f = door.picture(member, after: seen[member] ?? 0, into: &buffer),
                  let image = Self.image(buffer, width: f.width, height: f.height) else { continue }
            seen[member] = f.seq
            frames[member] = Frame(image: image, degrees: f.degrees)
        }
    }

    /// A share's tile for a screenshot, with no door.
    func demoTiles(_ t: [Tile]) { tiles = t }

    /// BGRA rows `width * 4` apart, as cloche_video_frame writes them.
    nonisolated static func image(_ bytes: [UInt8], width: Int, height: Int) -> CGImage? {
        let count = width * height * 4
        guard width > 0, height > 0, bytes.count >= count,
              let provider = CGDataProvider(data: Data(bytes[0..<count]) as CFData) else { return nil }
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        return CGImage(
            width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info, provider: provider,
            decode: nil, shouldInterpolate: true, intent: .defaultIntent
        )
    }
}
