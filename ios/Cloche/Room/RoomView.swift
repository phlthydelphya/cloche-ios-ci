import SwiftUI

/// How this member's screen seats the room. Kept for the visit only.
enum Arrangement: String, CaseIterable, Identifiable {
    case grid, speaker
    var id: String { rawValue }
    var label: String { self == .grid ? "Everyone" : "Who's talking" }
}

/// The room sheet's pages.
enum RoomTab: String, CaseIterable, Identifiable {
    case you, invite, people, chat, room, layout
    var id: String { rawValue }
    var word: String {
        switch self {
        case .you: return "You"
        case .invite: return "Invite"
        case .people: return "Who's here"
        case .chat: return "Chat"
        case .room: return "Room"
        case .layout: return "Layout"
        }
    }
}

/// The host has every tab; a co-host the room's tools but not the invite; a guest their own page, the people and the chat.
func roomTabs(hosting: Bool, coHost: Bool) -> [RoomTab] {
    if hosting { return RoomTab.allCases }
    if coHost { return [.you, .people, .chat, .room] }
    return [.you, .people, .chat]
}

/// What opens over the room: the more grid, one of the room's pages, or the room code.
enum Panel: Identifiable, Equatable {
    case more, page(RoomTab), privacy
    var id: String {
        switch self {
        case .more: return "more"
        case .page(let t): return t.rawValue
        case .privacy: return "privacy"
        }
    }
}

/// The look the sheets follow while the stage stays dark: Settings' look, or the phone's own.
func boardScheme(_ look: Look) -> ColorScheme {
    look.scheme ?? (UIScreen.main.traitCollection.userInterfaceStyle == .dark ? .dark : .light)
}

/**
 In the room, as the phone boards draw it. Two of you: the other person fills the screen and you
 sit in a cookie in the corner. A full table: everyone on their own tile, three to a page. Over
 the faces, the room's name and that it is encrypted, the count, and Flip; under them the dock:
 the mic, the camera, the chat, more, and Step out. A tap on the faces hides and shows them. A
 knock rises from the bottom for the host and co-hosts. Everything else is in More.
 */
struct RoomView: View {
    @ObservedObject var model: CallModel
    let sound: Bool
    let camera: Bool
    @State private var panel: Panel?
    @State private var leaving = false
    @State private var arrangement = Arrangement.grid
    @State private var chrome = true
    @State private var waved: Set<String> = []

    private var me: Person? { model.people.first { $0.you } }
    private var others: [Person] { model.people.filter { !$0.you } }
    private var coHost: Bool { !model.hosting && model.room.host != nil && me.map { model.room.isModerator($0.id) } == true }
    private var moderating: Bool { model.hosting || coHost }
    /// More than the two of you, or a share on show: the room sits on aubergine, not slate.
    private var table: Bool { others.count > 1 || (!model.sharing.isEmpty && model.layout.shareView) }
    private var knocking: Waiting? { moderating && panel == nil ? model.knocks.first { !waved.contains($0.id) } : nil }

    var body: some View {
        ZStack {
            if (model.room.covered && !model.uncovered) || model.selfCovered {
                covered
            } else {
                room
            }
            if let w = knocking { knock(w).transition(.move(edge: .bottom).combined(with: .opacity)) }
        }
        .animation(.spring(response: 0.45, dampingFraction: 0.85), value: knocking?.id)
        .animation(.easeInOut(duration: 0.2), value: chrome)
        .background((table ? Cl.table : Cl.slate).ignoresSafeArea())
        .environment(\.colorScheme, .dark)
        // The room off screenshots and recordings: this member's own choice, or the host's.
        .keptOffCaptures(guarded)
        .ignoresSafeArea()
        .background(FloatSource(floating: model.floating).ignoresSafeArea())
        .background(TranslationHost(captions: model.captions))
        .preferredColorScheme(.dark)
        .sheet(item: $panel) { p in
            Group {
                switch p {
                case .more:
                    MoreSheet(model: model, hosting: model.hosting, coHost: coHost) { panel = $0 }
                        .presentationDetents([.height(620), .large])
                case .page(let tab):
                    RoomSheet(model: model, tab: tab, hosting: model.hosting, coHost: coHost, arrangement: $arrangement) { panel = nil }
                        .presentationDetents(tab == .chat ? [.fraction(0.72), .large] : [.medium, .large])
                case .privacy:
                    PrivacySheet(model: model)
                        .presentationDetents([.medium, .large])
                }
            }
            .presentationDragIndicator(.hidden)
            .boardSheet()
            .environment(\.colorScheme, boardScheme(model.look))
        }
        .onChange(of: model.codeAsk) { ask in if ask == .byHost { panel = .privacy } }
        .onAppear {
            switch Launch.screen?.name {
            case "room-sheet": panel = .page(.people)
            case "room-more": panel = .more
            case "room-chat", "room-files": panel = .page(.chat)
            case "room-layout": panel = .page(.layout)
            default: break
            }
        }
        .confirmationDialog("Leave the room?", isPresented: $leaving, titleVisibility: .visible) {
            Button("Leave, keep it open") { model.leave() }
            Button("End for all", role: .destructive) { model.endForAll() }
            Button("Stay", role: .cancel) {}
        } message: {
            Text("You can leave the room open for everyone else, or end the meeting for all.")
        }
    }

