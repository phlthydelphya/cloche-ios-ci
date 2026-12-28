import CoreImage.CIFilterBuiltins
import UniformTypeIdentifiers
import SwiftUI
import UIKit

/// What each of the room's pages is called at its top, as the boards would say it.
extension RoomTab {
    var heading: (String, String) {
        switch self {
        case .you: return ("just ", "you.")
        case .invite: return ("bring ", "someone.")
        case .people: return ("who’s ", "here.")
        case .chat: return ("side ", "talk.")
        case .room: return ("house ", "rules.")
        case .layout: return ("your ", "view.")
        }
    }
}

/**
 One of the room's pages in a sheet over the room: its heading, then the page. The stage stays
 live under it.
 */
struct RoomSheet: View {
    @ObservedObject var model: CallModel
    @State var tab: RoomTab
    let hosting: Bool
    let coHost: Bool
    @Binding var arrangement: Arrangement
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            SheetTop(title: tab.heading.0, lit: tab.heading.1,
                     line: tab == .chat ? "Only the people in this room can read these." : nil,
                     onClose: onClose)
                .padding(.bottom, 8)
            Group {
                switch tab {
                case .you: YouPage(model: model, arrangement: $arrangement)
                case .invite: InvitePage(model: model)
                case .people: PeoplePage(model: model, hosting: hosting, coHost: coHost) { id in
                    model.startDirect(id)
                    tab = .chat
                }
                case .chat: ChatPage(model: model, files: model.files)
                case .room: RoomPage(model: model, files: model.files, hosting: hosting)
                case .layout: LayoutPage(model: model)
                }
            }
            .frame(maxHeight: .infinity, alignment: .top)
        }
        .background(Cl.ground.ignoresSafeArea())
        .foregroundStyle(Cl.ink)
        .tint(Cl.tangerine)
        .scrollContentBackground(.hidden)
        .onAppear { model.chatShown(tab == .chat) }
        .onChange(of: tab) { model.chatShown($0 == .chat) }
        .onDisappear { model.chatShown(false) }
    }
}

/**
 More, as the boards draw it: "more stuff." and a grid of coloured tiles, each with its quiet
 drawing. What a tile shows depends on who you are in the room.
 */
struct MoreSheet: View {
    @ObservedObject var model: CallModel
    let hosting: Bool
    let coHost: Bool
    let go: (Panel?) -> Void
    @State private var reacting = false
    @State private var choosingFilms = false

    private struct Tile: Identifiable {
        let label: String
        let symbol: String
        let bg: Color
        let fg: Color
        let accent: Color
        let tone: Color
        let art: TileArt
        let lit: Bool
        var broadcast = false
        let action: () -> Void
        var id: String { label }
    }

    private var me: Person? { model.people.first { $0.you } }

