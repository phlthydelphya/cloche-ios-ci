import SwiftUI

/// How this member's screen seats the room. Kept for the visit only.
enum Arrangement: String, CaseIterable, Identifiable {
    case grid, speaker
    var id: String { rawValue }
    var label: String { self == .grid ? "Everyone" : "Who's talking" }
}

/// The room sheet's pages.
enum RoomTab: String, CaseIterable, Identifiable {
    case you, invite, people, chat, room
    var id: String { rawValue }
    var word: String {
        switch self {
        case .you: return "You"
        case .invite: return "Invite"
        case .people: return "Who's here"
        case .chat: return "Chat"
        case .room: return "Room"
        }
    }
}

/// The host has every tab; a co-host the room's tools but not the invite; a guest their own page, the people and the chat.
func roomTabs(hosting: Bool, coHost: Bool) -> [RoomTab] {
    if hosting { return RoomTab.allCases }
    if coHost { return [.you, .people, .chat, .room] }
    return [.you, .people, .chat]
}

/**
 In the room: the faces first, filling the screen; a bar over them saying the room is encrypted,
 how long it has been open and how many are here; a knock banner while someone waits; and the
 dock. Everything else lives in the room sheet. The room is always dark: faces read best on it.
 */
struct RoomView: View {
    @ObservedObject var model: CallModel
    let sound: Bool
    let camera: Bool
    @State private var sheet: RoomTab?
    @State private var privacy = false
    @State private var leaving = false
    @State private var arrangement = Arrangement.grid

    private var me: Person? { model.people.first { $0.you } }
    private var coHost: Bool { !model.hosting && model.room.host != nil && me.map { model.room.isModerator($0.id) } == true }
    private var moderating: Bool { model.hosting || coHost }

    var body: some View {
        Group {
            if (model.room.covered && !model.uncovered) || model.selfCovered {
                covered
            } else {
                room
            }
        }
        .background(Cl.avocadoSkin.ignoresSafeArea())
        .environment(\.colorScheme, .dark)
        .preferredColorScheme(.dark)
        .sheet(item: $sheet) { tab in
            RoomSheet(model: model, tab: tab, hosting: model.hosting, coHost: coHost, arrangement: $arrangement)
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
                .environment(\.colorScheme, .dark)
                .preferredColorScheme(.dark)
        }
        .sheet(isPresented: $privacy) {
            PrivacySheet(model: model)
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
                .preferredColorScheme(.dark)
        }
        .onChange(of: model.codeAsk) { ask in if ask == .byHost { privacy = true } }
        .onAppear { if Launch.screen?.name == "room-sheet" { sheet = .people } }
        .confirmationDialog("Leave the room?", isPresented: $leaving, titleVisibility: .visible) {
            Button("Leave, keep it open") { model.leave() }
            Button("End for all", role: .destructive) { model.endForAll() }
            Button("Stay", role: .cancel) {}
        } message: {
            Text("You can leave the room open for everyone else, or end the meeting for all.")
        }
    }

    private func leave() { if model.hosting { leaving = true } else { model.leave() } }

