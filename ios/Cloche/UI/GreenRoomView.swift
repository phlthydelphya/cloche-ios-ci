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
 Getting ready, as the phone boards draw it: your camera filling the top, Back and Flip over it,
 the mic and camera under it, and a sheet with "check your face.", your name, the sound and the
 way in. The room's rules, read from its meta, hold Knock until they are met.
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
    @StateObject private var meter = MicMeter()

    private var camera: Bool { !tour && cameraOk && model.setup.camera }
    private var mic: Bool { !tour && micOk && model.setup.mic }
    private var named: Bool { !name.trimmingCharacters(in: .whitespaces).isEmpty }

    var body: some View {
        GeometryReader { g in
            let h = g.size.height + g.safeAreaInsets.top + g.safeAreaInsets.bottom
            ZStack(alignment: .top) {
                preview(height: h * 0.64, top: g.safeAreaInsets.top, lift: h * 0.081)
                    .tourMark("preview")
                sheet.padding(.top, h * 0.583)
            }
            .ignoresSafeArea(.container, edges: .top)
        }
        .background(Cl.ground.ignoresSafeArea())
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

    private func back() { host ? model.toStart() : model.toStart(link) }

    /// The camera's picture on slate, or your shape when it rests, with the controls over it.
    private func preview(height: CGFloat, top: CGFloat, lift: CGFloat) -> some View {
        ZStack {
            Cl.slate
            if camera {
                CameraPreview(camera: model.camera)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
            } else {
                Initial(id: "you", name: name.isEmpty ? "?" : name, size: 150, tone: model.seatTone)
                    .padding(.bottom, lift + 40)
            }
            VStack(spacing: 0) {
                HStack {
                    RoundButton(symbol: "chevron.backward", label: "Back", fill: Cl.slateRaised, ink: Cl.whippedCream, accent: Cl.saffron, action: back)
                    Spacer()
                    Text("only you can see this")
                        .font(.board(13, .heavy)).foregroundStyle(Cl.whippedCream)
                        .padding(.horizontal, 12).padding(.vertical, 6)
                        .background(Capsule().fill(Cl.slateRaised))
                    Spacer()
                    if camera && Camera.canFlip {
                        RoundButton(symbol: "arrow.triangle.2.circlepath.camera", label: model.setup.front ? "Use the back camera" : "Use the front camera",
                                    fill: Cl.slateRaised, ink: Cl.whippedCream, accent: Cl.saffron) { model.flip() }
                    } else {
                        Color.clear.frame(width: 48, height: 48)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, top + 8)
                Spacer()
                HStack(spacing: 14) {
                    if micOk || tour {
                        MicButton(on: model.setup.mic, size: 64) { model.change { $0.mic.toggle() } }
                    }
                    if cameraOk || tour {
                        CreamButton(symbol: model.setup.camera ? "video.fill" : "video.slash.fill", label: "Camera", on: model.setup.camera, size: 60) {
                            model.change { $0.camera.toggle() }
                        }
                    }
                    if mic { MicBars(level: meter.level).padding(.leading, 4) }
                }
                .padding(.bottom, lift)
            }
        }
        .frame(height: height)
        .clipped()
        .environment(\.colorScheme, .dark)
    }

    /// The sheet under the picture.
    private var sheet: some View {
        ScrollView(showsIndicators: false) {
            VStack(spacing: 12) {
                Grabber().padding(.top, 12)
                BoardHeading(text: host ? "check your face." : "come in.", size: 40).padding(.top, 8)
                if !host { line("The room key inside your invite link stays on this iPhone.") }
                permissions
                BoardField(label: "Your name", text: $name, placeholder: host ? "the name you actually like" : "your name, so they know who’s knocking", capitalization: .words)
                if host {
                    BoardField(label: "Name the room", text: Binding(get: { roomName }, set: { roomName = String($0.prefix(Engine.roomNameMax)) }), placeholder: "name the room (optional)")
                }
                HStack(spacing: 10) {
                    soundMenu
                    if cameraOk { effectsMenu }
                }
                if !host { metaLines }
                if host {
                    BoardPill("walk in like you own it", symbol: "door.left.hand.open", enabled: named && !tour) {
                        model.host(link, name: name, mic: micOk, camera: cameraOk, roomName: roomName)
                    }
                    line("Anyone with your link can knock. You decide who comes in.")
                } else {
                    BoardPill("knock", symbol: "hand.wave.fill", enabled: canKnock) { model.knock(link, name: name, mic: micOk, camera: cameraOk) }
                }
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 24)
            .frame(maxWidth: 520)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(SheetGround())
        .foregroundStyle(Cl.ink)
        .tint(Cl.tangerine)
    }

    private func line(_ text: String) -> some View {
        Text(text).font(.board(15, .semibold)).foregroundStyle(Cl.inkSoft).multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity)
    }

    @ViewBuilder private var permissions: some View {
        if !tour && (!cameraOk || !micOk) {
            line("Cloche needs your camera and microphone so the room can see and hear you. It records nothing, and keeps nothing on this iPhone after the call.")
            if asked {
                BoardPill("open settings", symbol: "gearshape.fill", kind: .soft, height: 48) {
                    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                }
            } else {
                BoardPill("allow camera and mic", symbol: "video.fill", kind: .soft, height: 48) {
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
    }

    /// The camera effects, in a menu on the same soft pill. The preview shows them.
    private var effectsMenu: some View {
        Menu {
            EffectToggles(model: model)
        } label: {
            HStack(spacing: 8) {
                Glyph("sparkles", size: 22)
                Text(model.effects.any ? "effects: \(model.effects.count) on" : "effects: off").font(.board(16, .bold)).lineLimit(1)
            }
            .foregroundStyle(Cl.ink)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background(Capsule().fill(Cl.surface))
        }
        .accessibilityLabel("Camera effects")
    }

    /// Sound: where it plays, and the noise filter, in a menu on the boards' soft pill.
    private var soundMenu: some View {
        Menu {
            Toggle("Reduce background noise", isOn: Binding(get: { model.setup.quiet }, set: { on in model.change { $0.quiet = on } }))
            Text("Plays through \(CallAudio.route). Change it in Control Center.")
        } label: {
            HStack(spacing: 8) {
                Glyph("speaker.wave.2.fill", size: 22)
                Text("sound: \(CallAudio.route.lowercased())").font(.board(16, .bold)).lineLimit(1)
            }
            .foregroundStyle(Cl.ink)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background(Capsule().fill(Cl.surface))
        }
        .accessibilityLabel("Sound settings, plays through \(CallAudio.route)")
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
        guard named, case .open = model.meta else { return false }
        return unmet == nil
    }

    @ViewBuilder private var metaLines: some View {
        switch model.meta {
        case nil:
            HStack(spacing: 12) {
                ProgressView().tint(Cl.tangerine)
                Text("Checking the room…").font(.board(15, .semibold)).foregroundStyle(Cl.inkSoft)
            }
        case .missing?, .badLink?:
            line("This room has ended, or the link is old. Ask the host for a new one.")
        case .offline?:
            line("We can’t reach the room. Check your connection and try again.")
            BoardPill("try again", kind: .soft, height: 48) { model.readMeta(link) }
        case .open(let rules)?:
            if let rules, !rulesSentence(rules).isEmpty { line(rulesSentence(rules)) }
            line(unmet ?? "Once is usually enough. The host knows you’ve arrived.")
        }
    }
}

/// The mic as the boards draw it: on, a saffron cookie; resting, a whipped-cream circle.
struct MicButton: View {
    let on: Bool
    var size: CGFloat = 62
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            Glyph(on ? "mic.fill" : "mic.slash.fill", size: size * 0.44, ink: on ? Cl.nightChocolate : Cl.chocolate, accent: on ? Cl.wine : Cl.burntTangerine)
                .frame(width: size, height: size)
                .background(Group {
                    if on { Wavy.cookie.fill(Cl.saffron) } else { Circle().fill(Cl.whippedCream) }
                })
        }
        .buttonStyle(SquishStyle())
        .opacity(enabled ? 1 : 0.4)
        .accessibilityLabel("Mic")
        .accessibilityValue(on ? "On" : "Off")
    }
}

/// A round whipped-cream button with a chocolate symbol, under the camera before the call.
struct CreamButton: View {
    let symbol: String
    let label: String
    var on: Bool?
    var size: CGFloat = 60
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Glyph(symbol, size: size * 0.45, ink: Cl.chocolate, accent: Cl.burntTangerine)
                .frame(width: size, height: size)
                .background(Circle().fill(Cl.whippedCream))
        }
        .buttonStyle(SquishStyle())
        .accessibilityLabel(label)
        .accessibilityValue(on.map { $0 ? "On" : "Off" } ?? "")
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