    private var tiles: [Tile] {
        let n = Cl.nightChocolate, w = Cl.whippedCream, c = Cl.chocolate
        let hand = me?.hand == true
        var t: [Tile] = [
            Tile(label: hand ? "lower your hand" : "raise a hand", symbol: "hand.raised.fill", bg: Cl.saffron, fg: n, accent: Cl.wine, tone: Color(hex: 0xE3B863), art: .quarter, lit: hand) {
                model.raiseHand(!hand)
                go(nil)
            },
            Tile(label: "react", symbol: "face.smiling.inverse", bg: Cl.wine, fg: w, accent: Cl.tangerine, tone: Color(hex: 0x94495A), art: .fan, lit: false) {
                reacting = true
            },
            Tile(label: "who’s here", symbol: "person.2.fill", bg: Cl.inkSoft, fg: n, accent: Cl.wine, tone: Color(hex: 0xC8DAB1), art: .half, lit: false) {
                go(.page(.people))
            },
        ]
        if model.sharingScreen {
            t.append(Tile(label: "stop sharing", symbol: "rectangle.on.rectangle.slash", bg: Cl.tangerine, fg: n, accent: w, tone: Color(hex: 0xEE9050), art: .fan, lit: true) {
                model.stopScreen()
                go(nil)
            })
        } else {
            let open = model.canShareScreen && !model.shareTurnedOff
            t.append(Tile(label: "share screen", symbol: "rectangle.on.rectangle", bg: Cl.tangerine, fg: n, accent: w, tone: Color(hex: 0xEE9050), art: .fan, lit: false, broadcast: open) {
                model.shareRefused()
                go(nil)
            })
        }
        if model.films.playing {
            t.append(Tile(label: "stop the film", symbol: "stop.fill", bg: Cl.blueberry, fg: w, accent: Cl.tangerine, tone: Color(hex: 0x5B6A82), art: .hill, lit: true) {
                model.films.stop()
                go(nil)
            })
        } else if !model.sharingScreen {
            t.append(Tile(label: "play a film", symbol: "film.fill", bg: Cl.blueberry, fg: w, accent: Cl.tangerine, tone: Color(hex: 0x5B6A82), art: .hill, lit: false) {
                if model.shareTurnedOff { model.shareRefused(); go(nil) } else { choosingFilms = true }
            })
        }
        t.append(Tile(label: model.captions.on ? "captions off" : "captions", symbol: "captions.bubble.fill", bg: Cl.mintTea, fg: n, accent: Cl.wine, tone: Color(hex: 0xB3D6D0), art: .stripes, lit: model.captions.on) {
            model.captions.toggle()
            go(nil)
        })
        t.append(Tile(label: "effects", symbol: "sparkles", bg: Cl.wine, fg: w, accent: Cl.limoncello, tone: Color(hex: 0x94495A), art: .disc, lit: model.effects.any) {
            go(.page(.you))
        })
        t.append(Tile(label: "layout", symbol: "rectangle.3.group.fill", bg: Cl.honey, fg: c, accent: Cl.burntTangerine, tone: Color(hex: 0xE2C27F), art: .disc, lit: false) {
            go(.page(.layout))
        })
        if hosting {
            t.append(Tile(label: "bring someone", symbol: "person.badge.plus", bg: Cl.avocado, fg: w, accent: Cl.limoncello, tone: Color(hex: 0x5A6B33), art: .stripes, lit: false) {
                go(.page(.invite))
            })
        }
        t.append(Tile(label: "sound", symbol: "speaker.wave.2.fill", bg: Cl.cream, fg: c, accent: Cl.burntTangerine, tone: Color(hex: 0xE1D2BC), art: .quarter, lit: model.away) {
            go(.page(.you))
        })
        t.append(Tile(label: "room code", symbol: "lock.shield.fill", bg: Cl.blueberry, fg: w, accent: Cl.tangerine, tone: Color(hex: 0x5B6A82), art: .hill, lit: false) {
            go(.privacy)
        })
        if hosting {
            let locked = model.room.locked
            t.append(Tile(label: locked ? "unlock the door" : "lock the door", symbol: locked ? "lock.open.fill" : "lock.fill", bg: Color(hex: 0xD9A0A6), fg: n, accent: Cl.wine, tone: Color(hex: 0xE3B7BB), art: .hill, lit: locked) {
                model.direct { $0.lock(!locked) }
                go(nil)
            })
        }
        if hosting || coHost {
            t.append(Tile(label: "house rules", symbol: "list.bullet.rectangle.fill", bg: Cl.terracotta, fg: n, accent: w, tone: Color(hex: 0xEC9459), art: .disc, lit: false) {
                go(.page(.room))
            })
        }
        t.append(Tile(label: "cover my screen", symbol: "eye.slash.fill", bg: Cl.cream, fg: c, accent: Cl.burntTangerine, tone: Color(hex: 0xDFCFB8), art: .stripes, lit: false) {
            model.cover()
            go(nil)
        })
        if !hosting {
            t.append(Tile(label: "just you", symbol: "person.crop.circle.fill", bg: Cl.mintTea, fg: n, accent: Cl.wine, tone: Color(hex: 0xB3D6D0), art: .half, lit: false) {
                go(.page(.you))
            })
        }
        return t
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetTop(title: reacting ? "say it " : "more ", lit: reacting ? "quietly." : "stuff.")
                .padding(.bottom, 16)
            if reacting {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 12), count: 3), spacing: 12) {
                    ForEach(RoomEvent.reactions, id: \.self) { emoji in
                        Button {
                            model.react(emoji)
                            go(nil)
                        } label: {
                            Text(emoji).font(.system(size: 44)).frame(maxWidth: .infinity, minHeight: 104)
                                .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.surface))
                        }
                        .buttonStyle(SquishStyle())
                        .accessibilityLabel("React \(emoji)")
                    }
                }
                .padding(.horizontal, 16)
                BoardPill("back", symbol: "chevron.backward", kind: .soft, height: 48) { reacting = false }
                    .padding(.horizontal, 24).padding(.top, 16)
            } else {
                ScrollView(showsIndicators: false) {
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 12), count: 3), spacing: 12) {
                        ForEach(tiles) { tile in tileView(tile) }
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 24)
                }
            }
            Spacer(minLength: 0)
        }
        .background(Cl.ground.ignoresSafeArea())
        .foregroundStyle(Cl.ink)
        .fileImporter(isPresented: $choosingFilms, allowedContentTypes: [.movie, .audiovisualContent], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result, !urls.isEmpty {
                model.playFilms(urls)
                go(nil)
            }
        }
    }

    private func tileView(_ t: Tile) -> some View {
        Button(action: t.action) {
            ZStack(alignment: .bottomLeading) {
                RoundedRectangle(cornerRadius: 24, style: .continuous).fill(t.bg)
                Canvas { ctx, size in
                    let art = t.art.path(in: CGRect(origin: .zero, size: size))
                    if let f = art.fill { ctx.fill(f, with: .color(t.tone)) }
                    if let st = art.stroke { ctx.stroke(st, with: .color(t.tone), lineWidth: 3.5) }
                }
                .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
                VStack(alignment: .leading) {
                    Glyph(t.symbol, size: 34, ink: t.fg, accent: t.accent)
                    Spacer()
                    Text(t.label).font(.board(15)).foregroundStyle(t.fg).multilineTextAlignment(.leading)
                        .lineLimit(2).minimumScaleFactor(0.8)
                }
                .padding(13)
            }
            .frame(height: 128)
            .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous).strokeBorder(t.lit ? Cl.limoncello : .clear, lineWidth: 4))
        }
        .buttonStyle(SquishStyle())
        .overlay {
            // iOS's own picker takes the tap and asks before the broadcast starts.
            if t.broadcast { BroadcastPicker().opacity(0.02) }
        }
        .accessibilityLabel(t.label)
        .accessibilityAddTraits(t.lit ? .isSelected : [])
    }
}

/// A list's look in the room: grouped rows on avocado shade.
private extension View {
    func roomList() -> some View {
        listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(Cl.ground)
    }

    func roomRow() -> some View { listRowBackground(Cl.surface) }
}

/// Your own page: speak up without talking, your sound, your screen, your seat.
private struct YouPage: View {
    @ObservedObject var model: CallModel
    @Binding var arrangement: Arrangement