    private var room: some View {
        VStack(spacing: 12) {
            topBar
            if moderating, !model.knocks.isEmpty { knockNotice }
            notes
            ForEach(model.ruleToasts) { t in
                HStack(alignment: .top) {
                    Text(t.text).font(.cl(.subheadline))
                    Spacer()
                    Button("Who’s here") { sheet = .people; model.dismissRuleToast(t.id) }.font(.cl(.subheadline, .bold))
                    Button { model.dismissRuleToast(t.id) } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Dismiss: \(t.text)")
                }
                .padding(12)
                .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.avocadoShade))
            }
            ZStack(alignment: .bottom) {
                if sound {
                    Stage(model: model, arrangement: arrangement) { id in
                        model.startDirect(id)
                        sheet = .chat
                    }
                }
                reactions
            }
            .frame(maxHeight: .infinity)
            if model.hosting, model.people.count <= 1 { emptyInvite }
            dock
        }
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 8)
        .foregroundStyle(Cl.whippedCream)
    }

    private var topBar: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(model.roomName.isEmpty ? (model.hosting ? "Your room" : "The room") : model.roomName)
                    .font(.cl(.title3, .bold)).lineLimit(1)
                TimelineView(.periodic(from: .now, by: 1)) { tl in
                    Text(["\(model.people.count) here", model.roomSince.map { elapsed(from: $0, to: tl.date) }].compactMap { $0 }.joined(separator: " · "))
                        .font(.cl(.subheadline)).monospacedDigit().foregroundStyle(Cl.pistachio)
                }
            }
            Spacer()
            if model.room.locked {
                Button { if model.hosting { model.direct { $0.lock(false) } } } label: {
                    Label("Locked", systemImage: "lock.fill").font(.cl(.caption, .bold))
                        .padding(.horizontal, 12).padding(.vertical, 8)
                        .background(Capsule().fill(Cl.avocadoShade))
                }
                .foregroundStyle(Cl.limoncello)
                .accessibilityHint(model.hosting ? "Unlocks the room" : "")
            }
            if model.room.rules != RoomRules() {
                Button { if model.hosting { sheet = .room } } label: {
                    Image(systemName: "list.bullet.rectangle").font(.system(size: 14, weight: .bold))
                        .padding(10).background(Circle().fill(Cl.avocadoShade))
                }
                .foregroundStyle(Cl.pistachio)
                .accessibilityLabel("Room rules: \(rulesSentence(model.room.rules))")
            }
            EncryptedPill { privacy = true }
        }
        .padding(.horizontal, 8)
        .frame(minHeight: 56)
    }

    private func elapsed(from start: Date, to now: Date) -> String {
        let s = max(0, Int(now.timeIntervalSince(start)))
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
    }

    /// Someone waits at the door: who, and Let in at once, or the door in the sheet.
    private var knockNotice: some View {
        let first = model.knocks[0]
        let more = model.knocks.count - 1
        return HStack(spacing: 12) {
            Initial(id: first.id, name: first.name ?? "?", size: 40)
            VStack(alignment: .leading, spacing: 2) {
                Text("\(first.name ?? guestWord) is at the door").font(.cl(.subheadline, .bold)).foregroundStyle(Cl.chocolate)
                if more > 0 { Text(more == 1 ? "and 1 more" : "and \(more) more").font(.cl(.caption)).foregroundStyle(Cl.chocolate) }
            }
            Spacer()
            Button("Let in") { model.answer(first.id, .letIn) }
                .font(.cl(.subheadline, .heavy)).foregroundStyle(Cl.nightChocolate)
                .padding(.horizontal, 14).frame(minHeight: 40).background(Capsule().fill(Cl.tangerine))
                .disabled(first.busy)
            Button { sheet = .people } label: { Image(systemName: "chevron.right").font(.system(size: 15, weight: .bold)) }
                .foregroundStyle(Cl.chocolate)
                .accessibilityLabel("At the door")
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(Cl.limoncello))
        .accessibilityElement(children: .contain)
    }

    /// The room's few words, only while they matter.
    private var noteLines: [String] {
        let locks = ruleLocks(model.room, me?.id)
        var lines: [String] = []
        if !sound { lines.append("Sound is off: Cloche needs the microphone to join the call.") }
        if sound && !(model.hearing || model.people.count <= 1) { lines.append("Joining the call…") }
        if locks.mic == .off {
            lines.append("The host has mics off in this room.")
        } else if locks.camera == .off {
            lines.append("The host has cameras off in this room.")
        } else if locks.camera == .on && !model.setup.camera {
            lines.append("The host asks for cameras on.")
        } else if locks.mic == .on && !model.setup.mic {
            lines.append("The host asks for mics on.")
        }
        if me?.away == true {
            lines.append("You’re taking a sound break: you won’t hear the room, and no one hears you. Turn the mic on, or turn the break off on your You page, to return.")
        }
        if let notice = model.notice { lines.append(notice) }
        return lines
    }

    @ViewBuilder private var notes: some View {
        let lines = noteLines
        if model.lineDown {
            Text("The line dropped. Getting you back to your room…").font(.cl(.subheadline, .bold)).foregroundStyle(Cl.tangerine)
        }
        if !lines.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(lines, id: \.self) { Text($0).font(.cl(.subheadline)).foregroundStyle(Cl.pistachio) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var reactions: some View {
        HStack(spacing: 8) {
            ForEach(model.reactions.suffix(4)) { r in
                Text("\(model.people.first { $0.id == r.from }.map(shownName) ?? guestWord) \(r.emoji)")
                    .font(.cl(.subheadline, .bold))
                    .padding(.horizontal, 12).padding(.vertical, 6)
                    .background(Capsule().fill(Cl.avocadoShade))
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .padding(.bottom, 8)
        .animation(.spring(response: 0.4, dampingFraction: 0.7), value: model.reactions)
    }

    /// The host alone: the invite, ready to send.
    private var emptyInvite: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("It's just you so far").font(.cl(.headline, .bold))
                Text("Send the invite to the people you want here.").font(.cl(.subheadline)).foregroundStyle(Cl.pistachio)
            }
            Spacer()
            if case .live(let link) = model.invite, let url = URL(string: link) {
                ShareLink(item: url) {
                    Text("Invite").font(.cl(.subheadline, .heavy)).foregroundStyle(Cl.nightChocolate)
                        .padding(.horizontal, 16).frame(minHeight: 44).background(Capsule().fill(Cl.tangerine))
                }
            } else {
                ProgressView().tint(Cl.tangerine)
            }
        }
        .padding(16)
        .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.avocadoShade))
    }

    /// The dock: Mic and Camera raised, Chat, Who's here and a hand, and Step out apart.
    private var dock: some View {
        let locks = ruleLocks(model.room, me?.id)
        let hand = me?.hand == true
        return HStack {
            CallButton(symbol: model.setup.mic ? "mic.fill" : "mic.slash.fill", label: "Mic", on: model.setup.mic) {
                model.change { $0.mic.toggle() }
            }
            .disabled(!sound || !(locks.mic == nil || (locks.mic == .on && !model.setup.mic)))
            if camera {
                Spacer(minLength: 4)
                CallButton(symbol: model.setup.camera ? "video.fill" : "video.slash.fill", label: "Camera", on: model.setup.camera) {
                    model.change { $0.camera.toggle() }
                }
                .disabled(!sound || !(locks.camera == nil || (locks.camera == .on && !model.setup.camera)))
            }
            Spacer(minLength: 4)
            CallButton(symbol: "bubble.left.and.bubble.right.fill", label: "Chat", on: nil, badge: model.unread.values.reduce(0, +)) { sheet = .chat }
            Spacer(minLength: 4)
            CallButton(symbol: "person.2.fill", label: "Who's here", on: nil, badge: moderating ? model.knocks.count : 0) { sheet = .people }
            Spacer(minLength: 4)
            CallButton(symbol: "hand.raised.fill", label: hand ? "Lower your hand" : "Raise a hand", on: nil, lit: hand) { model.raiseHand(!hand) }
                .disabled(me == nil)
            Spacer(minLength: 4)
            StepOutButton(action: leave)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 28, style: .continuous).fill(Cl.avocadoShade))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Room controls")
    }

    /// The cover, the room's or this member's own: nothing of the room shows until it is lifted.
    private var covered: some View {
        let roomCovered = model.room.covered && !model.uncovered
        let self_ = me?.id
        let mod = roomCovered && (model.hosting || (self_.map { model.room.isModerator($0) } ?? false))
        return VStack(spacing: 16) {
            ClocheMark(ink: Cl.whippedCream, lineWidth: 1.6).frame(width: 72, height: 72).padding(.bottom, 8)
            Text("Covered").font(.cl(.largeTitle, .bold))
            Text((roomCovered ? "The host covered the room. " : "") + "Your mic and camera are off.")
                .font(.cl(.title3)).foregroundStyle(Cl.pistachio).multilineTextAlignment(.center)
            PrimaryPill(mod ? "Lift for me" : "Lift the cover") { model.uncover() }
            if mod { OutlinePill("Lift for everyone") { model.direct { $0.coverAll(false) } } }
            OutlinePill("Leave", kind: .danger, action: leave)
        }
        .padding(24)
        .frame(maxWidth: 420)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .foregroundStyle(Cl.whippedCream)
    }
}

