import SwiftUI
import UniformTypeIdentifiers

/// In the room: the stage, the dock under it, the inspector beside it, and the toolbar.
struct RoomView: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var pictures: Pictures
    @EnvironmentObject private var captions: Captions
    @State private var reacting = false
    @State private var effecting = false
    @State private var picking = false
    @State private var pickingFilms = false
    @State private var endingForAll = false

    var body: some View {
        VStack(spacing: 0) {
            if model.lineDown {
                Label("Reconnecting…", systemImage: "wifi.exclamationmark")
                    .font(.callout.weight(.medium))
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity)
                    .padding(6)
                    .background(Cl.paprika)
            }
            ZStack(alignment: .bottom) {
                RoomStage(seats: seats, screens: screens)
                VStack(spacing: 8) {
                    FilmBar(films: model.films)
                    if let toast = model.toast {
                        Text(toast)
                            .font(.callout.weight(.medium))
                            .foregroundStyle(.white)
                            .padding(.horizontal, 14)
                            .padding(.vertical, 7)
                            .background(Cl.dock.opacity(0.9), in: Capsule())
                            .transition(.opacity)
                    }
                    if captions.on { CaptionsStrip() }
                }
                .padding(.bottom, 12)
            }
            dock
        }
        .background(Cl.table)
        .background { TranslationHost(captions: captions) }
        .animation(.easeOut(duration: 0.2), value: model.toast)
        .navigationTitle(model.roomName.isEmpty ? "Cloche" : model.roomName)
        .navigationSubtitle(model.roomCode.map { "Encrypted · room code \($0)" } ?? "Encrypted")
        .toolbar { toolbar }
        .inspector(isPresented: $model.showInspector) {
            InspectorView()
                .inspectorColumnWidth(min: 280, ideal: 320, max: 420)
        }
        .dropDestination(for: URL.self) { urls, _ in
            guard model.files.canSend else { return false }
            model.offer(urls)
            model.pane = .chat
            model.showInspector = true
            return true
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { model.offer(urls) }
        }
        .background {
            Color.clear.fileImporter(isPresented: $pickingFilms, allowedContentTypes: [.movie, .audiovisualContent], allowsMultipleSelection: true) { result in
                if case .success(let urls) = result { model.playFilms(urls) }
            }
        }
        .alert("Compare the room code", isPresented: $model.verifyAsked) {
            Button("OK") {}
        } message: {
            Text("Everyone here sees the same code. Read it aloud together: \(model.roomCode ?? "it's on its way"). If anyone's is different, stop and say so.")
        }
        .confirmationDialog("End the room for everyone?", isPresented: $endingForAll) {
            Button("End for Everyone", role: .destructive) { model.endForAll() }
        } message: {
            Text("Everyone leaves, and the room and its chat are gone.")
        }
        .onReceive(model.files.$ready) { ready in
            if ready != nil { model.saveReady() }
        }
    }

    // MARK: The stage

    private var seats: [Seat] {
        let all = Layout.seats(model.people, tiles: pictures.tiles, cameraOn: model.cameraOn)
            .filter { !model.layout.hidden.contains($0.id) }
        let shown = Layout.shown(all, hideSelf: model.layout.hideSelf, hideAudioOnly: model.layout.hideAudioOnly)
        let featured = Layout.featured(spotlight: model.room.spotlight, pins: model.layout.pins, ids: shown.map(\.id))
        return Layout.ordered(shown, pins: featured, active: model.speaking, order: model.layout.order)
    }

    private var screens: [String] {
        model.layout.shareView ? Layout.screens(model.sharing, choice: model.layout.shareChoice) : []
    }

    // MARK: The dock

    private var dock: some View {
        HStack(spacing: 12) {
            DockButton(symbol: model.micOn ? "mic.fill" : "mic.slash.fill", label: model.micOn ? "Mute" : "Unmute", on: model.micOn) { model.toggleMic() }
                .overlay(alignment: .bottom) {
                    if model.micOn {
                        Capsule().fill(Cl.pistachio).frame(width: max(4, 26 * pictures.myLevel), height: 3).offset(y: -6)
                    }
                }
            DockButton(symbol: model.cameraOn ? "video.fill" : "video.slash.fill", label: model.cameraOn ? "Turn camera off" : "Turn camera on", on: model.cameraOn) { model.toggleCamera() }
            DockButton(symbol: "camera.filters", label: "Camera effects", tint: model.effects.any ? Cl.tangerine.opacity(0.8) : nil) { effecting.toggle() }
                .popover(isPresented: $effecting, arrowEdge: .top) { EffectsPanel().padding(16).frame(width: 280) }
            DockButton(symbol: model.sharingScreen ? "rectangle.on.rectangle.slash" : "rectangle.on.rectangle", label: model.sharingScreen ? "Stop sharing" : "Share screen",
                       tint: model.sharingScreen ? Cl.tangerine.opacity(0.85) : nil) { model.toggleShare() }
                .disabled(!canShare)
            DockButton(symbol: model.handUp ? "hand.raised.fill" : "hand.raised", label: model.handUp ? "Lower your hand" : "Raise a hand",
                       tint: model.handUp ? Cl.saffron.opacity(0.85) : nil) { model.raiseHand() }
            DockButton(symbol: "face.smiling", label: "React") { reacting.toggle() }
                .popover(isPresented: $reacting, arrowEdge: .top) {
                    HStack(spacing: 6) {
                        ForEach(RoomEvent.reactions, id: \.self) { emoji in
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
            DockButton(symbol: "captions.bubble", label: captions.on ? "Turn captions off" : "Turn captions on",
                       tint: captions.on ? Cl.tangerine.opacity(0.8) : nil) { model.toggleCaptions() }
            Menu {
                Section("View") {
                    Picker("View", selection: $model.layout.view) {
                        ForEach(StageView.allCases) { Text($0.text).tag($0) }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                }
                Section("Gallery order") {
                    Picker("Gallery order", selection: $model.layout.order) {
                        ForEach(GalleryOrder.allCases) { Text($0.text).tag($0) }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                }
                if !model.sharing.isEmpty {
                    Section("Shared screens") {
                        Picker("Presentation", selection: $model.layout.presentation) {
                            ForEach(Presentation.allCases) { Text($0.text).tag($0) }
                        }
                        Toggle("Swap stage", isOn: $model.layout.swap)
                        Toggle("Show shared screens", isOn: $model.layout.shareView)
                    }
                }
                Section {
                    Toggle("Hide self", isOn: $model.layout.hideSelf)
                    Toggle("Hide people without video", isOn: $model.layout.hideAudioOnly)
                    if !model.layout.pins.isEmpty { Button("Clear My Pins") { model.layout.pins = [] } }
                    if !model.layout.hidden.isEmpty { Button("Show Everyone Again") { model.layout.hidden = [] } }
                }
                Section("Captions") {
                    Picker("Translate into", selection: Binding(get: { captions.translateTo }, set: { captions.translateTo = $0 })) {
                        Text("Don't translate").tag(String?.none)
                        ForEach(captionLanguages, id: \.self) { code in
                            Text(Locale.current.localizedString(forIdentifier: code) ?? code).tag(String?.some(code))
                        }
                    }
                    Toggle("Meeting notes for me", isOn: $model.notesWanted)
                }
                Section {
                    Button("Play a Film or Playlist…") { pickingFilms = true }
                        .disabled(model.films.playing || model.sharingScreen)
                    Button(model.floatingShown ? "Hide Floating Video" : "Float Video Over Other Apps") { model.toggleFloating() }
                    Button(model.away ? "Come Back to the Sound" : "Step Away From the Sound") { model.stepAway() }
                    Button("Send a File…") { picking = true }.disabled(!model.files.canSend)
                }
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: 17, weight: .semibold))
                    .frame(width: 44, height: 44)
                    .foregroundStyle(.white)
                    .background(Color.white.opacity(0.14), in: Circle())
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("More")
            Spacer().frame(width: 14)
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
        .padding(.top, 6)
    }

    private var canShare: Bool {
        model.sharingScreen || (model.sharing.count < 2 && (model.amModerator || !model.room.guestShareOff))
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItemGroup(placement: .primaryAction) {
            if model.notesMark {
                Label("Notes on", systemImage: "note.text")
                    .labelStyle(.titleAndIcon)
                    .foregroundStyle(Cl.tangerine)
                    .help("The host has meeting notes on for this room")
            }
            if model.inviteLink != nil {
                Button { model.copyInvite() } label: { Label("Copy Invite Link", systemImage: "link") }
                    .help("Copy the room's invite link")
            }
            Button { model.show(.people) } label: { Label("People", systemImage: "person.2") }
                .help("Who's here")
            Button { model.show(.chat) } label: {
                Label("Chat", systemImage: model.unread.values.reduce(0, +) > 0 ? "bubble.left.and.exclamationmark.bubble.right" : "bubble.left.and.bubble.right")
            }
            .help("Chat")
            if model.amModerator {
                Button { model.show(.door) } label: {
                    Label("At the Door", systemImage: model.knocks.isEmpty ? "door.left.hand.closed" : "door.left.hand.open")
                }
                .help(model.knocks.isEmpty ? "Nobody's at the door" : "\(model.knocks.count) at the door")
                Button { model.show(.room) } label: { Label("Room", systemImage: "slider.horizontal.3") }
                    .help("Host tools")
            }
            if model.isHost {
                Button(role: .destructive) { endingForAll = true } label: { Label("End for Everyone", systemImage: "xmark.octagon") }
                    .help("End the room for everyone")
            }
        }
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

/// The seats and shared screens, laid out as the person chose.
private struct RoomStage: View {
    @EnvironmentObject private var model: MacModel
    let seats: [Seat]
    let screens: [String]
    @State private var page = 0

    var body: some View {
        GeometryReader { geo in
            let inner = CGSize(width: max(0, geo.size.width - 32), height: max(0, geo.size.height - 32))
            Group {
                if screens.isEmpty {
                    people(in: inner)
                } else {
                    shared(in: inner)
                }
            }
            .padding(16)
            .frame(width: geo.size.width, height: geo.size.height)
        }
    }

    @ViewBuilder private func people(in size: CGSize) -> some View {
        switch model.layout.view {
        case .speaker, .multiSpeaker:
            let ids = seats.map(\.id)
            let lead = Layout.featured(spotlight: model.room.spotlight, pins: model.layout.pins, ids: ids)
            let stage = Layout.stage(ids: ids, others: seats.filter { !$0.you }.map(\.id), pins: lead,
                                     active: model.speaking, recent: model.recentSpeakers, multi: model.layout.view == .multiSpeaker)
            let big = seats.filter { stage.contains($0.id) }
            let strip = seats.filter { !stage.contains($0.id) }
            VStack(spacing: 12) {
                if !strip.isEmpty {
                    HStack(spacing: 10) {
                        ForEach(strip.prefix(6)) { seat in tile(seat).frame(width: 160, height: 100) }
                    }
                }
                grid(big.isEmpty ? Array(seats.prefix(1)) : big,
                     size: CGSize(width: size.width, height: max(0, size.height - (strip.isEmpty ? 0 : 112))))
            }
        case .gallery, .dynamic:
            let pages = max(1, Int(ceil(Double(seats.count) / Double(Layout.pageTiles))))
            let now = min(page, pages - 1)
            let shown = Array(seats.dropFirst(now * Layout.pageTiles).prefix(Layout.pageTiles))
            VStack(spacing: 8) {
                grid(shown, size: CGSize(width: size.width, height: max(0, size.height - (pages > 1 ? 34 : 0))))
                if pages > 1 {
                    HStack {
                        Button { page = max(0, now - 1) } label: { Image(systemName: "chevron.left") }
                            .disabled(now == 0)
                            .accessibilityLabel("Previous page of people")
                        Text("\(now + 1) of \(pages)").foregroundStyle(.white.opacity(0.8))
                        Button { page = min(pages - 1, now + 1) } label: { Image(systemName: "chevron.right") }
                            .disabled(now == pages - 1)
                            .accessibilityLabel("Next page of people")
                    }
                }
            }
        }
    }

    private var screenViews: some View {
        HStack(spacing: 10) { ForEach(screens, id: \.self) { ScreenTile(owner: $0) } }
    }

    @ViewBuilder private func shared(in size: CGSize) -> some View {
        let strip = Array(seats.prefix(6))
        switch model.layout.presentation {
        case .screenOnly:
            screenViews
        case .sideBySide:
            HStack(spacing: 12) {
                if model.layout.swap {
                    grid(strip, size: CGSize(width: size.width * 0.7, height: size.height))
                    screenViews.frame(width: size.width * 0.28)
                } else {
                    screenViews
                    VStack(spacing: 10) { ForEach(strip) { tile($0) } }.frame(width: min(240, size.width * 0.25))
                }
            }
        case .overBelow:
            VStack(spacing: 12) {
                if model.layout.swap {
                    grid(strip, size: CGSize(width: size.width, height: size.height * 0.7))
                    screenViews.frame(height: size.height * 0.28)
                } else {
                    screenViews
                    HStack(spacing: 10) { ForEach(strip) { tile($0) } }.frame(height: min(140, size.height * 0.22))
                }
            }
        case .pip:
            screenViews.overlay(alignment: .bottomTrailing) {
                if let first = seats.first(where: { $0.id == model.speaking }) ?? seats.first {
                    tile(first).frame(width: 220, height: 138).padding(12)
                }
            }
        }
    }

    /// Rows of 16:10 seats as large as fit `size`, centred.
    private func grid(_ shown: [Seat], size: CGSize) -> some View {
        let n = shown.count
        let gap: CGFloat = 12
        let columns = RoomView.columns(for: max(n, 1), in: size)
        let rows = n == 0 ? 0 : Int(ceil(Double(n) / Double(columns)))
        let across = (size.width - CGFloat(columns - 1) * gap) / CGFloat(columns)
        let down = rows == 0 ? 0 : (size.height - CGFloat(rows - 1) * gap) / CGFloat(rows)
        let width = max(0, min(across, down * 1.6))
        return VStack(spacing: gap) {
            ForEach(0..<rows, id: \.self) { row in
                HStack(spacing: gap) {
                    ForEach(Array(shown[(row * columns)..<min(n, (row + 1) * columns)])) { seat in
                        tile(seat).frame(width: width, height: width / 1.6)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func tile(_ seat: Seat) -> some View {
        let person = model.people.first(where: { $0.id == seat.id })
            ?? Person(id: seat.id, name: seat.name, you: seat.you, host: false, hand: false, camera: seat.video, mic: nil, tone: seat.tone)
        return SeatTile(person: person, pinned: model.layout.pins.contains(seat.id), spotlit: model.room.spotlight.contains(seat.id))
    }
}

/// One seat, with its reactions floating over it and the actions a right-click offers.
private struct SeatTile: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var pictures: Pictures
    @Environment(\.rendering) private var rendering
    let person: Person
    let pinned: Bool
    let spotlit: Bool

    var body: some View {
        SeatView(
            person: person,
            frame: pictures.frames[person.id],
            speaking: model.speaking == person.id,
            preview: person.you && model.cameraOn && !rendering ? AnyView(CameraPreview(camera: model.camera)) : nil
        )
        .overlay(alignment: .topTrailing) {
            HStack(spacing: 4) {
                if spotlit { Image(systemName: "star.fill") }
                if pinned { Image(systemName: "pin.fill") }
                if person.away { Image(systemName: "speaker.slash.fill") }
            }
            .font(.caption)
            .foregroundStyle(.white)
            .padding(8)
        }
        .overlay {
            ForEach(model.floaters.filter { $0.from == person.id }) { f in
                Text(f.emoji).font(.system(size: 48)).transition(.scale.combined(with: .opacity))
            }
        }
        .contextMenu { PersonActions(person: person) }
    }
}

/// A shared screen, fitted whole on black.
private struct ScreenTile: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var pictures: Pictures
    let owner: String

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            Rectangle().fill(Color.black)
            if let frame = pictures.frames[owner + shareSuffix] {
                Image(decorative: frame.image, scale: 1).resizable().scaledToFit()
            } else {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            Text("\(model.people.first(where: { $0.id == owner }).map(shownName) ?? guestWord)'s screen")
                .font(.callout.weight(.medium))
                .foregroundStyle(.white)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(Cl.dock.opacity(0.78), in: Capsule())
                .padding(10)
        }
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// The last lines of the captions, under the stage.
private struct CaptionsStrip: View {
    @EnvironmentObject private var captions: Captions

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let problem = captions.problem {
                Text(problem)
            } else if captions.lines.isEmpty {
                Text("Captions are on. They're made on this Mac, and nothing is kept.")
                    .foregroundStyle(.white.opacity(0.75))
            }
            ForEach(captions.lines.suffix(3)) { line in
                Text(line.who + "  ").bold() + Text(line.text)
            }
        }
        .font(.title3)
        .foregroundStyle(.white)
        .frame(maxWidth: 760, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// The camera effects, shared with iOS (Effects.swift): applied before anything leaves the Mac.
struct EffectsPanel: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Camera effects").font(.headline)
            Toggle("Blur background", isOn: $model.effects.blur)
            Toggle("Auto low light", isOn: $model.effects.lowLight)
            Toggle("Reduce grain", isOn: $model.effects.grain)
            Toggle("Portrait light", isOn: $model.effects.light)
            Toggle("Mirror my video", isOn: $model.effects.mirror)
            Picker("Follow", selection: $model.effects.follow) {
                ForEach(Follow.allCases) { Text($0.label).tag($0) }
            }
            Text("Effects run on this Mac. The room sees your camera as you see it here.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .toggleStyle(.switch)
    }
}

/// What a right-click on a person offers: for everyone, and more for hosts and co-hosts.
struct PersonActions: View {
    @EnvironmentObject private var model: MacModel
    let person: Person

    var body: some View {
        let name = shownName(person)
        Button(model.layout.pins.contains(person.id) ? "Unpin" : "Pin") { model.pin(person.id) }
        if !person.you {
            Button("Message \(name)") { model.message(person) }
            Button(model.layout.hidden.contains(person.id) ? "Show on My Screen" : "Hide on My Screen") { model.hideOnMyScreen(person.id) }
        }
        if model.amModerator && !person.you {
            Divider()
            Button(model.room.spotlight.contains(person.id) ? "Remove Spotlight" : "Spotlight for Everyone") { model.spotlight(person) }
            Button("Mute \(name)") { model.mute(person) }
            if model.room.rules.mic == .off {
                Button(model.room.speakers.contains(person.id) ? "Stop Letting \(name) Speak" : "Let \(name) Speak") { model.letSpeak(person) }
            }
            if model.isHost {
                Button(model.room.cohosts.contains(person.id) ? "Remove as Co-host" : "Make Co-host") { model.cohost(person) }
            }
            Button("Send to the Waiting Room") { model.sendToWaiting(person) }
            Button("Ask \(name) to Leave", role: .destructive) { model.remove(person) }
        }
    }
}

/// While a film plays into the room: what it is, and pause, next and stop.
private struct FilmBar: View {
    @ObservedObject var films: Films

    var body: some View {
        if films.playing {
            HStack(spacing: 12) {
                Image(systemName: "film")
                Text(films.title.map { "Playing \($0) for the room" } ?? "Playing a film for the room")
                    .lineLimit(1)
                if films.left > 1 { Text("\(films.left - 1) more").foregroundStyle(.white.opacity(0.7)) }
                Button { films.pause() } label: { Image(systemName: films.paused ? "play.fill" : "pause.fill") }
                    .accessibilityLabel(films.paused ? "Play" : "Pause")
                if films.left > 1 {
                    Button { films.next() } label: { Image(systemName: "forward.end.fill") }
                        .accessibilityLabel("Next film")
                }
                Button { films.stop() } label: { Image(systemName: "stop.fill") }
                    .accessibilityLabel("Stop the film")
            }
            .buttonStyle(.borderless)
            .font(.callout.weight(.medium))
            .foregroundStyle(.white)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .background(Cl.dock.opacity(0.9), in: Capsule())
        }
    }
}