    private var me: Person? { model.people.first { $0.you } }

    var body: some View {
        List {
            if let me {
                Section("Speak up without talking") {
                    Toggle(isOn: Binding(get: { me.hand }, set: { model.raiseHand($0) })) {
                        SheetRow(title: "Raise your hand", detail: me.hand ? "Your hand is up." : "The room sees it on your seat.") { EmptyView() }
                    }
                    HStack(spacing: 10) {
                        ForEach(RoomEvent.reactions, id: \.self) { emoji in
                            Button(emoji) { model.react(emoji) }
                                .font(.system(size: 28))
                                .frame(maxWidth: .infinity, minHeight: 52)
                                .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.surfaceRaised))
                                .buttonStyle(PressStyle())
                                .accessibilityLabel("React \(emoji)")
                        }
                    }
                    .padding(.vertical, 4)
                }
                .roomRow()
                Section("Your sound") {
                    Toggle(isOn: Binding(get: { model.away }, set: { $0 ? model.stepOut() : model.comeBack() })) {
                        SheetRow(title: "Take a sound break", detail: model.away ? "You hear nothing from the room. Turn this off to come back." : "Stop hearing the room for a while without leaving.") { EmptyView() }
                    }
                    Toggle(isOn: Binding(get: { model.setup.quiet }, set: { on in model.change { $0.quiet = on } })) {
                        SheetRow(title: "Reduce background noise", detail: "Plays through \(CallAudio.route).") { EmptyView() }
                    }
                }
                .roomRow()
            } else {
                Text("Your own controls show once you're in the room.").foregroundStyle(Cl.inkSoft).roomRow()
            }
            Section("Your screen") {
                if model.setup.camera, Camera.canFlip {
                    Button { model.flip() } label: { Label("Flip camera", systemImage: "arrow.triangle.2.circlepath.camera") }
                }
                Button { model.cover() } label: {
                    SheetRow(title: "Cover my screen", detail: "Your camera and mic rest until you lift the cover.") {
                        Image(systemName: "eye.slash")
                    }
                }
                if model.captureAsked {
                    Toggle(isOn: .constant(true)) {
                        SheetRow(title: "Keep the room off screenshots", detail: "Required by the host for this room.") { EmptyView() }
                    }
                    .disabled(true)
                } else {
                    Toggle(isOn: $model.secure) {
                        SheetRow(title: "Keep the room off screenshots", detail: "Screenshots and screen recordings show the room blank while this is on.") { EmptyView() }
                    }
                }
            }
            .roomRow()
            Section("Your sound") {
                SoundRow()
            }
            .roomRow()
            CaptionsSection(model: model, captions: model.captions)
            Section {
                EffectToggles(model: model)
            } header: {
                Text("Camera effects")
            } footer: {
                Text("Made on this iPhone before your video leaves it. Blur covers everything until it finds you.")
            }
            .roomRow()
            Section("Your seat") {
                Picker("Seat colour", selection: Binding(get: { model.seatTone }, set: { model.seatTone = $0 })) {
                    Text("Picked for you").tag(SeatTone?.none)
                    ForEach(SeatTone.allCases) { t in
                        Label { Text(t.label) } icon: { Circle().fill(t.colour).frame(width: 14, height: 14) }.tag(SeatTone?.some(t))
                    }
                }
                Text("The room sees your new colour the next time you come in.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft)
            }
            .roomRow()
        }
        .roomList()
    }
}

/// The host's invite: the link to send, a code to scan, and a fresh link or none.
private struct InvitePage: View {
    @ObservedObject var model: CallModel
    @State private var copied = false
    @State private var stopping = false

    var body: some View {
        List {
            Section {
                switch model.invite {
                case .making:
                    HStack { ProgressView().tint(Cl.tangerine); Text("Making the invite…") }
                case .revoked:
                    Text("Every invite link was stopped. No one new can knock until you make a fresh one.").foregroundStyle(Cl.inkSoft)
                    Button("Make a fresh link") { model.changeInvites(renew: true) }
                case .live(let link):
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Anyone with this link can knock. You decide who comes in.").foregroundStyle(Cl.inkSoft)
                        if let qr = qrCode(link) {
                            Image(uiImage: qr).interpolation(.none).resizable().scaledToFit()
                                .frame(maxWidth: 200).padding(12)
                                .background(RoundedRectangle(cornerRadius: 20).fill(Cl.whippedCream))
                                .frame(maxWidth: .infinity)
                                .accessibilityLabel("A code that opens the invite")
                        }
                        Text(link).font(.cl(.footnote)).foregroundStyle(Cl.inkSoft).lineLimit(2).textSelection(.enabled)
                        if let url = URL(string: link) {
                            ShareLink(item: url, subject: Text("Come in to my Cloche room")) {
                                Text("Send the invite").frame(maxWidth: .infinity)
                            }
                            .buttonStyle(PillStyle(kind: .primary))
                        }
                        Button(copied ? "Copied" : "Copy the link") {
                            UIPasteboard.general.string = link
                            copied = true
                        }
                        .buttonStyle(PillStyle(kind: .outline, height: 50))
                    }
                    .padding(.vertical, 6)
                }
            }
            .roomRow()
            Section {
                Button("Make a fresh link") { model.changeInvites(renew: true) }
                Button("Stop the link", role: .destructive) { stopping = true }
            } footer: {
                Text("A fresh link stops every one before it, and everyone at the door is turned away.").foregroundStyle(Cl.inkSoft)
            }
            .roomRow()
        }
        .roomList()
        .confirmationDialog("Stop the invite link?", isPresented: $stopping, titleVisibility: .visible) {
            Button("Stop it", role: .destructive) { model.changeInvites(renew: false) }
        } message: {
            Text("No one new can knock until you make a fresh link.")
        }
    }

    private func qrCode(_ text: String) -> UIImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let image = filter.outputImage?.transformed(by: CGAffineTransform(scaleX: 8, y: 8)),
              let cg = CIContext().createCGImage(image, from: image.extent) else { return nil }
        return UIImage(cgImage: cg)
    }
}