/// Encrypted, with the room's code behind it.
struct EncryptedPill: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Label("Encrypted", systemImage: "lock.shield.fill")
                .font(.cl(.caption, .bold))
                .foregroundStyle(Cl.pistachio)
                .padding(.horizontal, 12).padding(.vertical, 8)
                .background(Capsule().fill(Cl.avocadoShade))
        }
        .buttonStyle(PressStyle())
        .accessibilityHint("Shows the room code to compare")
    }
}

/// The room's seats: everyone in a grid, or who's talking large with the rest in a row.
struct Stage: View {
    @ObservedObject var model: CallModel
    let arrangement: Arrangement
    let onChat: (String) -> Void

    private var shown: [Person] {
        let spotlit = model.room.spotlight.compactMap { id in model.people.first { $0.id == id } }
        return spotlit.isEmpty ? model.people : spotlit + model.people.filter { !model.room.spotlight.contains($0.id) }
    }

    var body: some View {
        GeometryReader { g in
            let people = shown
            if arrangement == .speaker, people.count > 1,
               let lead = people.first(where: { $0.id == model.speakers.active || model.room.spotlight.first == $0.id }) ?? people.first(where: { !$0.you }) {
                VStack(spacing: 8) {
                    SeatView(model: model, person: lead, onChat: onChat)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(people.filter { $0.id != lead.id }) { p in
                                SeatView(model: model, person: p, onChat: onChat).frame(width: 120, height: 120)
                            }
                        }
                    }
                    .frame(height: 120)
                }
            } else {
                let columns = people.count <= 2 ? 1 : 2
                let rows = max(1, Int(ceil(Double(people.count) / Double(columns))))
                let h = max(140, (g.size.height - CGFloat(rows - 1) * 8) / CGFloat(rows))
                ScrollView(showsIndicators: false) {
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: columns), spacing: 8) {
                        ForEach(people) { p in
                            SeatView(model: model, person: p, onChat: onChat).frame(height: h)
                        }
                    }
                }
                .scrollDisabled(CGFloat(rows) * (h + 8) <= g.size.height + 8)
            }
        }
    }
}