    private func leave() { if model.hosting { leaving = true } else { model.leave() } }

    /// Kept off captures: by this member's choice or the host's. CI's photographs go without.
    private var guarded: Bool { (model.secure || model.captureAsked) && Launch.screen == nil }
    private func open(_ tab: RoomTab) { panel = .page(tab) }

    private var room: some View {
        ZStack {
            if sound {
                RoomStage(model: model, chrome: $chrome) { id in
                    model.startDirect(id)
                    open(.chat)
                }
            }
            VStack(spacing: 10) {
                if chrome { topBar.transition(.move(edge: .top).combined(with: .opacity)) }
                if model.notesMark { NotesMark() }
                notes
                Spacer(minLength: 0)
                FilmBar(films: model.films)
                CaptionsStrip(captions: model.captions)
                reactions
                if model.hosting, others.isEmpty, chrome { emptyInvite }
                if chrome { dock.transition(.move(edge: .bottom).combined(with: .opacity)) }
            }
            .padding(.horizontal, 14)
            .padding(.bottom, 6)
        }
        .foregroundStyle(Cl.whippedCream)
    }

    // MARK: Over the faces

    private var topBar: some View {
        ZStack {
            VStack(spacing: 0) {
                Text(model.roomName.isEmpty ? (model.hosting ? "your room" : "the room") : model.roomName)
                    .font(.board(21)).tracking(-0.5).lineLimit(1)
                Button { panel = .privacy } label: {
                    TimelineView(.periodic(from: .now, by: 1)) { tl in
                        HStack(spacing: 5) {
                            Glyph("lock.fill", size: 13, ink: Cl.oat, accent: Cl.tangerine)
                            Text(subline(tl.date)).font(.board(13, .bold)).monospacedDigit().foregroundStyle(Cl.oat)
                        }
                    }
                }
                .accessibilityLabel("Encrypted. Shows the room code to compare")
            }
            .padding(.horizontal, 112)
            HStack(spacing: 8) {
                Spacer()
                Button { open(.people) } label: {
                    HStack(spacing: 6) {
                        Glyph("person.2.fill", size: 22, ink: Cl.whippedCream, accent: Cl.tangerine)
                        Text("\(model.people.count)").font(.board(16))
                    }
                    .padding(.horizontal, 15).frame(minHeight: 48)
                    .background(Capsule().fill(table ? Cl.tableRaised : Cl.slateRaised))
                    .overlay(alignment: .topTrailing) { if moderating, !model.knocks.isEmpty { CountBadge(count: model.knocks.count).offset(x: 4, y: -4) } }
                }
                .buttonStyle(SquishStyle())
                .accessibilityLabel("Who's here, \(model.people.count)" + (moderating && !model.knocks.isEmpty ? ", \(model.knocks.count) at the door" : ""))
                if model.setup.camera, camera, Camera.canFlip {
                    RoundButton(symbol: "arrow.triangle.2.circlepath.camera", label: "Flip camera", fill: table ? Cl.tableRaised : Cl.slateRaised, ink: Cl.whippedCream, accent: Cl.tangerine) { model.flip() }
                }
            }
        }
        .frame(minHeight: 50)
        .padding(.top, 2)
    }

