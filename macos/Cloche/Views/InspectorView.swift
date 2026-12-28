import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Beside the room: who's here, the chat, who's at the door, and the host's room tools.
struct InspectorView: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        VStack(spacing: 0) {
            Picker("Show", selection: $model.pane) {
                Text("People").tag(Pane.people)
                Text(chatLabel).tag(Pane.chat)
                if model.amModerator {
                    Text(model.knocks.isEmpty ? "Door" : "Door (\(model.knocks.count))").tag(Pane.door)
                    Text("Room").tag(Pane.room)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(12)
            Divider()
            switch model.pane {
            case .people: PeoplePane()
            case .chat: ChatPane()
            case .door: DoorPane()
            case .room: RoomPane()
            }
        }
    }

    private var chatLabel: String {
        let n = model.unread.values.reduce(0, +)
        return n > 0 ? "Chat (\(n))" : "Chat"
    }
}

/// Who's here, with what each person has on.
private struct PeoplePane: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        List(model.people) { person in
            HStack {
                Circle().fill(toneColour(person)).frame(width: 10, height: 10)
                Text(shownName(person)) + Text(person.you ? " (you)" : "").foregroundColor(.secondary)
                if person.host {
                    Text("Host").font(.caption).foregroundStyle(.secondary)
                } else if model.room.cohosts.contains(person.id) {
                    Text("Co-host").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                if person.away { Image(systemName: "speaker.slash").foregroundStyle(.secondary).help("Stepped away from the sound") }
                if person.hand { Image(systemName: "hand.raised.fill").foregroundStyle(Cl.saffron) }
                if model.amModerator && breaksRules(person) {
                    Image(systemName: "exclamationmark.triangle").foregroundStyle(Cl.tangerine).help("Their camera or mic is outside the room's rules")
                }
                Image(systemName: person.mic == false ? "mic.slash" : "mic").foregroundStyle(.secondary)
                Image(systemName: person.camera == false ? "video.slash" : "video").foregroundStyle(.secondary)
            }
            .contextMenu { PersonActions(person: person) }
        }
        .listStyle(.inset)
        .safeAreaInset(edge: .bottom) {
            if model.amModerator && model.people.count > 1 {
                Button("Mute Everyone") { model.muteAll() }
                    .padding(12)
            }
        }
    }

    private func breaksRules(_ p: Person) -> Bool {
        let room = model.room
        if room.isModerator(p.id) { return false }
        func off(_ rule: Rule, _ v: Bool?) -> Bool { (rule == .on && v == false) || (rule == .off && v == true) }
        let speaker = room.speakers.contains(p.id)
        return off(room.rules.camera, p.camera) || (!(room.rules.mic == .off && speaker) && off(room.rules.mic, p.mic))
    }
}

/// The room's chat and each direct conversation, with files offered in place.
private struct ChatPane: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var files: FileShare
    @State private var draft = ""
    @State private var picking = false

    var body: some View {
        VStack(spacing: 0) {
            if model.threads.count > 1 {
                Picker("Conversation", selection: $model.activeThread) {
                    ForEach(model.threads, id: \.self) { thread in
                        let n = model.unread[thread] ?? 0
                        Text(n > 0 ? "\(model.threadName(thread)) (\(n))" : model.threadName(thread)).tag(thread)
                    }
                }
                .labelsHidden()
                .padding(.horizontal, 12)
                .padding(.top, 10)
            }
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(model.chat.filter { $0.thread == model.activeThread }) { line in
                            VStack(alignment: line.mine ? .trailing : .leading, spacing: 3) {
                                Text(line.mine ? "You" : line.fromHost ? "\(line.name) · host" : line.name)
                                    .font(.caption).foregroundStyle(.secondary)
                                if let key = line.card, let card = files.cards[key] {
                                    FileCardView(card: card)
                                } else {
                                    Text(line.body)
                                        .textSelection(.enabled)
                                        .padding(.horizontal, 10)
                                        .padding(.vertical, 6)
                                        .background(line.mine ? AnyShapeStyle(Cl.accent.opacity(0.22)) : AnyShapeStyle(.quaternary),
                                                    in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                                }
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
                    model.readThread()
                }
            }
            Divider()
            HStack(spacing: 8) {
                Button { picking = true } label: { Image(systemName: "paperclip") }
                    .buttonStyle(.borderless)
                    .help(files.canSend ? "Send a file" : "File sharing is off in this room")
                    .disabled(!files.canSend)
                TextField(model.activeThread == roomThread ? "Message everyone" : "Message \(model.threadName(model.activeThread))", text: $draft)
                    .textFieldStyle(.roundedBorder)
                    .disabled(chatOff)
                    .onSubmit {
                        model.say(draft)
                        draft = ""
                    }
            }
            .padding(12)
            if chatOff {
                Text("The host turned off chat for guests.").font(.caption).foregroundStyle(.secondary).padding(.bottom, 8)
            }
        }
        .onAppear { model.readThread() }
        .onChange(of: model.activeThread) { model.readThread() }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { model.offer(urls) }
        }
    }

    private var chatOff: Bool { model.room.guestChatOff && !model.amModerator }
}