/// Who's here: the door first, for the host and co-hosts, then everyone in the room.
private struct PeoplePage: View {
    @ObservedObject var model: CallModel
    let hosting: Bool
    let coHost: Bool
    let onChat: (String) -> Void
    @State private var note = ""

    var body: some View {
        List {
            if hosting || coHost {
                Section(model.knocks.count <= 1 ? "At the door" : "At the door · \(model.knocks.count)") {
                    if model.knocks.isEmpty {
                        Text("No one is at the door.").foregroundStyle(Cl.inkSoft)
                    }
                    ForEach(model.knocks) { w in knock(w) }
                    if model.knocks.count > 1 {
                        Button("Let everyone in") { model.admitAll() }.disabled(model.knocks.allSatisfy(\.busy))
                    }
                }
                .roomRow()
                if hosting {
                    Section {
                        TextField("Running 5 minutes late", text: $note, axis: .vertical)
                        Button("Put it on the door") { model.sendDoorNote(note) }.disabled(note.isEmpty || note == model.doorNote)
                        if model.doorNote != nil { Button("Take the note down", role: .destructive) { model.sendDoorNote(""); note = "" } }
                    } header: {
                        Text("Note on the door")
                    } footer: {
                        Text("People waiting read it while they knock.").foregroundStyle(Cl.inkSoft)
                    }
                    .roomRow()
                }
            }
            Section(model.people.count <= 1 ? "In the room" : "In the room · \(model.people.count)") {
                ForEach(model.people) { p in person(p) }
            }
            .roomRow()
        }
        .roomList()
        .onAppear { note = model.doorNote ?? "" }
    }

    private func knock(_ w: Waiting) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                if case .seen(_, _, _, _, let image?)? = w.peek, let data = Data(base64Encoded: image), let ui = UIImage(data: data) {
                    Image(uiImage: ui).resizable().scaledToFill().frame(width: 56, height: 56)
                        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .accessibilityLabel("Through the peephole")
                } else {
                    Initial(id: w.id, name: w.name ?? "?", size: 48)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(w.name ?? guestWord).font(.cl(.headline, .bold))
                    Text(peepholeLine(w)).font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft)
                }
            }
            Button("Let in") { model.answer(w.id, .letIn) }.buttonStyle(PillStyle(kind: .primary)).disabled(w.busy)
            HStack(spacing: 8) {
                if hosting { Button("Not now") { model.answer(w.id, .notNow) }.buttonStyle(PillStyle(kind: .soft, height: 50)).disabled(w.busy) }
                Button("Not today") { model.answer(w.id, .deny) }.buttonStyle(PillStyle(kind: .danger, height: 50)).disabled(w.busy)
            }
        }
        .padding(.vertical, 6)
        .buttonStyle(.borderless)
    }

    private func peepholeLine(_ w: Waiting) -> String {
        if w.busy { return "The host is answering" }
        if w.returning { return "Back from the room" }
        switch w.peek {
        case .unreadable?: return "No preview"
        case let .seen(camera, mic, rulesMet, previewOff, _)?:
            var parts = [camera ? "camera on" : "camera resting", mic ? "mic on" : "mic resting"]
            if previewOff { parts.append("preview off") }
            if !rulesMet { parts.append("not following the room's rules") }
            return "Through the peephole: " + parts.joined(separator: ", ")
        case nil: return "Waiting to come in"
        }
    }

    private func person(_ p: Person) -> some View {
        HStack(spacing: 12) {
            Initial(id: p.id, name: shownName(p), size: 40, tone: p.tone)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(p.you ? "You · \(shownName(p))" : shownName(p)).font(.cl(.body, .bold))
                    if p.hand { Image(systemName: "hand.raised.fill").foregroundStyle(Cl.limoncello).accessibilityLabel("Hand raised") }
                }
                let detail = details(p)
                if !detail.isEmpty { Text(detail.joined(separator: " · ")).font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft) }
                if (hosting || coHost), breaksRules(model.room, p.id, camera: p.camera, mic: p.mic) {
                    Text("Not following room rules").font(.cl(.subheadline)).foregroundStyle(Cl.tangerine)
                }
            }
            Spacer()
            if !p.you {
                Menu {
                    Button { onChat(p.id) } label: { Label("Message", systemImage: "bubble.left") }
                    if hosting || coHost { tools(p) }
                } label: {
                    Image(systemName: "ellipsis.circle").font(.system(size: 22))
                }
                .accessibilityLabel(hosting ? "Host tools for \(shownName(p))" : "More for \(shownName(p))")
            }
        }
    }

    private func details(_ p: Person) -> [String] {
        var d: [String] = []
        if p.host { d.append("Host") }
        if model.room.cohosts.contains(p.id) { d.append("Co-host") }
        if let r = resting(p) { d.append(r) }
        if p.away { d.append("Away from the sound") }
        return d
    }

    @ViewBuilder private func tools(_ p: Person) -> some View {
        let cohost = model.room.cohosts.contains(p.id)
        let speaking = model.room.speakers.contains(p.id)
        let spotlit = model.room.spotlight.contains(p.id)
        if hosting {
            Button { model.direct { $0.spotlight(p.id, on: !spotlit) } } label: { Label(spotlit ? "Take off the spotlight" : "Spotlight", systemImage: "star") }
            Button { model.direct { $0.cohost(p.id, on: !cohost) } } label: { Label(cohost ? "Remove co-host" : "Make co-host", systemImage: "person.badge.key") }
            if model.room.rules.mic == .off {
                Button { model.direct { $0.letSpeak(p.id, on: !speaking) } } label: { Label(speaking ? "Stop letting speak" : "Let speak", systemImage: "mic") }
            }
        }
        Button { model.direct { $0.mute(p.id) } } label: { Label("Rest their mic", systemImage: "mic.slash") }
        Button { model.direct { $0.sendToWaiting(p.id) } } label: { Label("Back to the door", systemImage: "door.left.hand.closed") }
        Button(role: .destructive) { model.direct { $0.remove(p.id) } } label: { Label("See them out", systemImage: "rectangle.portrait.and.arrow.right") }
    }
}

