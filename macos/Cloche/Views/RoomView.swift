import SwiftUI

/// In the room: the stage of seats, the dock under it, and the inspector beside it.
struct RoomView: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var pictures: Pictures
    @Environment(\.rendering) private var rendering
    @State private var reacting = false

    var body: some View {
        VStack(spacing: 0) {
            stage
            dock
        }
        .background(Cl.table)
        .navigationTitle(model.roomName.isEmpty ? "Cloche" : model.roomName)
        .navigationSubtitle(model.roomCode.map { "Room code \($0)" } ?? "")
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                if model.inviteLink != nil {
                    Button { model.copyInvite() } label: {
                        Label("Copy Invite Link", systemImage: "link")
                    }
                    .help("Copy the room's invite link")
                }
                Button { model.show(.people) } label: {
                    Label("Who's Here", systemImage: "person.2")
                }
                .help("Who's here")
                Button { model.show(.chat) } label: {
                    Label("Chat", systemImage: "bubble.left.and.bubble.right")
                }
                .help("Chat")
                if model.amModerator {
                    Button { model.show(.door) } label: {
                        Label("At the Door", systemImage: model.knocks.isEmpty ? "door.left.hand.closed" : "door.left.hand.open")
                    }
                    .help("Who's knocking")
                    .badge(model.knocks.count)
                }
            }
        }
        .inspector(isPresented: $model.showInspector) {
            InspectorView()
                .inspectorColumnWidth(min: 260, ideal: 300, max: 400)
        }
    }

    private var stage: some View {
        GeometryReader { geo in
            let seats = model.people
            let columns = Self.columns(for: seats.count, in: geo.size)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 12), count: columns), spacing: 12) {
                ForEach(seats) { person in
                    SeatView(
                        person: person,
                        frame: pictures.frames[person.id],
                        speaking: model.speaking == person.id,
                        preview: person.you && model.cameraOn && !rendering ? AnyView(CameraPreview(session: model.camera.session)) : nil
                    )
                    .aspectRatio(16 / 10, contentMode: .fit)
                }
            }
            .padding(16)
            .frame(width: geo.size.width, height: geo.size.height)
        }
    }

    private var dock: some View {
        HStack(spacing: 14) {
            DockButton(symbol: model.micOn ? "mic.fill" : "mic.slash.fill", label: model.micOn ? "Mute" : "Unmute", on: model.micOn) { model.toggleMic() }
            DockButton(symbol: model.cameraOn ? "video.fill" : "video.slash.fill", label: model.cameraOn ? "Turn camera off" : "Turn camera on", on: model.cameraOn) { model.toggleCamera() }
            DockButton(symbol: model.handUp ? "hand.raised.fill" : "hand.raised", label: model.handUp ? "Lower your hand" : "Raise a hand", tint: model.handUp ? Cl.saffron.opacity(0.85) : nil) { model.raiseHand() }
            DockButton(symbol: "face.smiling", label: "React") { reacting.toggle() }
                .popover(isPresented: $reacting, arrowEdge: .top) {
                    HStack(spacing: 6) {
                        ForEach(["👍", "❤️", "😂", "👏", "🎉", "😮"], id: \.self) { emoji in
                            Button {
                                model.react(emoji)
                                reacting = false
                            } label: {
                                Text(emoji).font(.system(size: 24)).frame(width: 38, height: 38)
                            }
                            .buttonStyle(.borderless)
                            .accessibilityLabel("React with \(emoji)")
                        }
                    }
                    .padding(8)
                }
            Spacer().frame(width: 18)
            Button(role: .destructive) { model.leave() } label: {
                Label("Step out", systemImage: "rectangle.portrait.and.arrow.right")
                    .font(.system(size: 14, weight: .semibold))
                    .padding(.horizontal, 18)
                    .frame(height: 44)
                    .foregroundStyle(.white)
                    .background(Cl.terracotta, in: Capsule())
            }
            .buttonStyle(.plain)
            .help("Leave the room")
        }
        .padding(.horizontal, 22)
        .padding(.vertical, 10)
        .background(Cl.dock, in: Capsule())
        .padding(.bottom, 18)
    }

    /// Columns for `count` seats so they fill the stage at 16:10.
    nonisolated static func columns(for count: Int, in size: CGSize) -> Int {
        guard count > 1 else { return 1 }
        var best = 1
        var bestArea: CGFloat = 0
        for columns in 1...count {
            let rows = Int((Double(count) / Double(columns)).rounded(.up))
            let width = min(size.width / CGFloat(columns), size.height / CGFloat(rows) * 1.6)
            if width * width > bestArea {
                bestArea = width * width
                best = columns
            }
        }
        return best
    }
}