/// A file offer in the chat: each file with where it stands, and what can be done with it.
private struct FileCardView: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var files: FileShare
    let card: FileCard

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if card.rows.isEmpty, !card.note.isEmpty {
                Label(card.note, systemImage: "exclamationmark.circle").foregroundStyle(Cl.error)
            }
            ForEach(card.rows) { row in
                VStack(alignment: .leading, spacing: 4) {
                    Label(row.name, systemImage: "doc").lineLimit(1).truncationMode(.middle)
                    Text(fileDetail(row, mine: card.mine)).font(.caption).foregroundStyle(.secondary)
                    if row.stage == .moving, row.size > 0 {
                        ProgressView(value: Double(row.done), total: Double(row.size))
                    }
                    HStack {
                        if row.stage == .held {
                            Button("Save…") { model.save(row.id) }
                            Button("Discard") { files.discard(row.id) }
                        }
                        if row.stage == .waiting || row.stage == .moving || (card.mine && row.stage == .offered) {
                            Button("Cancel") { files.cancel(row.id) }
                        }
                    }
                    .controlSize(.small)
                }
            }
            if card.canAnswer {
                HStack {
                    Button("Accept") { files.accept(card.key) }.buttonStyle(.borderedProminent)
                    Button("Decline") { files.decline(card.key) }
                }
                .controlSize(.small)
                Text("Files are checked as they arrive and never opened by Cloche.")
                    .font(.caption2).foregroundStyle(.secondary)
            }
            if !card.rows.isEmpty, !card.note.isEmpty {
                Text(card.note).font(.caption).foregroundStyle(Cl.error)
            }
        }
        .padding(10)
        .frame(maxWidth: 260, alignment: .leading)
        .background(.quaternary, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

/// Who's knocking, with what the peephole shows of them, and the note on the door.
private struct DoorPane: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.knocks.isEmpty {
                ContentUnavailableView("Nobody's at the door", systemImage: "door.left.hand.closed",
                                       description: Text("When someone knocks, they wait here until you let them in."))
            } else {
                List(model.knocks) { waiting in
                    HStack(alignment: .top, spacing: 10) {
                        Peek(peek: waiting.peek)
                        VStack(alignment: .leading, spacing: 6) {
                            Text(waiting.name ?? "Someone").font(.headline)
                            if waiting.returning {
                                Text("Coming back from the waiting room").font(.caption).foregroundStyle(.secondary)
                            }
                            if case .seen(_, _, let rulesMet, _, _)? = waiting.peek, !rulesMet {
                                Text("Their camera or mic is outside the room's rules").font(.caption).foregroundStyle(Cl.tangerine)
                            }
                            HStack {
                                Button("Let In") { model.answer(waiting, .letIn) }
                                    .buttonStyle(.borderedProminent)
                                Button("Not Now") { model.answer(waiting, .notNow) }
                            }
                            .controlSize(.small)
                            .disabled(waiting.busy)
                            Button("Not today") { model.answer(waiting, .deny) }
                                .buttonStyle(.link)
                                .font(.caption)
                                .disabled(waiting.busy)
                        }
                    }
                    .padding(.vertical, 4)
                }
                .listStyle(.inset)
                if model.knocks.count > 1 {
                    Button("Let Everyone In") { model.letEveryoneIn() }
                        .padding(.horizontal, 12)
                        .padding(.top, 8)
                }
            }
            Divider().padding(.top, 8)
            VStack(alignment: .leading, spacing: 6) {
                Text("Note on the door").font(.headline)
                Text("Everyone waiting sees it.").font(.caption).foregroundStyle(.secondary)
                HStack {
                    TextField("Starting in a few minutes", text: $model.doorNoteDraft)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { model.setDoorNote() }
                    Button("Post") { model.setDoorNote() }
                }
            }
            .padding(12)
        }
    }
}