/// The chat: everyone, or one person, then what was said and the field to say more.
private struct ChatPage: View {
    @ObservedObject var model: CallModel
    @ObservedObject var files: FileShare
    @State private var draft = ""
    @State private var attaching = false
    @FocusState private var typing: Bool

    private var names: [String: String] { Dictionary(model.people.map { ($0.id, shownName($0)) }, uniquingKeysWith: { a, _ in a }) }

    var body: some View {
        VStack(spacing: 0) {
            if !model.threads.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        threadChip(roomThread, "Everyone")
                        ForEach(model.threads, id: \.self) { threadChip($0, names[$0] ?? guestWord) }
                    }
                    .padding(.horizontal, 16)
                }
                .padding(.vertical, 8)
                .accessibilityLabel("Conversations")
            }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        let lines = model.chat.filter { $0.thread == model.activeThread }
                        if lines.isEmpty {
                            Text(model.activeThread == roomThread ? "Say hello. Messages stay in the room, and go with it." : "Only you and \(names[model.activeThread] ?? guestWord) see these.")
                                .font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft).padding(.top, 24).frame(maxWidth: .infinity)
                        }
                        ForEach(lines) { line in
                            Group {
                                if let key = line.card, let card = files.cards[key] {
                                    FileCardView(card: card, files: files)
                                } else {
                                    bubble(line)
                                }
                            }
                            .id(line.key)
                        }
                    }
                    .padding(16)
                }
                .onChange(of: model.chat.count) { _ in
                    if let last = model.chat.last(where: { $0.thread == model.activeThread }) { withAnimation { proxy.scrollTo(last.key, anchor: .bottom) } }
                }
            }
            HStack(spacing: 10) {
                if files.canSend && !chatOff {
                    RoundButton(symbol: "plus", label: "Attach a file", size: 52) { attaching = true }
                }
                TextField("", text: $draft, prompt: Text(model.activeThread == roomThread ? "spill it" : "spill it to \(names[model.activeThread]?.lowercased() ?? "them")").foregroundColor(Cl.inkSoft), axis: .vertical)
                    .font(.board(17, .bold))
                    .lineLimit(1...4)
                    .focused($typing)
                    .padding(.horizontal, 18).padding(.vertical, 13)
                    .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(Cl.ground))
                    .overlay(RoundedRectangle(cornerRadius: 26, style: .continuous).strokeBorder(Cl.inkSoft, lineWidth: 2))
                    .submitLabel(.send)
                    .onSubmit(send)
                    .accessibilityLabel("Message")
                Button(action: send) {
                    Glyph("paperplane.fill", size: 26, ink: Cl.nightChocolate, accent: Cl.whippedCream)
                        .frame(width: 56, height: 56).background(Wavy.cookie.fill(Cl.tangerine))
                }
                .buttonStyle(SquishStyle())
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || chatOff)
                .accessibilityLabel("Send")
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 12)
            if chatOff {
                Text("The host turned off chat for guests.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft).padding(.bottom, 8)
            }
        }
        .fileImporter(isPresented: $attaching, allowedContentTypes: [.item], allowsMultipleSelection: model.room.paid) { result in
            if case .success(let urls) = result, !urls.isEmpty { model.offer(urls) }
        }
        .sheet(isPresented: Binding(get: { files.ready != nil }, set: { if !$0, let r = files.ready { files.saved(r.id, false) } })) {
            if let r = files.ready {
                ShareSheet(items: [r.url]) { done in files.saved(r.id, done) }
            }
        }
    }

    private var chatOff: Bool {
        guard let me = model.people.first(where: { $0.you }) else { return false }
        return model.room.guestChatOff && !model.room.isModerator(me.id)
    }

    private func send() {
        model.say(draft)
        draft = ""
    }

    private func threadChip(_ id: String, _ label: String) -> some View {
        let on = model.activeThread == id
        let unread = model.unread[id] ?? 0
        return Button { model.select(thread: id) } label: {
            HStack(spacing: 6) {
                Text(label).font(.cl(.subheadline, .bold))
                if unread > 0 { CountBadge(count: unread) }
            }
            .foregroundStyle(on ? Cl.nightChocolate : Cl.ink)
            .padding(.horizontal, 14).frame(minHeight: 36)
            .background(Capsule().fill(on ? Cl.tangerine : Cl.surface))
        }
        .buttonStyle(PressStyle())
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func bubble(_ line: ChatLine) -> some View {
        VStack(alignment: line.mine ? .trailing : .leading, spacing: 4) {
            if !line.mine {
                Text((line.name ?? line.claimedName ?? guestWord) + (line.fromHost ? " · Host" : ""))
                    .font(.cl(.caption, .bold)).foregroundStyle(Cl.inkSoft)
            }
            Text(line.body)
                .font(.board(18, .bold))
                .foregroundStyle(line.mine ? Cl.keyInk : Cl.ink)
                .padding(.horizontal, 18).padding(.vertical, 12)
                .background(UnevenRect(tl: 24, tr: 24, br: line.mine ? 8 : 24, bl: line.mine ? 24 : 8).fill(line.mine ? Cl.keyFill : Cl.surface))
                .frame(maxWidth: 300, alignment: line.mine ? .trailing : .leading)
                .textSelection(.enabled)
            if let note = line.note { Text(note).font(.cl(.caption, .semibold)).foregroundStyle(Cl.tangerine) }
        }
        .frame(maxWidth: .infinity, alignment: line.mine ? .trailing : .leading)
        .accessibilityElement(children: .combine)
    }
}