    private func subline(_ now: Date) -> String {
        var parts = ["encrypted"]
        if model.room.locked { parts.append("locked") }
        if let since = model.roomSince { parts.append(elapsed(from: since, to: now)) }
        return parts.joined(separator: " · ")
    }

    private func elapsed(from start: Date, to now: Date) -> String {
        let s = max(0, Int(now.timeIntervalSince(start)))
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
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
        if me?.hand == true { lines.append("Your hand is up.") }
        if me?.away == true {
            lines.append("You’re taking a sound break: you won’t hear the room, and no one hears you. Turn the mic on, or the break off in More, to return.")
        }
        if let notice = model.notice { lines.append(notice) }
        return lines
    }

    @ViewBuilder private var notes: some View {
        VStack(spacing: 8) {
            if model.lineDown {
                chip("The line dropped. Getting you back to your room…", tint: Cl.tangerine)
            }
            ForEach(noteLines, id: \.self) { chip($0, tint: Cl.whippedCream) }
            ForEach(model.ruleToasts) { t in
                HStack(spacing: 10) {
                    Text(t.text).font(.board(14, .bold))
                    Spacer(minLength: 4)
                    Button("who’s here") { open(.people); model.dismissRuleToast(t.id) }.font(.board(14))
                        .foregroundStyle(Cl.tangerine)
                    Button { model.dismissRuleToast(t.id) } label: { Image(systemName: "xmark").font(.system(size: 13, weight: .bold)) }
                        .accessibilityLabel("Dismiss: \(t.text)")
                }
                .padding(.horizontal, 16).padding(.vertical, 10)
                .background(Capsule().fill(Cl.dock.opacity(0.9)))
            }
        }
    }

    private func chip(_ text: String, tint: Color) -> some View {
        Text(text).font(.board(14, .bold)).foregroundStyle(tint).multilineTextAlignment(.center)
            .padding(.horizontal, 16).padding(.vertical, 8)
            .background(Capsule().fill(Cl.dock.opacity(0.85)))
    }

