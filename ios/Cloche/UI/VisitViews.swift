import SwiftUI

/**
 On the way in: finding the room, knocking, then let in. The cloche breathes while the door is
 shut; at the door, the camera as the host sees it through the peephole, and the host's note.
 */
struct WalkingView: View {
    @ObservedObject var model: CallModel
    let step: Step
    let returned: Bool
    @State private var breath = false
    @Environment(\.accessibilityReduceMotion) private var still

    private var knocking: Bool { step == .knocking }

    var body: some View {
        HomePage {
            CapsLabel("At the door").frame(minHeight: 44)
            VStack(alignment: .leading, spacing: 8) {
                Heading(heading)
                BodyText(line)
            }
            .accessibilityElement(children: .combine)
            if knocking {
                atTheDoor
            } else {
                ClocheMark(lineWidth: 1.4)
                    .frame(width: 96, height: 96)
                    .offset(y: breath && !still ? -6 : 0)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 32)
                    .onAppear { withAnimation(.easeInOut(duration: 1.4).repeatForever()) { breath = true } }
            }
            Spacer()
            VStack(spacing: 8) {
                OutlinePill(knocking ? "Step away from the door" : "Cancel", kind: .soft) { model.leave() }
                if knocking { Text("One knock is plenty.").font(.cl(.caption)).foregroundStyle(Cl.inkSoft) }
            }
            .frame(maxWidth: .infinity)
        }
    }

    private var heading: String {
        switch step {
        case .connecting: return returned ? "Back at the door" : "Finding the room"
        case .knocking, .returned: return returned ? "Back at the door" : "You've knocked."
        case .joining, .inRoom: return "Letting you in"
        }
    }

    private var camera: Bool { model.setup.camera && model.camera.running }

    private var line: String {
        if returned { return returnedText }
        if knocking && camera { return "The host can see your camera through the peephole." }
        if knocking { return "The host sees you're here, and only they let you in." }
        return "Just a moment."
    }

    private var countLine: String {
        switch model.doorCount {
        case .justYou?: return "Just you at the door"
        case .few?: return "A few people are waiting"
        case .several?: return "Several people are waiting"
        case .many?: return "Lots of people are waiting"
        case nil: return "You're at the door"
        }
    }

    @ViewBuilder private var atTheDoor: some View {
        ZStack(alignment: .bottomLeading) {
            RoundedRectangle(cornerRadius: 32, style: .continuous).fill(Cl.avocadoShade)
            if camera {
                CameraPreview(camera: model.camera)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
                    .clipShape(RoundedRectangle(cornerRadius: 32, style: .continuous))
            } else {
                Initial(id: "you", name: model.name.isEmpty ? "?" : model.name, size: 104, tone: model.seatTone)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            if !model.name.isEmpty {
                Text(model.name).font(.cl(.caption, .bold)).foregroundStyle(Cl.whippedCream)
                    .padding(.horizontal, 12).padding(.vertical, 6)
                    .background(Capsule().fill(Cl.avocadoSkin))
                    .padding(14)
            }
        }
        .frame(height: 250)
        HStack(alignment: .top, spacing: 14) {
            Image(systemName: "door.left.hand.closed").font(.system(size: 22, weight: .semibold)).foregroundStyle(Cl.chocolate)
                .frame(width: 48, height: 48).background(RoundedRectangle(cornerRadius: 18).fill(Cl.limoncello))
            VStack(alignment: .leading, spacing: 2) {
                Text(countLine).font(.cl(.headline, .bold))
                Text("The host will open the door soon.").font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.surface))
        if let note = model.doorNote {
            VStack(alignment: .leading, spacing: 8) {
                CapsLabel("A note on the door")
                Text(note).font(.cl(.body))
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous).strokeBorder(Cl.hairline))
            .accessibilityElement(children: .combine)
        }
        Toggle(isOn: Binding(get: { !model.previewOff }, set: { model.setPeepholePreview($0) })) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Peephole preview").font(.cl(.body, .bold))
                Text(model.previewOff ? "The host sees only whether your camera and mic are on." : camera ? "The host sees a small, still picture of you." : "Your camera is resting, so the host sees your initials.")
                    .font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft)
            }
        }
        .tint(Cl.tangerine)
        .padding(16)
        .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.surface))
    }
}