/// The host's and co-hosts' room tools: who gets in, what guests can do, cameras and mics, the pause.
private struct RoomPage: View {
    @ObservedObject var model: CallModel
    @ObservedObject var files: FileShare
    let hosting: Bool
    @State private var ending = false

    var body: some View {
        List {
            if hosting {
                Section("Who gets in") {
                    Toggle(isOn: Binding(get: { model.room.locked }, set: { on in model.direct { $0.lock(on) } })) {
                        SheetRow(title: "Lock the room", detail: "New knocks hear the room is locked.") { EmptyView() }
                    }
                }
                .roomRow()
            }
            Section("What guests can do") {
                Toggle(isOn: Binding(get: { !model.room.guestChatOff }, set: { on in model.direct { $0.guestChatOff(!on) } })) {
                    SheetRow(title: "Chat", detail: "Messages stay in the room.") { EmptyView() }
                }
                Toggle(isOn: Binding(get: { !model.room.guestShareOff }, set: { on in model.direct { $0.guestShareOff(!on) } })) {
                    SheetRow(title: "Share their screen", detail: "One screen at a time.") { EmptyView() }
                }
            }
            .roomRow()
            Section {
                if hosting {
                    Picker("Cameras", selection: Binding(get: { model.room.rules.camera }, set: { r in var rules = model.room.rules; rules.camera = r; model.setRules(rules) })) {
                        ForEach(Rule.allCases, id: \.self) { Text(ruleWord($0)).tag($0) }
                    }
                    Picker("Microphones", selection: Binding(get: { model.room.rules.mic }, set: { r in var rules = model.room.rules; rules.mic = r; model.setRules(rules) })) {
                        ForEach(Rule.allCases, id: \.self) { Text(ruleWord($0)).tag($0) }
                    }
                }
                Button("Mute all") { model.direct { $0.muteAll() } }
                if hosting, !model.room.spotlight.isEmpty {
                    Button("Clear the spotlight") { model.direct { $0.clearSpotlight() } }
                }
            } header: {
                Text("Cameras and mics")
            } footer: {
                Text("Guests’ own apps apply these rules, at the door and in the room. You and your co-hosts aren’t bound by them.").foregroundStyle(Cl.inkSoft)
            }
            .roomRow()
            if hosting {
                Section {
                    Toggle(isOn: Binding(get: { model.notesMark }, set: { model.setNotes($0) })) {
                        SheetRow(title: "Meeting notes", detail: "Everyone sees that notes are on. Each person’s own device can make notes from the captions, kept only in memory and shown once when the call ends.") { EmptyView() }
                    }
                    .disabled(!model.room.paid)
                    if !model.room.paid {
                        HStack(spacing: 8) {
                            TogetherBadge()
                            Text("Open a room with Together to turn this on.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft)
                        }
                    }
                } header: {
                    Text("Notes")
                }
                .roomRow()
            }
            if let fileRoom = files.room {
                Section {
                    Toggle(isOn: Binding(get: { fileRoom.on }, set: { model.setFileShare($0) })) {
                        SheetRow(title: "File sharing", detail: fileWords(fileRoom.block)) { EmptyView() }
                    }
                    .disabled(!fileRoom.canSet)
                } header: {
                    Text("Files")
                }
                .roomRow()
            }
            if hosting {
                Section {
                    Toggle(isOn: Binding(get: { model.room.paid && model.captureAsked }, set: { model.setCaptureDeterrence($0) })) {
                        SheetRow(title: "Screen Capture Deterrence", detail: "For everyone in this room. Cloche on iPhone, Android and Windows keeps the room off screenshots. Web guests see a watermark, and a blur when they click away.") { EmptyView() }
                    }
                    .disabled(!model.room.paid)
                    if !model.room.paid {
                        HStack(spacing: 8) {
                            TogetherBadge()
                            Text("Open a room with Together to turn this on.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft)
                        }
                    }
                } header: {
                    Text("Privacy")
                }
                .roomRow()
            }
            Section("Pause the room") {
                Toggle(isOn: Binding(get: { model.room.covered }, set: { on in model.direct { $0.coverAll(on) } })) {
                    SheetRow(title: "Cover everyone", detail: "Cameras and mics rest until you lift it.") { EmptyView() }
                }
            }
            .roomRow()
            if hosting {
                Section {
                    Button("End for all", role: .destructive) { ending = true }
                } header: {
                    Text("End the meeting")
                } footer: {
                    Text("Everyone leaves, and the invite link stops working.").foregroundStyle(Cl.inkSoft)
                }
                .roomRow()
            }
        }
        .roomList()
        .confirmationDialog("End the meeting for everyone?", isPresented: $ending, titleVisibility: .visible) {
            Button("End for all", role: .destructive) { model.endForAll() }
            Button("Keep it open", role: .cancel) {}
        } message: {
            Text("Everyone leaves the room, and its invite link stops working.")
        }
    }

    private func ruleWord(_ r: Rule) -> String {
        switch r {
        case .on: return "Must be on"
        case .off: return "Must be off"
        case .any: return "Their choice"
        }
    }
}

/// Privacy: what is encrypted, and the room code to read aloud and compare.
struct PrivacySheet: View {
    @ObservedObject var model: CallModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    Glyph("lock.shield.fill", size: 30)
                    Spacer()
                    Button("Done") { model.codeChecked(); dismiss() }.font(.cl(.headline, .bold))
                }
                BoardHeading(text: model.codeAsk == .byHost ? "compare the " : "nobody’s ", lit: model.codeAsk == .byHost ? "room code." : "listening.", size: 38, alignment: .leading)
                BodyText("Everything is encrypted on this iPhone before it leaves. Cloche's server passes it on without being able to open it.")
                VStack(alignment: .leading, spacing: 10) {
                    CapsLabel("Room code", color: Cl.inkSoft)
                    if let code = model.roomCode {
                        Text(code).font(.system(.title2, design: .monospaced).weight(.bold)).foregroundStyle(Cl.ink)
                            .textSelection(.enabled)
                            .accessibilityLabel("Room code \(code.map { String($0) }.joined(separator: " "))")
                    } else {
                        Text("The code shows once the room's keys are ready.").foregroundStyle(Cl.inkSoft)
                    }
                    BodyText("Read it aloud to each other. If yours match, it's only you and your people in here.")
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.surface))
                if model.hosting {
                    OutlinePill("Ask everyone to compare") { model.askVerify() }
                }
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(["Cloche records nothing.", "No account, and nothing kept after the room.", "Your camera and mic rest whenever you say."], id: \.self) { line in
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: "checkmark").font(.system(size: 15, weight: .bold)).foregroundStyle(Cl.tangerine)
                            Text(line).font(.cl(.body))
                        }
                    }
                }
            }
            .padding(24)
        }
        .background(Cl.ground.ignoresSafeArea())
        .foregroundStyle(Cl.ink)
    }
}