/// The small picture a knocking guest's camera sends, or why there is none.
private struct Peek: View {
    let peek: Peephole?

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Cl.slate)
            switch peek {
            case let .seen(camera, _, _, previewOff, image?) where camera && !previewOff:
                if let data = Data(base64Encoded: image), let picture = NSImage(data: data) {
                    Image(nsImage: picture).resizable().scaledToFill()
                } else {
                    Image(systemName: "eye.slash").foregroundStyle(.white.opacity(0.7))
                }
            case .unreadable:
                Text("No preview").font(.caption2).foregroundStyle(.white.opacity(0.7))
            default:
                Image(systemName: "person.fill.questionmark").foregroundStyle(.white.opacity(0.7))
            }
        }
        .frame(width: 72, height: 54)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

/// The host's and co-hosts' room tools.
private struct RoomPane: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var files: FileShare

    var body: some View {
        Form {
            Section("Room code") {
                Text(model.roomCode ?? "On its way…")
                    .font(.system(.title2, design: .monospaced))
                    .textSelection(.enabled)
                Text("Everyone here sees the same code. Read it aloud together: if anyone's is different, stop and say so. It changes whenever someone joins or leaves.")
                    .font(.caption).foregroundStyle(.secondary)
                Button("Ask Everyone to Compare") { model.askVerify() }
            }
            Section("Invite") {
                switch model.inviteState {
                case .live(let link)?:
                    Text(link).font(.caption).lineLimit(2).truncationMode(.middle).textSelection(.enabled)
                    HStack {
                        Button("Copy") { model.copyInvite() }
                        Button("New Link") { model.renewInvites() }
                        Button("Stop Invites", role: .destructive) { model.stopInvites() }
                    }
                case .making?:
                    Text("Making a new link…").foregroundStyle(.secondary)
                case .revoked?:
                    Text("Invites are off: no one new can knock.").foregroundStyle(.secondary)
                    Button("Make a New Link") { model.renewInvites() }
                case nil:
                    Text("The invite appears once the room is open.").foregroundStyle(.secondary)
                }
            }
            Section("Who can do what") {
                Toggle("Lock the room", isOn: binding(model.room.locked) { model.lock($0) })
                Picker("Cameras", selection: binding(model.room.rules.camera) { model.setRules(RoomRules(camera: $0, mic: model.room.rules.mic)) }) {
                    Text("Guest's choice").tag(Rule.any)
                    Text("On").tag(Rule.on)
                    Text("Off").tag(Rule.off)
                }
                Picker("Mics", selection: binding(model.room.rules.mic) { model.setRules(RoomRules(camera: model.room.rules.camera, mic: $0)) }) {
                    Text("Guest's choice").tag(Rule.any)
                    Text("On").tag(Rule.on)
                    Text("Off").tag(Rule.off)
                }
                Toggle("Guests can chat", isOn: binding(!model.room.guestChatOff) { model.guestChatOff(!$0) })
                Toggle("Guests can share a screen", isOn: binding(!model.room.guestShareOff) { model.guestShareOff(!$0) })
                if let state = files.room, state.canSet {
                    Toggle("File sharing", isOn: binding(state.on) { model.setFileShare($0) })
                }
                Toggle("Cover everyone's video", isOn: binding(model.room.covered) { model.coverAll($0) })
            }
            if model.notesRoom.paid && model.isHost {
                Section("Meeting notes") {
                    Toggle("Meeting notes for everyone", isOn: binding(model.notesRoom.on) { model.setNotes($0) })
                    Text("Everyone sees that notes are on. Each person's notes are made on their own device when the call ends, and only if they want them.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            Section("Screenshots") {
                Toggle("Ask everyone to keep the room off screenshots", isOn: binding(model.captureAsked) { model.setDeterrence($0) })
                Text("Each device that can keeps its window out of screenshots and recordings. A camera pointed at a screen still can't be stopped.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }

    private func binding<T>(_ value: T, _ set: @escaping (T) -> Void) -> Binding<T> {
        Binding(get: { value }, set: set)
    }
}