    private var reactions: some View {
        HStack(spacing: 8) {
            ForEach(model.reactions.suffix(4)) { r in
                Text("\(model.people.first { $0.id == r.from }.map { shownName($0).lowercased() } ?? "guest") \(r.emoji)")
                    .font(.board(15))
                    .padding(.horizontal, 14).padding(.vertical, 7)
                    .background(Capsule().fill(Cl.dock.opacity(0.9)))
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            Spacer(minLength: 0)
        }
        .animation(.spring(response: 0.4, dampingFraction: 0.7), value: model.reactions)
    }

    /// The host alone: the invite, ready to send.
    private var emptyInvite: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("just you so far.").font(.board(18))
                Text("Send the invite to the people you want here.").font(.board(14, .semibold)).foregroundStyle(Cl.oat)
            }
            Spacer()
            if case .live(let link) = model.invite, let url = URL(string: link) {
                ShareLink(item: url, subject: Text("Come in to my Cloche room")) {
                    Text("invite").font(.board(16)).foregroundStyle(Cl.nightChocolate)
                        .padding(.horizontal, 18).frame(minHeight: 48).background(Capsule().fill(Cl.tangerine))
                }
            } else {
                ProgressView().tint(Cl.tangerine)
            }
        }
        .padding(.horizontal, 20).padding(.vertical, 14)
        .background(RoundedRectangle(cornerRadius: 32, style: .continuous).fill(Cl.dock))
    }

    /// The dock: the mic, the camera, the chat and more, and Step out at the end.
    private var dock: some View {
        let locks = ruleLocks(model.room, me?.id)
        let fill = table ? Cl.tableRaised : Cl.slate
        return HStack {
            MicButton(on: model.setup.mic, size: 62) { model.change { $0.mic.toggle() } }
                .disabled(!sound || !(locks.mic == nil || (locks.mic == .on && !model.setup.mic)))
            Spacer(minLength: 4)
            DockButton(symbol: model.setup.camera ? "video.fill" : "video.slash.fill", label: "Camera", fill: fill, on: model.setup.camera) {
                model.change { $0.camera.toggle() }
            }
            .disabled(!camera || !sound || !(locks.camera == nil || (locks.camera == .on && !model.setup.camera)))
            Spacer(minLength: 4)
            DockButton(symbol: "bubble.left.fill", label: "Chat", fill: fill, badge: model.unread.values.reduce(0, +)) { open(.chat) }
            Spacer(minLength: 4)
            DockButton(symbol: "ellipsis", label: "More", fill: fill, badge: moderating ? model.knocks.count : 0) { panel = .more }
            Spacer(minLength: 4)
            Button(action: leave) {
                Glyph("door.left.hand.open", size: 28, ink: Cl.nightChocolate, accent: Cl.whippedCream)
                    .frame(width: 80, height: 58)
                    .background(Capsule().fill(Cl.tangerine))
            }
            .buttonStyle(SquishStyle())
            .accessibilityLabel("Step out")
        }
        .padding(.horizontal, 11)
        .frame(height: 80)
        .background(Capsule().fill(Cl.dock))
        .tourMark("dock")
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Room controls")
    }

    // MARK: Someone knocks

    private func knock(_ w: Waiting) -> some View {
        let name = (w.name ?? guestWord).lowercased()
        let more = model.knocks.count - 1
        var peek: UIImage?
        if case .seen(_, _, _, _, let image?)? = w.peek, let data = Data(base64Encoded: image) { peek = UIImage(data: data) }
        return ZStack(alignment: .bottom) {
            Cl.dock.opacity(0.5).ignoresSafeArea()
                .onTapGesture { waved.insert(w.id) }
                .accessibilityLabel("Later")
                .accessibilityAddTraits(.isButton)
            VStack(spacing: 0) {
                Grabber().padding(.top, 12)
                Doorway(peek: peek, tone: Cl.doorKnob).frame(height: 200).padding(.top, 8)
                Horizon().padding(.horizontal, -24)
                VStack(spacing: 10) {
                    BoardHeading(text: "\(name)’s at ", lit: "the door.", size: 38)
                    Text(w.returning ? "Back from the room. They see nothing until you say so." : "They see nothing until you say so.")
                        .font(.board(16, .semibold)).foregroundStyle(Cl.inkSoft).multilineTextAlignment(.center)
                    BoardPill("let them in", symbol: "door.left.hand.open", enabled: !w.busy) { model.answer(w.id, .letIn) }
                        .padding(.top, 6)
                    BoardPill("we’re not home", kind: .soft, height: 56, enabled: !w.busy) {
                        model.answer(w.id, model.hosting ? .notNow : .deny)
                    }
                    if more > 0 {
                        Button(more == 1 ? "1 more at the door" : "\(more) more at the door") { open(.people) }
                            .font(.board(15)).foregroundStyle(Cl.accent).frame(minHeight: 44)
                    }
                }
                .padding(.top, 22)
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 24)
            .frame(maxWidth: 520)
            .background(SheetGround())
            .environment(\.colorScheme, boardScheme(model.look))
            .accessibilityElement(children: .contain)
            .accessibilityLabel("\(w.name ?? guestWord) is at the door")
        }
    }

    // MARK: Covered

    /// The cover, the room's or this member's own: nothing of the room shows until it is lifted.
    private var covered: some View {
        let roomCovered = model.room.covered && !model.uncovered
        let mod = roomCovered && (model.hosting || (me.map { model.room.isModerator($0.id) } ?? false))
        return VStack(spacing: 16) {
            ClocheMark(ink: Cl.whippedCream, accent: Cl.tangerine, lineWidth: 2.4).frame(width: 72, height: 72).padding(.bottom, 8)
            Text("covered.").font(.board(40)).tracking(-1.6)
            Text((roomCovered ? "The host covered the room. " : "") + "Your mic and camera are off.")
                .font(.board(17, .semibold)).foregroundStyle(Cl.oat).multilineTextAlignment(.center)
            BoardPill(mod ? "lift it for me" : "lift the cover") { model.uncover() }
            if mod { BoardPill("lift it for everyone", kind: .key, height: 56) { model.direct { $0.coverAll(false) } } }
            Button("leave", action: leave).font(.board(17)).foregroundStyle(Cl.tangerine).frame(minHeight: 44)
        }
        .padding(24)
        .frame(maxWidth: 420)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Cl.dock.ignoresSafeArea())
        .foregroundStyle(Cl.whippedCream)
    }
}

