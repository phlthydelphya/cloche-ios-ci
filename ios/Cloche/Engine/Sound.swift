import AVFoundation
import AVKit
import SwiftUI

/// The system's speaker picker (AirPlay, Bluetooth, the speaker), as a small button.
struct RoutePicker: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView {
        let v = AVRoutePickerView()
        v.tintColor = UIColor(Cl.ink)
        v.activeTintColor = UIColor(Cl.tangerine)
        v.prioritizesVideoDevices = false
        return v
    }

    func updateUIView(_ v: AVRoutePickerView, context: Context) {}
}

/// A soft two-note chime where the call plays: the PWA's and Android's Test sound.
enum Chime {
    private static var player: AVAudioPlayer?

    @MainActor static func play(done: @escaping () -> Void) {
        let rate = 48_000
        let note = rate * 18 / 100
        var pcm = [Int16](repeating: 0, count: note * 2)
        for i in pcm.indices {
            let hz = i < note ? 660.0 : 880.0
            let t = Double(i % note) / Double(note)
            // A quick rise and a long fall, quiet: a chime, not a beep.
            let envelope = min(1, t * 20) * (1 - t) * (1 - t)
            pcm[i] = Int16(sin(2 * .pi * hz * Double(i) / Double(rate)) * envelope * 0.25 * Double(Int16.max))
        }
        let data = wav(pcm, rate: rate)
        let session = AVAudioSession.sharedInstance()
        if session.category != .playAndRecord {
            try? session.setCategory(.playAndRecord, mode: .videoChat, options: [.defaultToSpeaker, .allowBluetooth])
        }
        try? session.setActive(true)
        player = try? AVAudioPlayer(data: data)
        player?.play()
        let length = Double(pcm.count) / Double(rate)
        DispatchQueue.main.asyncAfter(deadline: .now() + length + 0.1) {
            player = nil
            done()
        }
    }

    /// 16-bit mono PCM as a WAV file.
    private static func wav(_ pcm: [Int16], rate: Int) -> Data {
        var d = Data()
        func put<T: FixedWidthInteger>(_ v: T) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        let bytes = pcm.count * 2
        d.append(contentsOf: Array("RIFF".utf8)); put(UInt32(36 + bytes))
        d.append(contentsOf: Array("WAVE".utf8)); d.append(contentsOf: Array("fmt ".utf8))
        put(UInt32(16)); put(UInt16(1)); put(UInt16(1)); put(UInt32(rate)); put(UInt32(rate * 2)); put(UInt16(2)); put(UInt16(16))
        d.append(contentsOf: Array("data".utf8)); put(UInt32(bytes))
        pcm.forEach { put($0) }
        return d
    }
}