/**
 After the room (the boards' Stepped out): the cloche on a cream tile, then what happened. A
 visit that ended well says what went with the room; one that did not says why, with the way back.
 */
struct EndedView: View {
    @ObservedObject var model: CallModel
    let end: End
    let link: String
    let host: Bool
    @Environment(\.openURL) private var openURL

    private var calm: Bool { end == .left || end == .ended }

    var body: some View {
        HomePage {
            Spacer().frame(height: 32)
            ClocheMark().frame(width: 56, height: 56).frame(width: 96, height: 96)
                .background(RoundedRectangle(cornerRadius: 34, style: .continuous).fill(Cl.surface))
            VStack(alignment: .leading, spacing: 10) {
                Heading(calm ? "The room's quiet now." : end == .passRequired ? "You need a beta pass" : host ? "Your room closed" : "You're not in")
                Text(calm ? "Thanks for being here." : end.message).font(.cl(.title3)).foregroundStyle(Cl.inkSoft)
            }
            if calm {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach([
                        "Cloche recorded nothing.",
                        "The chat, the names and the room's name went with the room. None of it stays on this iPhone.",
                        "When everyone steps out, the room is gone.",
                    ], id: \.self) { line in
                        HStack(alignment: .top, spacing: 12) {
                            Image(systemName: "checkmark").font(.system(size: 16, weight: .bold)).foregroundStyle(Cl.accent)
                            Text(line).font(.cl(.body))
                        }
                    }
                }
                .padding(20)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 28, style: .continuous).fill(Cl.surface))
            }
            if model.makingNotes {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Writing the meeting notes on this iPhone…").font(.cl(.body))
                }
            } else if let notes = model.endNotes {
                NotesCard(notes: notes)
            }
            if end == .passRequired { BodyText("Got a pass link from the beta's bot? Paste it into Server in Preferences.") }
            Spacer()
            if end == .passRequired {
                PrimaryPill("Request a pass") { openURL(betaPassRequest) }
            } else if host {
                PrimaryPill("Open your room again") { model.toHostRoom(link) }
            } else if end.canKnockAgain {
                PrimaryPill("Knock again") { model.toGreenRoom(link) }
            }
            Button("Done") {
                model.forgetNotes()
                model.toStart()
            }
                .font(.cl(.headline, .bold))
                .foregroundStyle(Cl.accent)
                .frame(maxWidth: .infinity, minHeight: 52)
        }
    }
}

/// This iPhone failed Cloche's security check.
struct BrokenView: View {
    var body: some View {
        HomePage {
            Heading("Cloche can't start")
            BodyText("This iPhone failed Cloche's security check, so Cloche won't open a room on it.")
        }
    }
}

/// The call's meeting notes, shown once: they go when this screen does.
struct NotesCard: View {
    let notes: MeetingNotes

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Meeting notes").font(.cl(.headline, .bold))
            ForEach(notes.points, id: \.self) { p in
                HStack(alignment: .top, spacing: 10) {
                    Text("•").foregroundStyle(Cl.accent)
                    Text(p).font(.cl(.body))
                }
            }
            if !notes.tasks.isEmpty {
                Text("To do").font(.cl(.subheadline, .bold)).padding(.top, 4)
                ForEach(notes.tasks) { t in
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(t.who): \(t.task)").font(.cl(.body))
                        if t.quoteFound { Text("“\(t.quote)”").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft) }
                    }
                }
            }
            if notes.partial {
                Text("The start of the call isn’t in these notes.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft)
            }
            Text("Made on this iPhone. They go when you leave this screen.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft)
        }
        .textSelection(.enabled)
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 28, style: .continuous).fill(Cl.surface))
    }
}
