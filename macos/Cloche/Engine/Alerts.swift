import AppKit
import AudioToolbox
import AVFoundation
import CoreAudio
import UserNotifications

/// Telling the person about the room while Cloche isn't the app in front: a knock at the door
/// for a host, a message in the chat. Each alert says who, never what they wrote, so nothing
/// from the room is kept in Notification Center. Off in Settings, nothing is shown.
@MainActor
enum Alerts {
    static var on: Bool {
        get { UserDefaults.standard.object(forKey: "alerts") as? Bool ?? true }
        set { UserDefaults.standard.set(newValue, forKey: "alerts") }
    }

    static func ask() {
        guard on else { return }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    /// A knock: a chime in the app, and an alert while another app is in front.
    static func knock(_ name: String?) {
        guard on else { return }
        NSSound(named: "Glass")?.play()
        post(id: "knock", title: "\(name ?? "Someone") is at the door", body: "Open Cloche to let them in.")
    }

    static func message(from name: String) {
        post(id: "chat", title: "New message in the room", body: "From \(name)")
    }

    private static func post(id: String, title: String, body: String) {
        guard on, !NSApp.isActive else { return }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        // One alert of each kind at a time: a newer one replaces the last.
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
    }

    /// Takes the room's alerts away when the room ends.
    static func clear() {
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }
}

/// The mic's level before the call, for the meter while getting ready. Nothing is recorded:
/// the level of each buffer is all that is kept.
@MainActor
final class MicMeter: ObservableObject {
    @Published private(set) var level: Double = 0
    private var engine: AVAudioEngineBox?

    func start(device: AudioDeviceID? = nil) {
        guard engine == nil else { return }
        let box = AVAudioEngineBox { [weak self] level in
            Task { @MainActor in self?.level = level }
        }
        engine = box.start(device: device) ? box : nil
    }

    /// Moves a running meter to another mic.
    func restart(device: AudioDeviceID?) {
        guard engine != nil else { return }
        stop()
        start(device: device)
    }

    func stop() {
        engine?.stop()
        engine = nil
        level = 0
    }
}

/// The audio engine's tap, off the main actor.
final class AVAudioEngineBox: @unchecked Sendable {
    private let engine = AVAudioEngine()
    private let report: (Double) -> Void

    init(report: @escaping (Double) -> Void) { self.report = report }

    func start(device: AudioDeviceID?) -> Bool {
        let input = engine.inputNode
        if var id = device, let unit = input.audioUnit {
            AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                                 &id, UInt32(MemoryLayout<AudioDeviceID>.size))
        }
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { return false }
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [report] buffer, _ in
            guard let ch = buffer.floatChannelData?[0] else { return }
            var sum: Float = 0
            let n = Int(buffer.frameLength)
            for i in 0..<n { sum += ch[i] * ch[i] }
            let rms = n > 0 ? sqrt(sum / Float(n)) : 0
            // About -50 dB to 0 dB, as 0 to 1.
            let db = 20 * log10(max(rms, 0.000_01))
            report(Double(max(0, min(1, (db + 50) / 50))))
        }
        do {
            try engine.start()
            return true
        } catch {
            input.removeTap(onBus: 0)
            return false
        }
    }

    func stop() {
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
    }
}
