import AVFoundation
import SwiftUI

/// The mic's level before the call, from the input's own samples. Nothing is kept.
@MainActor
final class MicMeter: ObservableObject {
    @Published private(set) var level: Float = 0
    private let engine = AVAudioEngine()
    private var running = false

    func start() {
        guard !running, Permissions.mic == .authorized else { return }
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0 else { return }
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
            guard let data = buffer.floatChannelData?[0] else { return }
            var sum: Float = 0
            for i in 0..<Int(buffer.frameLength) { sum += data[i] * data[i] }
            let rms = sqrt(sum / Float(max(buffer.frameLength, 1)))
            let level = min(1, rms * 12)
            Task { @MainActor in self?.level = level }
        }
        try? AVAudioSession.sharedInstance().setCategory(.playAndRecord, mode: .videoChat, options: [.defaultToSpeaker, .allowBluetooth])
        try? AVAudioSession.sharedInstance().setActive(true)
        running = (try? engine.start()) != nil
    }

    func stop() {
        guard running else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        running = false
        level = 0
    }
}

/// The mic's level as nine tangerine bars.
struct MicBars: View {
    let level: Float
    private let shape: [CGFloat] = [0.27, 0.47, 0.73, 1, 0.6, 0.87, 0.4, 0.67, 0.27]

    var body: some View {
        HStack(spacing: 5) {
            ForEach(shape.indices, id: \.self) { i in
                Capsule().fill(Cl.tangerine)
                    .frame(width: 5, height: max(5, 30 * shape[i] * (0.2 + 0.8 * CGFloat(min(max(level, 0), 1)))))
            }
        }
        .frame(height: 30)
        .animation(.easeOut(duration: 0.12), value: level)
        .accessibilityElement()
        .accessibilityLabel(level > 0.05 ? "Your mic is picking you up" : "Your mic hears quiet")
    }
}

/**
 Getting ready: the camera's picture, the camera and mic on or resting, which camera, the mic's
 level, and the sound settings. The room's rules, read from its meta, hold Knock until they are met.
 */
struct GreenRoomView: View {
    @ObservedObject var model: CallModel
    let link: String
    var host = false
    /// In the tour, getting ready is only shown: the camera and the mic stay off.
    var tour = false

    @State private var cameraOk = Permissions.camera == .authorized
    @State private var micOk = Permissions.mic == .authorized
    @State private var asked = Permissions.camera != .notDetermined && Permissions.mic != .notDetermined
    @State private var name = ""
    @State private var roomName = ""
    @State private var sound = false
    @StateObject private var meter = MicMeter()

    private var camera: Bool { !tour && cameraOk && model.setup.camera }
    private var mic: Bool { !tour && micOk && model.setup.mic }

    var body: some View {
        HomePage {
            BackLabel(host ? "Getting ready" : "Knock") { host ? model.toStart() : model.toStart(link) }
            VStack(alignment: .leading, spacing: 8) {
                Heading(host ? "A room with a you" : "Come in.")
                if !host { BodyText("The room key inside your invite link stays on this device.") }
            }
            if !tour && (!cameraOk || !micOk) {
                BodyText("Cloche needs your camera and microphone so people in the room can see and hear you. It doesn't record anything, and nothing is kept on this iPhone after the call.")
                if asked {
                    BodyText("You can still go in. You can turn them on later in Settings.")
                    OutlinePill("Open Settings") {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    }
                } else {
                    OutlinePill("Allow camera and microphone") {
                        Task {
                            let r = await Permissions.ask()
                            cameraOk = r.camera
                            micOk = r.mic
                            asked = true
                            startDevices()
                        }
                    }
                }
            }
            preview
            DisclosureGroup(isExpanded: $sound) {
                soundSettings.padding(.top, 8)
            } label: {
                Text("Sound settings").font(.cl(.body, .semibold))
            }
            .tint(Cl.ink)
            LabeledField(
                label: "The name you actually like",
                text: $name,
                help: host ? "It's how the room sees you." : "Add your name so the host knows who's knocking.",
                placeholder: "Your name",
                capitalization: .words
            )
            if host {
                LabeledField(label: "Name the room", text: Binding(get: { roomName }, set: { roomName = String($0.prefix(Engine.roomNameMax)) }),
                             help: "Only people with the link will see it.", placeholder: "Optional")
                BodyText("Anyone with this link can knock. You decide who comes in.")
                PrimaryPill("Pull up a chair", enabled: !name.trimmingCharacters(in: .whitespaces).isEmpty && !tour) {
                    model.host(link, name: name, mic: micOk, camera: cameraOk, roomName: roomName)
                }
            } else {
                metaLines
                PrimaryPill("Knock", enabled: canKnock) { model.knock(link, name: name, mic: micOk, camera: cameraOk) }
            }
        }
        .onAppear {
            name = model.name
            startDevices()
        }
        .onDisappear {
            meter.stop()
            // The call takes the camera over on the way in; otherwise it rests.
            if model.door == nil { model.camera.stop() }
        }
        .onChange(of: model.setup.camera) { _ in startDevices() }
        .onChange(of: model.setup.mic) { _ in startDevices() }
    }

    private func startDevices() {
        guard !tour else { return }
        if camera { model.camera.start(front: model.setup.front) } else { model.camera.stop() }
        if mic { meter.start() } else { meter.stop() }
    }