/// The sheets' look from iOS 16.4: the page's ground, the boards' rounder corners.
extension View {
    @ViewBuilder func boardSheet() -> some View {
        if #available(iOS 16.4, *) {
            self.presentationCornerRadius(40).presentationBackground(Cl.ground)
        } else {
            self
        }
    }
}

/// A round dock button on slate or the table's aubergine, its symbol in cream and tangerine.
struct DockButton: View {
    let symbol: String
    let label: String
    var fill: Color = Cl.slate
    var on: Bool?
    var badge = 0
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            Glyph(symbol, size: 25, ink: on == false ? Cl.chocolate : Cl.whippedCream, accent: on == false ? Cl.burntTangerine : Cl.tangerine)
                .frame(width: 56, height: 56)
                .background(Circle().fill(on == false ? Cl.whippedCream : fill))
                .overlay(alignment: .topTrailing) { if badge > 0 { CountBadge(count: badge).offset(x: 3, y: -3) } }
        }
        .buttonStyle(SquishStyle())
        .opacity(enabled ? 1 : 0.4)
        .accessibilityLabel(badge > 0 ? "\(label), \(badge) new" : label)
        .accessibilityValue(on.map { $0 ? "On" : "Off" } ?? "")
    }
}

/// A name on a chip: whipped cream over the full picture, the dock's colour on a tile.
struct NameChip: View {
    let text: String
    var light = false
    var body: some View {
        Text(text).font(.board(14)).lineLimit(1)
            .foregroundStyle(light ? Cl.chocolate : Cl.whippedCream)
            .padding(.horizontal, 13).padding(.vertical, 5)
            .background(Capsule().fill(light ? Cl.whippedCream : Cl.dock))
    }
}

/// Page dots, the one you're on drawn long in tangerine.
struct PageDots: View {
    let count: Int
    let at: Int
    var body: some View {
        HStack(spacing: 6) {
            ForEach(0..<count, id: \.self) { i in
                Capsule().fill(i == at ? Cl.tangerine : Cl.oat).frame(width: i == at ? 22 : 6, height: 6)
            }
        }
        .animation(.spring(response: 0.3, dampingFraction: 0.7), value: at)
        .accessibilityElement()
        .accessibilityLabel("Page \(at + 1) of \(count)")
    }
}

/// One person filling the screen: their camera, or their shape on slate with the boards' lines.
struct BigSeat: View {
    @ObservedObject var model: CallModel
    let person: Person

    private var tile: Bool { model.tiles.contains { $0.member == person.id } }