/// A file offer in the chat: who sends it, each file's line, and what can be done with it.
private struct FileCardView: View {
    let card: FileCard
    @ObservedObject var files: FileShare

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Glyph("doc.fill", size: 20)
                Text(card.mine ? (card.count > 1 ? "You offered \(card.count) files" : "You offered a file")
                     : (card.count > 1 ? "\(card.from) wants to send you \(card.count) files" : "\(card.from) wants to send you a file"))
                    .font(.board(15, .heavy))
            }
            ForEach(card.rows) { row in
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(row.name).font(.board(16, .bold)).lineLimit(2)
                        Text(fileDetail(row, mine: card.mine)).font(.board(13, .semibold)).foregroundStyle(Cl.inkSoft)
                    }
                    Spacer(minLength: 4)
                    switch row.stage {
                    case .held:
                        Button("save") { files.save(row.id) }.font(.board(15)).foregroundStyle(Cl.accent)
                        Button("discard") { files.discard(row.id) }.font(.board(15)).foregroundStyle(Cl.inkSoft)
                    case .waiting, .moving:
                        Button("cancel") { files.cancel(row.id) }.font(.board(15)).foregroundStyle(Cl.inkSoft)
                    case .offered where card.mine:
                        Button("cancel") { files.cancel(row.id) }.font(.board(15)).foregroundStyle(Cl.inkSoft)
                    default:
                        EmptyView()
                    }
                }
                .buttonStyle(.borderless)
                .accessibilityElement(children: .combine)
            }
            if card.canAnswer {
                HStack(spacing: 8) {
                    BoardPill("accept", kind: .go, height: 44) { files.accept(card.key) }
                    BoardPill("decline", kind: .soft, height: 44) { files.decline(card.key) }
                }
                Text("Files stay on this iPhone until you save them, and go with the room.")
                    .font(.board(12, .semibold)).foregroundStyle(Cl.inkSoft)
            }
            if !card.note.isEmpty {
                Text(card.note).font(.board(13, .bold)).foregroundStyle(Cl.error)
            }
        }
        .padding(16)
        .frame(maxWidth: 320, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.surface))
        .frame(maxWidth: .infinity, alignment: card.mine ? .trailing : .leading)
    }
}

/// The system share sheet, for a file to save: `done` hears whether it went somewhere.
struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]
    let done: (Bool) -> Void

    func makeUIViewController(context: Context) -> UIActivityViewController {
        let vc = UIActivityViewController(activityItems: items, applicationActivities: nil)
        vc.completionWithItemsHandler = { _, completed, _, _ in done(completed) }
        return vc
    }

    func updateUIViewController(_ vc: UIActivityViewController, context: Context) {}
}

/// Why file sharing stands as it does, in the room's words.
private func fileWords(_ block: FileBlock?) -> String {
    switch block {
    case nil: return "Everyone here can send files, encrypted, through chat."
    case .fips?: return "This build can’t send files."
    case .oldServer?: return "The room’s server doesn’t carry files yet."
    case .notHeard?: return "Waiting for the room to say whether files are on."
    case .off?: return "The host has file sharing off."
    case .guestChat?: return "Guests’ chat is off, and files go through chat."
    }
}