/// One person's seat: their camera, or their shape and initials on espresso, their name, and
/// what's resting. The one talking has a tangerine ring.
struct SeatView: View {
    @ObservedObject var model: CallModel
    let person: Person
    let onChat: (String) -> Void

    private var talking: Bool { model.speakers.active == person.id }
    private var tile: Bool { model.tiles.contains { $0.member == person.id } }

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.espresso)
            if person.you, model.setup.camera, model.camera.running {
                CameraPreview(session: model.camera.session)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
            } else if !person.you, tile, person.camera != false, let door = model.door {
                RemoteVideo(member: person.id, door: door)
            } else {
                Initial(id: person.id, name: shownName(person), size: 72, tone: person.tone ?? (person.you ? model.seatTone : nil))
            }
            VStack {
                HStack {
                    Spacer()
                    if person.hand {
                        Image(systemName: "hand.raised.fill").font(.system(size: 16, weight: .semibold)).foregroundStyle(Cl.chocolate)
                            .frame(width: 32, height: 32).background(RoundedRectangle(cornerRadius: 12).fill(Cl.limoncello))
                    }
                }
                Spacer()
                HStack(spacing: 6) {
                    if person.mic == false { Image(systemName: "mic.slash.fill").font(.caption2) }
                    Text(person.you ? "You" : shownName(person)).font(.cl(.caption, .bold)).lineLimit(1)
                    if person.host { Text("· Host").font(.cl(.caption)) }
                }
                .foregroundStyle(Cl.whippedCream)
                .padding(.horizontal, 10).padding(.vertical, 4)
                .background(RoundedRectangle(cornerRadius: 12).fill(Cl.avocadoSkin.opacity(0.85)))
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(10)
        }
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous).strokeBorder(talking ? Cl.tangerine : .clear, lineWidth: 3))
        .contextMenu {
            if !person.you { Button { onChat(person.id) } label: { Label("Message \(shownName(person))", systemImage: "bubble.left") } }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(seatLabel)
    }

    private var seatLabel: String {
        var parts = [person.you ? "You" : shownName(person)]
        if person.host { parts.append("host") }
        if person.hand { parts.append("hand raised") }
        if let r = resting(person) { parts.append(r) }
        if talking { parts.append("talking") }
        return parts.joined(separator: ", ")
    }
}

/// A member's camera, drawn from the engine's latest frame.
struct RemoteVideo: View {
    let member: String
    let door: Door
    @StateObject private var picture: TilePicture

    init(member: String, door: Door) {
        self.member = member
        self.door = door
        _picture = StateObject(wrappedValue: TilePicture(member: member))
    }

    var body: some View {
        GeometryReader { g in
            if let image = picture.image {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .scaledToFill()
                    .rotationEffect(.degrees(Double(picture.degrees)))
                    .frame(width: g.size.width, height: g.size.height)
                    .clipped()
            } else {
                ProgressView().tint(Cl.pistachio).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .onAppear { picture.start(door) }
        .onDisappear { picture.stop() }
    }
}