    var body: some View {
        ZStack {
            Cl.slate
            if person.you, model.setup.camera, model.camera.running {
                CameraPreview(camera: model.camera)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
            } else if !person.you, tile, person.camera != false, let door = model.door {
                RemoteVideo(member: person.id, door: door)
            } else {
                Circle().fill(Cl.slateRaised).frame(width: 328, height: 328).offset(x: -17, y: -92)
                Initial(id: person.id, name: shownName(person), size: 160, tone: person.tone ?? (person.you ? model.seatTone : nil))
                    .offset(y: -92)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(seatLabel(model, person))
    }
}

/// Your own seat as a cookie in the corner, on your seat tone.
struct SelfCookie: View {
    @ObservedObject var model: CallModel
    let me: Person
    let size: CGFloat

    var body: some View {
        ZStack {
            Wavy.cookie.fill(model.seatTone?.colour ?? Cl.honey)
            if model.setup.camera, model.camera.running {
                CameraPreview(camera: model.camera)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
                    .clipShape(Wavy.cookie)
            } else {
                Text(initials(shownName(me))).font(.board(size * 0.3)).foregroundStyle(Cl.wine)
            }
        }
        .frame(width: size, height: size)
        .overlay(alignment: .bottomLeading) {
            if model.setup.mic == false {
                Glyph("mic.slash.fill", size: 14, ink: Cl.chocolate, accent: Cl.burntTangerine)
                    .frame(width: 26, height: 26).background(Circle().fill(Cl.whippedCream))
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("You" + (model.setup.mic ? "" : ", mic resting") + (model.setup.camera ? "" : ", camera resting"))
    }
}

/// A person's tile: their camera, or their shape; their name and state on a chip; a tangerine
/// ring while they talk; a pin mark; and a menu: Pin, Spotlight for the host, Message, and Hide on
/// my screen.
struct TableTile: View {
    @ObservedObject var model: CallModel
    let seat: Seat
    var small = false
    let onChat: () -> Void

    private var person: Person? { model.people.first { $0.id == seat.id } }
    private var talking: Bool { model.speakers.active == seat.id }
    private var tile: Bool { model.tiles.contains { $0.member == seat.id } }
    private var pinned: Bool { model.layout.pins.contains(seat.id) }
    private var hidden: Bool { model.layout.hidden.contains(seat.id) }
    private var radius: CGFloat { small ? 18 : 28 }

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            RoundedRectangle(cornerRadius: radius, style: .continuous).fill(seat.video && !hidden ? Cl.slate : Cl.tableRaised)
            if hidden {
                Text("Hidden on your screen").font(.board(13, .bold)).foregroundStyle(Cl.oat)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if seat.you, model.setup.camera, model.camera.running {
                CameraPreview(camera: model.camera)
                    .scaleEffect(x: model.setup.front ? -1 : 1, y: 1)
            } else if !seat.you, tile, person?.camera != false, let door = model.door {
                RemoteVideo(member: seat.id, door: door)
            } else {
                Initial(id: seat.id, name: person.map(shownName) ?? seat.name, size: small ? 44 : 96, tone: seat.you ? model.seatTone : seat.tone)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            HStack(spacing: 6) {
                NameChip(text: chip)
                if person?.hand == true, !small {
                    Glyph("hand.raised.fill", size: 16, ink: Cl.chocolate, accent: Cl.wine)
                        .frame(width: 30, height: 30).background(Circle().fill(Cl.limoncello))
                }
            }
            .padding(small ? 6 : 12)
        }
        .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).inset(by: -3).stroke(talking ? Cl.tangerine : .clear, lineWidth: small ? 3 : 4))
        .overlay(alignment: .topTrailing) {
            Menu {
                Button { model.pin(seat.id) } label: { Label(pinned ? "Unpin" : "Pin", systemImage: pinned ? "pin.slash" : "pin") }
                    .disabled(!pinned && model.layout.pins.count >= Layout.multiPinMax)
                if model.hosting, person != nil {
                    let lit = model.room.spotlight.contains(seat.id)
                    Button { model.direct { $0.spotlight(seat.id, on: !lit) } } label: { Label(lit ? "Remove spotlight" : "Spotlight", systemImage: "star") }
                }
                if !seat.you, person != nil {
                    Button(action: onChat) { Label("Message \(seat.name)", systemImage: "bubble.left") }
                }
                Button { model.toggleHidden(seat.id) } label: { Label(hidden ? "Show on my screen" : "Hide on my screen", systemImage: hidden ? "eye" : "eye.slash") }
            } label: {
                Glyph(pinned ? "pin.fill" : "ellipsis", size: small ? 14 : 18, ink: Cl.whippedCream, accent: Cl.tangerine)
                    .frame(width: small ? 28 : 36, height: small ? 28 : 36)
                    .background(Circle().fill(Cl.dock.opacity(0.7)))
                    .padding(small ? 4 : 10)
            }
            .accessibilityLabel("Options for \(seat.name)")
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(person.map { seatLabel(model, $0) } ?? seat.name)
    }

    private var chip: String {
        var t = seat.you ? "you" : seat.name.lowercased()
        if small { return t }
        if talking { t += " · talking" } else if !seat.video { t += " · camera off" }
        if person?.mic == false { t += " · mic resting" }
        return t
    }
}

/// A member's shared screen, fitted whole: a share keeps its own shape.
struct ShareTile: View {
    @ObservedObject var model: CallModel
    let owner: String

    var body: some View {
        let name = shareName(model, owner)
        ZStack(alignment: .bottomLeading) {
            RoundedRectangle(cornerRadius: 20, style: .continuous).fill(Cl.dock)
            if model.tiles.contains(where: { $0.member == owner + shareSuffix }), let door = model.door {
                RemoteVideo(member: owner + shareSuffix, door: door, fit: true)
            } else {
                Text("Waiting for \(name)").font(.board(14, .bold)).foregroundStyle(Cl.oat)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            NameChip(text: name.lowercased()).padding(8)
        }
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(name)
    }
}

/// What VoiceOver says for a seat.
@MainActor func seatLabel(_ model: CallModel, _ person: Person) -> String {
    var parts = [person.you ? "You" : shownName(person)]
    if person.host { parts.append("host") }
    if person.hand { parts.append("hand raised") }
    if let r = resting(person) { parts.append(r) }
    if model.speakers.active == person.id { parts.append("talking") }
    return parts.joined(separator: ", ")
}

/// A member's camera, drawn from the engine's latest frame.
struct RemoteVideo: View {
    let member: String
    let door: Door
    /// Whole, with bars where the shape differs (a share); else filling the place (a camera).
    var fit = false
    @StateObject private var picture: TilePicture

    init(member: String, door: Door, fit: Bool = false) {
        self.member = member
        self.door = door
        self.fit = fit
        _picture = StateObject(wrappedValue: TilePicture(member: member))
    }

    var body: some View {
        GeometryReader { g in
            if let image = picture.image {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .aspectRatio(contentMode: fit ? .fit : .fill)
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

/// The last few captions over the stage, while captions are on, or why they couldn't start.
struct CaptionsStrip: View {
    @ObservedObject var captions: Captions

    var body: some View {
        if let problem = captions.problem {
            Text(problem).font(.board(14, .semibold)).multilineTextAlignment(.leading)
                .padding(.horizontal, 14).padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.dock.opacity(0.88)))
        } else if captions.on {
            VStack(alignment: .leading, spacing: 4) {
                if captions.lines.isEmpty {
                    Text("Captions are on. Words show here as people talk.").font(.board(14, .semibold)).foregroundStyle(Cl.oat)
                }
                ForEach(captions.lines.suffix(3)) { line in
                    (Text(line.who).foregroundColor(Cl.honey) + Text("  ")
                        + (line.translated.map { Text($0).foregroundColor(Cl.tangerine) } ?? Text(line.text)))
                        .font(.board(15, .semibold))
                        .lineLimit(2)
                        .opacity(line.done ? 0.85 : 1)
                }
            }
            .padding(.horizontal, 14).padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.dock.opacity(0.88)))
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Captions")
        }
    }
}

/// Shown to everyone while the host has meeting notes on.
struct NotesMark: View {
    var body: some View {
        HStack(spacing: 6) {
            Glyph("note.text", size: 14, ink: Cl.oat, accent: Cl.tangerine)
            Text("meeting notes are on").font(.board(13, .bold)).foregroundStyle(Cl.oat)
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
        .background(Capsule().fill(Cl.dock.opacity(0.8)))
        .accessibilityElement(children: .combine)
    }
}

/// The film playing into the room: its name, pause, the next one and stop.
struct FilmBar: View {
    @ObservedObject var films: Films

    var body: some View {
        if films.playing {
            HStack(spacing: 10) {
                Glyph("film.fill", size: 20, ink: Cl.whippedCream, accent: Cl.tangerine)
                VStack(alignment: .leading, spacing: 1) {
                    Text(films.title ?? "your film").font(.board(15)).lineLimit(1)
                    Text(films.left > 1 ? "playing for the room · \(films.left - 1) more" : "playing for the room").font(.board(12, .semibold)).foregroundStyle(Cl.oat)
                }
                Spacer(minLength: 0)
                Button { films.pause() } label: { Image(systemName: films.paused ? "play.fill" : "pause.fill") }
                    .accessibilityLabel(films.paused ? "Play" : "Pause")
                if films.left > 1 {
                    Button { films.next() } label: { Image(systemName: "forward.end.fill") }.accessibilityLabel("Next film")
                }
                Button { films.stop() } label: { Image(systemName: "stop.fill") }.accessibilityLabel("Stop the film")
            }
            .font(.system(size: 18, weight: .bold))
            .foregroundStyle(Cl.whippedCream)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.dock.opacity(0.9)))
        }
    }
}