/// Where the call plays, with the system's speaker picker, and the boards' Test sound.
struct SoundRow: View {
    @State private var playing = false

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Plays through").font(.cl(.body, .bold))
                Text(CallAudio.route).font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft)
            }
            Spacer()
            RoutePicker().frame(width: 44, height: 44).accessibilityLabel("Choose where the call plays")
            Button(playing ? "Playing…" : "Test sound") {
                playing = true
                Chime.play { playing = false }
            }
            .buttonStyle(.borderless)
            .disabled(playing)
        }
    }
}

/// Layout: the view, the share's presentation, the order, and who to leave out (Android's Layout menu).
private struct LayoutPage: View {
    @ObservedObject var model: CallModel

    var body: some View {
        let layout = model.layout
        let inShare = !model.sharing.isEmpty && layout.shareView
        List {
            Section("View") {
                ForEach(StageView.allCases) { v in
                    check(v.text, !inShare && layout.view == v) { model.setView(v) }
                }
                if !model.sharing.isEmpty {
                    check("Screen share", inShare) { model.showShares() }
                }
            }
            .roomRow()
            if inShare {
                Section("Presentation") {
                    ForEach(Presentation.allCases) { p in
                        check(p.text, layout.presentation == p) { model.setPresentation(p) }
                    }
                    Toggle("Swap stage", isOn: Binding(get: { layout.swap }, set: { _ in model.toggleSwap() }))
                }
                .roomRow()
                if model.sharing.count > 1 {
                    Section("Shared screens") {
                        let shown = Layout.screens(model.sharing, choice: layout.shareChoice)
                        ForEach(Array(model.sharing.prefix(2)), id: \.self) { id in
                            check(shareName(model, id), shown == [id]) { model.chooseShare(id) }
                        }
                        check("Both", shown.count > 1) { model.chooseShare(RoomLayout.both) }
                    }
                    .roomRow()
                }
            }
            Section("Gallery order") {
                ForEach(GalleryOrder.allCases) { o in
                    check(o.text, layout.order == o) { model.setOrder(o) }
                }
            }
            .roomRow()
            Section {
                Toggle("Hide self", isOn: Binding(get: { layout.hideSelf }, set: { _ in model.toggleHideSelf() }))
                Toggle("Hide audio-only", isOn: Binding(get: { layout.hideAudioOnly }, set: { _ in model.toggleHideAudioOnly() }))
                if model.floating.possible {
                    Button("Float the room") { model.floating.float() }
                }
            } footer: {
                Text("Pin people or hide them from the menu on their tile. Only your screen changes.").foregroundStyle(Cl.inkSoft)
            }
            .roomRow()
        }
        .roomList()
    }

    private func check(_ title: String, _ on: Bool, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(title).foregroundStyle(Cl.ink)
                Spacer()
                if on { Image(systemName: "checkmark").foregroundStyle(Cl.accent).font(.system(size: 15, weight: .bold)) }
            }
        }
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// A share's name, in the PWA's words.
@MainActor func shareName(_ model: CallModel, _ owner: String) -> String {
    "\(model.people.first { $0.id == owner }.map(shownName) ?? guestWord)’s screen"
}

/// The camera effects as toggles, for the You page and getting ready's menu.
struct EffectToggles: View {
    @ObservedObject var model: CallModel

    private func on(_ key: WritableKeyPath<CameraEffects, Bool>) -> Binding<Bool> {
        Binding(get: { model.effects[keyPath: key] }, set: { model.effects[keyPath: key] = $0 })
    }

    var body: some View {
        Toggle("Blur background", isOn: on(\.blur))
        Toggle("Auto low light", isOn: on(\.lowLight))
        Toggle("Reduce grain", isOn: on(\.grain))
        Toggle("Portrait light", isOn: on(\.light))
        Toggle("Mirror my video", isOn: on(\.mirror))
        Picker("Follow", selection: Binding(get: { model.effects.follow }, set: { model.effects.follow = $0 })) {
            ForEach(Follow.allCases) { f in Text(f.label).tag(f) }
        }
    }
}

/// Captions, their translation, and meeting notes, on the You page.
private struct CaptionsSection: View {
    @ObservedObject var model: CallModel
    @ObservedObject var captions: Captions

    var body: some View {
        Section {
            Toggle("Show captions", isOn: Binding(get: { captions.on }, set: { $0 ? captions.start() : captions.stop() }))
            Picker("Translate into", selection: $captions.translateTo) {
                Text("Don’t translate").tag(String?.none)
                ForEach(captionLanguages, id: \.self) { code in
                    Text(Locale.current.localizedString(forIdentifier: code) ?? code).tag(String?.some(code))
                }
            }
            Toggle(isOn: $model.notesWanted) {
                SheetRow(title: "Meeting notes for me", detail: NoteMaker.available
                    ? (model.notesMark ? "Notes are on in this room. Yours show when the call ends." : "When a host turns notes on, yours show when the call ends.")
                    : NoteMaker.unavailable) { EmptyView() }
            }
            .disabled(!NoteMaker.available)
        } header: {
            Text("Captions")
        } footer: {
            Text("Made on this iPhone. No sound or words leave it, and they go when the call ends.")
        }
        .listRowBackground(Cl.surface)
    }
}

/// The languages captions can be translated into.
let captionLanguages = ["ar", "zh-Hans", "nl", "en", "fr", "de", "hi", "id", "it", "ja", "ko", "pl", "pt", "ru", "es", "th", "tr", "uk", "vi"]
