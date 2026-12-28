import SwiftUI

/// Getting ready: the camera's picture, the camera and mic, then the knock or the open.
struct ReadyView: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var meter: MicMeter
    @Environment(\.rendering) private var rendering
    let link: String
    let host: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 32) {
            ZStack {
                Rectangle().fill(Cl.slate)
                if model.cameraOn && !rendering {
                    CameraPreview(camera: model.camera)
                } else {
                    VStack(spacing: 10) {
                        Image(systemName: model.cameraOn ? "video" : "video.slash")
                            .font(.system(size: 34))
                        Text(model.cameraOn ? "Your camera" : "Your camera is off")
                    }
                    .foregroundStyle(.white.opacity(0.8))
                }
            }
            .aspectRatio(16 / 10, contentMode: .fit)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(alignment: .bottomLeading) {
                HStack(spacing: 8) {
                    Image(systemName: model.micOn ? "mic.fill" : "mic.slash.fill")
                    Gauge(value: model.micOn ? meter.level : 0) { EmptyView() }
                        .gaugeStyle(.accessoryLinearCapacity)
                        .tint(Cl.pistachio)
                        .frame(width: 120)
                }
                .foregroundStyle(.white)
                .padding(10)
                .background(Cl.dock.opacity(0.75), in: Capsule())
                .padding(12)
                .accessibilityLabel("Microphone level")
            }
            .frame(maxWidth: 640)

            VStack(alignment: .leading, spacing: 18) {
                Text(host ? "Get ready to host" : "Get ready to knock")
                    .font(.system(size: 30, weight: .semibold, design: .rounded))
                Text(host ? "Your room opens on \(hostOrigin(link) ?? link)." : roomLine)
                    .foregroundStyle(Cl.inkSoft)
                Form {
                    TextField("Your name", text: $model.name)
                    Toggle("Camera", isOn: $model.cameraOn)
                    if MacCamera.devices.count > 1 {
                        Picker("Which camera", selection: $model.cameraID) {
                            ForEach(MacCamera.devices, id: \.uniqueID) { Text($0.localizedName).tag($0.uniqueID) }
                        }
                    }
                    Toggle("Microphone", isOn: $model.micOn)
                    if inputs.count > 1 {
                        Picker("Which microphone", selection: $model.micUID) {
                            Text("The Mac's own choice").tag("")
                            ForEach(inputs) { Text($0.name).tag($0.uid) }
                        }
                    }
                    if outputs.count > 1 {
                        Picker("Speakers", selection: $model.speakerUID) {
                            Text("The Mac's own choice").tag("")
                            ForEach(outputs) { Text($0.name).tag($0.uid) }
                        }
                    }
                    if !host {
                        Toggle("Show the host a small picture while you knock", isOn: $model.peekWhileKnocking)
                    }
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .scrollDisabled(true)
                .frame(maxWidth: 380, maxHeight: host ? 280 : 320)
                Text("Only you see this. You can go in with your camera and mic resting.")
                    .font(.callout)
                    .foregroundStyle(Cl.inkSoft)
                if let problem = model.problem {
                    Label(problem, systemImage: "exclamationmark.circle").foregroundStyle(Cl.error)
                }
                HStack {
                    Button("Back") { model.back() }
                        .keyboardShortcut(.cancelAction)
                    Button(host ? "Open the Room" : "Knock") { model.enter(link: link, host: host) }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                }
                .controlSize(.large)
            }
            .frame(maxWidth: 380, alignment: .leading)
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            guard !rendering else { return }
            _ = await MacCamera.askAccess()
            model.camera.start()
            meter.start(device: model.chosenMic?.id)
        }
    }

    private var inputs: [AudioDevice] { rendering ? [] : AudioDevices.inputs() }
    private var outputs: [AudioDevice] { rendering ? [] : AudioDevices.outputs() }

    private var roomLine: String {
        let name = Engine.roomName(link)
        return name.isEmpty ? "The host sees your name and lets you in." : "You're knocking on \(name). The host sees your name and lets you in."
    }
}

/// On the way in: connecting, knocking, getting the keys.
struct WalkingView: View {
    @EnvironmentObject private var model: MacModel
    let step: Step

    var body: some View {
        VStack(spacing: 22) {
            ClocheMark(size: 72)
            ProgressView()
                .controlSize(.large)
            Text(stepText(step, hosting: model.hosting))
                .font(.title3)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 460)
            if step == .knocking, let count = model.doorCount {
                Text(countLine(count)).foregroundStyle(Cl.inkSoft)
            }
            if step == .knocking, let note = model.hostNote {
                Panel {
                    Label("A note from the host", systemImage: "note.text").font(.headline)
                    Text(note)
                }
                .frame(maxWidth: 420)
            }
            Button(model.hosting ? "Cancel" : "Stop Knocking") { model.leave() }
                .keyboardShortcut(.cancelAction)
        }
        .padding(40)
    }
}

private func countLine(_ c: DoorCount) -> String {
    switch c {
    case .justYou: return "You're the only one waiting."
    case .few: return "A few people are waiting."
    case .several: return "Several people are waiting."
    case .many: return "Lots of people are waiting."
    }
}

/// After the room: why it ended, and the way back.
struct EndedView: View {
    @EnvironmentObject private var model: MacModel
    let end: End

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: end == .left ? "hand.wave" : "door.left.hand.closed")
                .font(.system(size: 44))
                .foregroundStyle(Cl.accent)
            Text(end == .left ? "Thanks for being here." : end.message)
                .font(.system(size: 26, weight: .semibold, design: .rounded))
                .multilineTextAlignment(.center)
                .frame(maxWidth: 520)
            if end == .left {
                Text(end.message).foregroundStyle(Cl.inkSoft)
            }
            if model.makingNotes {
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small)
                    Text("Writing the meeting notes on this Mac…")
                }
            } else if let notes = model.endNotes {
                NotesCard(notes: notes)
            }
            HStack {
                if end.canKnockAgain && !model.hosting && end != .left {
                    Button("Knock Again") { model.knockAgain() }
                }
                Button("Back to Home") { model.back() }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
            }
            .controlSize(.large)
        }
        .padding(40)
    }
}

private struct RenderingKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// True while CI draws a screen into a picture: no camera, no permission prompts.
    var rendering: Bool {
        get { self[RenderingKey.self] }
        set { self[RenderingKey.self] = newValue }
    }
}

/// The call's meeting notes, shown once: they go when this screen does.
struct NotesCard: View {
    let notes: MeetingNotes

    var body: some View {
        Panel {
            Text("Meeting notes").font(.headline)
            ForEach(notes.points, id: \.self) { p in
                HStack(alignment: .top, spacing: 8) {
                    Text("•").foregroundStyle(Cl.accent)
                    Text(p)
                }
            }
            if !notes.tasks.isEmpty {
                Text("To do").font(.subheadline.weight(.semibold)).padding(.top, 4)
                ForEach(notes.tasks) { t in
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(t.who): \(t.task)")
                        if t.quoteFound { Text("“\(t.quote)”").font(.footnote).foregroundStyle(Cl.inkSoft) }
                    }
                }
            }
            if notes.partial {
                Text("The start of the call isn't in these notes.").font(.footnote).foregroundStyle(Cl.inkSoft)
            }
            Text("Made on this Mac. They go when you leave this screen.").font(.footnote).foregroundStyle(Cl.inkSoft)
        }
        .textSelection(.enabled)
        .frame(maxWidth: 560)
    }
}