/// Beside the room: who's here, the chat, and who's at the door.
struct InspectorView: View {
    @EnvironmentObject private var model: MacModel
    @State private var draft = ""

    var body: some View {
        VStack(spacing: 0) {
            Picker("Show", selection: $model.pane) {
                Text("People").tag(Pane.people)
                Text("Chat").tag(Pane.chat)
                if model.amModerator { Text("Door").tag(Pane.door) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(12)
            Divider()
            switch model.pane {
            case .people: people
            case .chat: chat
            case .door: door
            }
        }
    }

    private var people: some View {
        List(model.people) { person in
            HStack {
                Circle().fill(toneColour(person)).frame(width: 10, height: 10)
                Text(person.name ?? "Guest") + Text(person.you ? " (you)" : "").foregroundColor(.secondary)
                if person.host { Text("Host").font(.caption).foregroundStyle(.secondary) }
                Spacer()
                if person.hand { Image(systemName: "hand.raised.fill").foregroundStyle(Cl.saffron) }
                Image(systemName: person.mic == false ? "mic.slash" : "mic").foregroundStyle(.secondary)
                Image(systemName: person.camera == false ? "video.slash" : "video").foregroundStyle(.secondary)
            }
            .contextMenu {
                if model.amModerator && !person.you {
                    Button("Mute \(person.name ?? "Guest")") { model.mute(person) }
                    Button("Ask \(person.name ?? "Guest") to Leave", role: .destructive) { model.remove(person) }
                }
            }
        }
        .listStyle(.inset)
    }

    private var chat: some View {
        VStack(spacing: 0) {
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(model.chat) { line in
                            VStack(alignment: line.mine ? .trailing : .leading, spacing: 3) {
                                Text(line.mine ? "You" : line.name).font(.caption).foregroundStyle(.secondary)
                                Text(line.body)
                                    .textSelection(.enabled)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .background(line.mine ? AnyShapeStyle(Cl.accent.opacity(0.22)) : AnyShapeStyle(.quaternary), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                                if let note = line.note {
                                    Text(note).font(.caption).foregroundStyle(Cl.error)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: line.mine ? .trailing : .leading)
                            .id(line.id)
                        }
                    }
                    .padding(12)
                }
                .onChange(of: model.chat.count) {
                    if let last = model.chat.last { scroll.scrollTo(last.id, anchor: .bottom) }
                }
            }
            Divider()
            TextField("Message the room", text: $draft)
                .textFieldStyle(.roundedBorder)
                .onSubmit {
                    model.say(draft)
                    draft = ""
                }
                .padding(12)
        }
    }

    private var door: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.knocks.isEmpty {
                ContentUnavailableView("Nobody's at the door", systemImage: "door.left.hand.closed",
                                       description: Text("When someone knocks, they wait here until you let them in."))
            } else {
                List(model.knocks) { waiting in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(waiting.name ?? "Someone").font(.headline)
                        if waiting.returning {
                            Text("Coming back from the waiting room").font(.caption).foregroundStyle(.secondary)
                        }
                        HStack {
                            Button("Let In") { model.answer(waiting, .letIn) }
                                .buttonStyle(.borderedProminent)
                            Button("Not Now") { model.answer(waiting, .notNow) }
                        }
                        .disabled(waiting.busy)
                    }
                    .padding(.vertical, 4)
                }
                .listStyle(.inset)
                if model.knocks.count > 1 {
                    Button("Let Everyone In") { model.letEveryoneIn() }
                        .padding(12)
                }
            }
        }
    }
}
