import SwiftUI

/// Getting ready: the camera's picture, the camera and mic, then the knock or the open.
struct ReadyView: View {
    @EnvironmentObject private var model: MacModel
    @Environment(\.rendering) private var rendering
    let link: String
    let host: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 32) {
            ZStack {
                Rectangle().fill(Cl.slate)
                if model.cameraOn && !rendering {
                    CameraPreview(session: model.camera.session)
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
            .frame(maxWidth: 640)

            VStack(alignment: .leading, spacing: 18) {
                Text(host ? "Get ready to host" : "Get ready to knock")
                    .font(.system(size: 30, weight: .semibold, design: .rounded))
                Text(host ? "Your room opens on \(hostOrigin(link) ?? link)." : roomLine)
                    .foregroundStyle(Cl.inkSoft)
                Form {
                    TextField("Your name", text: $model.name)
                    Toggle("Camera", isOn: $model.cameraOn)
                    Toggle("Microphone", isOn: $model.micOn)
                }
                .formStyle(.grouped)
                .scrollDisabled(true)
                .frame(maxWidth: 360, maxHeight: 190)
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
        }
    }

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
            Button(model.hosting ? "Cancel" : "Stop Knocking") { model.leave() }
                .keyboardShortcut(.cancelAction)
        }
        .padding(40)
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