    private var unmet: String? {
        guard case .open(let rules?) = model.meta else { return nil }
        if rules.camera == .on && !camera { return Camera.hasCamera ? "This room asks for cameras on. Turn yours on to knock." : "This room asks for cameras on, and this iPhone has none." }
        if rules.camera == .off && camera { return "This room asks for cameras off. Rest yours to knock." }
        if rules.mic == .on && !mic { return "This room asks for mics on. Turn yours on to knock." }
        if rules.mic == .off && mic { return "This room asks for mics off. Rest yours to knock." }
        return nil
    }

    private var canKnock: Bool {
        guard !name.trimmingCharacters(in: .whitespaces).isEmpty, case .open = model.meta else { return false }
        return unmet == nil
    }

    @ViewBuilder private var metaLines: some View {
        switch model.meta {
        case nil:
            HStack(spacing: 12) {
                ProgressView().tint(Cl.tangerine)
                BodyText("Checking the room…")
            }
        case .missing?, .badLink?:
            BodyText("This room has ended, or the link is old. Ask the host for a new one.")
        case .offline?:
            BodyText("We can’t reach the room. Check your connection and try again.")
            OutlinePill("Try again") { model.readMeta(link) }
        case .open(let rules)?:
            if let rules { BodyText(rulesSentence(rules)) }
            BodyText(unmet ?? "Once is usually enough, the host knows you’ve arrived.")
        }
    }

    /// The preview (the boards' dark card on the light page).
    private var preview: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 32, style: .continuous).fill(Cl.avocadoShade)
            if camera {
                CameraPreview(session: model.camera.session)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
                    .clipShape(RoundedRectangle(cornerRadius: 32, style: .continuous))
            } else {
                Initial(id: "you", name: name.isEmpty ? "?" : name, size: 112, tone: model.seatTone).padding(.bottom, 40)
            }
            VStack {
                HStack(alignment: .top) {
                    Text("Only you can see this")
                        .font(.cl(.caption, .bold)).foregroundStyle(Cl.whippedCream)
                        .padding(.horizontal, 12).padding(.vertical, 6)
                        .background(Capsule().fill(Cl.avocadoSkin))
                    Spacer()
                    if mic { MicBars(level: meter.level) }
                }
                Spacer()
                HStack(spacing: 8) {
                    if micOk || tour {
                        CallButton(symbol: model.setup.mic ? "mic.fill" : "mic.slash.fill", label: "Mic", on: model.setup.mic) {
                            model.change { $0.mic.toggle() }
                        }
                    }
                    if cameraOk || tour {
                        CallButton(symbol: model.setup.camera ? "video.fill" : "video.slash.fill", label: "Camera", on: model.setup.camera) {
                            model.change { $0.camera.toggle() }
                        }
                    }
                    if camera && Camera.canFlip {
                        CallButton(symbol: "arrow.triangle.2.circlepath.camera", label: model.setup.front ? "Use the back camera" : "Use the front camera", on: true) {
                            model.flip()
                        }
                    }
                }
            }
            .padding(14)
        }
        .frame(height: 268)
        .environment(\.colorScheme, .dark)
        .tourMark("preview")
    }

    private var soundSettings: some View {
        VStack(alignment: .leading, spacing: 10) {
            Toggle(isOn: Binding(get: { model.setup.quiet }, set: { on in model.change { $0.quiet = on } })) {
                Text("Reduce background noise").font(.cl(.body))
            }
            .tint(Cl.tangerine)
            BodyText("Sound plays through \(CallAudio.route). Change it in Control Center; a headset with a mic of its own is heard through it.")
        }
    }
}

/// The room's rules in one sentence, as getting ready says them.
func rulesSentence(_ r: RoomRules) -> String {
    func word(_ rule: Rule, _ thing: String) -> String? {
        switch rule {
        case .on: return "\(thing) on"
        case .off: return "\(thing) off"
        case .any: return nil
        }
    }
    let parts = [word(r.camera, "cameras"), word(r.mic, "mics")].compactMap { $0 }
    return parts.isEmpty ? "" : "This room asks for " + parts.joined(separator: " and ") + "."
}

/**
 The door for a bare room link. Cloche's server lets a guest knock only with an invite's code, so
 the door takes the invite link or the code after its #.
 */
struct PasswordDoorView: View {
    @ObservedObject var model: CallModel
    let roomLink: String
    @State private var code = ""
    @State private var error: String?

    var body: some View {
        HomePage {
            BackLabel("Knock") { model.toStart(roomLink) }
            VStack(alignment: .leading, spacing: 8) {
                Heading("Come in.")
                BodyText("This room has a password. Paste the invite link the host sent, or the code after its #.")
            }
            LabeledField(
                label: "Password",
                text: Binding(get: { code }, set: { code = $0; error = nil }),
                help: "It’s usually in the message with the link. Don’t have it? Ask the person who sent it.",
                placeholder: "The password from your host",
                error: error,
                keyboard: .URL,
                capitalization: .never,
                submit: .go
            ) { if !code.isEmpty { error = model.openDoor(roomLink, code) } }
            Spacer()
            PrimaryPill("Come in", enabled: !code.isEmpty) { error = model.openDoor(roomLink, code) }
        }
    }
}
