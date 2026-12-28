import AppKit
import AVFoundation
import Foundation
import SwiftUI

/// Where the window is.
enum MacScreen: Equatable {
    /// The engine's start-up check failed: Cloche stops here, as on every platform.
    case failedCheck
    case welcome
    case home
    /// Getting ready: a knock with an invite, or, with `host`, a new room on that server.
    case ready(link: String, host: Bool)
    case walking(Step)
    case room
    case ended(End)
}

/// One line of the room's chat, in the room's thread or a direct one.
struct ChatItem: Identifiable, Equatable {
    let id: String
    var thread = roomThread
    let mine: Bool
    let name: String
    let fromHost: Bool
    let body: String
    var note: String? = nil
    /// A file offer's card (FileShare), shown in place of a body.
    var card: String? = nil
}

/// A reaction floating over someone's seat for a few seconds.
struct Floater: Identifiable, Equatable {
    let id = UUID()
    let from: String
    let emoji: String
}

/// The inspector's pages beside the room.
enum Pane: String, CaseIterable, Identifiable {
    case people, chat, door, room

    var id: String { rawValue }

    var label: String {
        switch self {
        case .people: return "People"
        case .chat: return "Chat"
        case .door: return "Door"
        case .room: return "Room"
        }
    }
}

/// The door a walk's file callback writes to, set once the door is open.
final class DoorHolder: @unchecked Sendable {
    weak var door: Door?
}

/// The app's state and the one door it may hold. Names, rooms, links and chat stay in
/// memory: only preferences (the look, the server, the beta pass, the camera and its
/// effects, capture protection, alerts) are kept on this Mac.
@MainActor
final class MacModel: ObservableObject {
    @Published var screen: MacScreen
    @Published var name = ""
    @Published var invite = ""
    @Published var roomName = ""
    @Published var problem: String?
    @Published var micOn = true
    @Published var cameraOn = true
    @Published var showInspector = false
    @Published var pane: Pane = .people
    @Published var showTour = false
    /// A short line over the stage: news the person should see once.
    @Published private(set) var toast: String?

    @Published private(set) var hosting = false
    @Published private(set) var people: [Person] = []
    @Published private(set) var knocks: [Waiting] = []
    @Published private(set) var chat: [ChatItem] = []
    @Published private(set) var unread: [String: Int] = [:]
    @Published var activeThread = roomThread
    @Published private(set) var threads: [String] = [roomThread]
    @Published private(set) var room = RoomState()
    @Published private(set) var roomCode: String?
    @Published var verifyAsked = false
    @Published private(set) var inviteState: InviteLink?
    @Published private(set) var speaking: String?
    @Published private(set) var recentSpeakers: [String] = []
    @Published private(set) var sharing: [String] = []
    @Published private(set) var sharingScreen = false
    @Published private(set) var floaters: [Floater] = []
    @Published private(set) var hostNote: String?
    @Published private(set) var doorCount: DoorCount?
    @Published private(set) var lineDown = false
    @Published private(set) var away = false
    @Published private(set) var captureAsked = false
    @Published var layout = RoomLayout()
    /// Meeting notes: the room is paid and the host has them on (shown to everyone).
    @Published private(set) var notesRoom = (paid: false, on: false, lapsed: false)
    /// The last call's notes, shown once on the ended screen.
    @Published private(set) var endNotes: MeetingNotes?
    @Published private(set) var makingNotes = false
    /// This member wants notes at the end of a call where they're on.
    @Published var notesWanted: Bool { didSet { defaults.set(notesWanted, forKey: Keys.notesWanted); keepNotes() } }
    @Published var doorNoteDraft = ""

    /// The server to host on, or a beta pass link for it.
    @Published var server: String { didSet { defaults.set(server, forKey: Keys.server) } }
    /// Keep the room off screenshots and screen recordings on this Mac.
    @Published var protectScreen: Bool { didSet { defaults.set(protectScreen, forKey: Keys.protect); applyProtection() } }
    /// While knocking, show the host a small picture of you.
    @Published var peekWhileKnocking: Bool { didSet { defaults.set(peekWhileKnocking, forKey: Keys.peek) } }
    /// Host: offer capture deterrence to the room as it opens.
    @Published var askNoCapture: Bool { didSet { defaults.set(askNoCapture, forKey: Keys.deterrence) } }
    @Published var effects: CameraEffects {
        didSet {
            camera.effects.current = effects
            if let data = try? JSONEncoder().encode(effects) { defaults.set(data, forKey: Keys.effects) }
        }
    }
    /// The microphone and speakers for calls, by Core Audio uid; empty for the Mac's own choice.
    @Published var micUID: String { didSet { defaults.set(micUID, forKey: Keys.mic); useAudio(); meter.restart(device: chosenMic?.id) } }
    @Published var speakerUID: String { didSet { defaults.set(speakerUID, forKey: Keys.speaker); useAudio() } }
    @Published var cameraID: String {
        didSet {
            defaults.set(cameraID, forKey: Keys.camera)
            camera.reselect()
        }
    }

    let camera = MacCamera()
    let pictures = Pictures()
    let captions = Captions()
    /// Films and playlists played into the room.
    let films = Films()
    let files: FileShare
    let screenShare = ScreenShare()
    let meter = MicMeter()
    private let floating = FloatingVideo()
    private var door: Door?
    private let held: DoorHolder
    private var lastLink = ""
    private var toastTask: Task<Void, Never>?

    private let defaults = UserDefaults.standard
    private enum Keys {
        static let server = "host_server", pass = "beta_pass", passOrigin = "beta_pass_origin", seenWelcome = "seen_welcome"
        static let protect = "secure", peek = "peek_while_knocking", deterrence = "capture_deterrence"
        static let effects = "camera_effects", camera = "camera_id", mic = "mic_uid", speaker = "speaker_uid", notesWanted = "notes_wanted"
    }

    /// The model for the window; `screen` sets where a screenshot starts.
    init(screen: MacScreen? = nil) {
        let d = UserDefaults.standard
        self.screen = screen ?? (d.bool(forKey: Keys.seenWelcome) ? .home : .welcome)
        server = d.string(forKey: Keys.server) ?? defaultHostOrigin
        protectScreen = d.object(forKey: Keys.protect) as? Bool ?? true
        peekWhileKnocking = d.object(forKey: Keys.peek) as? Bool ?? true
        askNoCapture = d.bool(forKey: Keys.deterrence)
        effects = d.data(forKey: Keys.effects).flatMap { try? JSONDecoder().decode(CameraEffects.self, from: $0) } ?? CameraEffects()
        cameraID = d.string(forKey: Keys.camera) ?? ""
        micUID = d.string(forKey: Keys.mic) ?? ""
        notesWanted = d.object(forKey: Keys.notesWanted) as? Bool ?? true
        speakerUID = d.string(forKey: Keys.speaker) ?? ""
        let held = DoorHolder()
        self.held = held
        files = FileShare(door: { held.door })
        camera.effects.current = effects
        captions.door = { held.door }
        captions.members = { [weak self] in
            guard let self else { return [] }
            return self.people.filter { !$0.you }.map { ($0.id, shownName($0)) }
        }
        files.news = { [weak self] in self?.flash($0) }
        films.door = { held.door }
        films.note = { [weak self] in self?.flash($0) }
        files.nameOf = { [weak self] id in self?.people.first { $0.id == id }.map(shownName) ?? guestWord }
        files.onCard = { [weak self] key, from, direct in self?.fileLine(key, from: from, direct: direct) }
        screenShare.changed = { [weak self] on, note in
            Task { @MainActor in
                self?.sharingScreen = on
                if let note { self?.flash(note) }
            }
        }
    }

    var inRoom: Bool { screen == .room }
    var me: Person? { people.first(where: \.you) }
    var handUp: Bool { me?.hand ?? false }
    var amModerator: Bool { me.map { room.isModerator($0.id) } ?? hosting }
    var isHost: Bool { me.map { room.host == $0.id } ?? hosting }
    var inviteLink: String? { if case .live(let link) = inviteState { return link } else { return nil } }
    var protecting: Bool { protectScreen || captureAsked }
    var floatingShown: Bool { floating.shown }

    /// Who the floating panel shows: whoever speaks, else the first other person.
    var floatingPerson: Person? {
        people.first(where: { $0.id == speaking }) ?? people.first(where: { !$0.you })
    }

    // MARK: Start

    /// The engine's start-up check (crypto known answers, an MLS group of one): Cloche
    /// opens nothing if it fails.
    func checkEngine() {
        Task.detached(priority: .userInitiated) {
            let ok = Engine.selfCheck()
            await MainActor.run { if !ok { self.screen = .failedCheck } }
        }
    }

    func finishWelcome(tour: Bool) {
        defaults.set(true, forKey: Keys.seenWelcome)
        screen = .home
        showTour = tour
    }

    func showWelcomeAgain() {
        defaults.set(false, forKey: Keys.seenWelcome)
        if door == nil { screen = .welcome }
    }

    // MARK: Home

    func pasteInvite() {
        if let text = NSPasteboard.general.string(forType: .string) {
            invite = text.trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    func toKnock() {
        let link = invite.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Engine.isInvite(link) else {
            problem = Engine.isRoomLink(link)
                ? "That's the room's link without its invite code. Paste the whole invite link the host sent."
                : End.badInvite.message
            return
        }
        problem = nil
        screen = .ready(link: link, host: false)
    }

    func toHost() {
        let pass = betaPass(server)
        guard let origin = pass?.origin ?? hostOrigin(server) else {
            problem = "That server address doesn't look right. It starts with https:// and has no path."
            return
        }
        if let pass {
            defaults.set(pass.pass, forKey: Keys.pass)
            defaults.set(origin, forKey: Keys.passOrigin)
        }
        server = origin
        problem = nil
        screen = .ready(link: origin, host: true)
    }

    /// Whether a beta pass is kept for the server in `server`.
    var hasPass: Bool {
        guard let origin = hostOrigin(server) else { return false }
        return defaults.string(forKey: Keys.passOrigin) == origin && defaults.string(forKey: Keys.pass) != nil
    }

    func forgetPass() {
        defaults.removeObject(forKey: Keys.pass)
        defaults.removeObject(forKey: Keys.passOrigin)
        objectWillChange.send()
    }

    func back() {
        forgetNotes()
        camera.stop()
        meter.stop()
        screen = .home
    }

    // MARK: A visit

    func enter(link: String, host: Bool) {
        guard door == nil else { return }
        let displayName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !displayName.isEmpty else {
            problem = "Add the name the room will see."
            return
        }
        problem = nil
        meter.stop()
        hosting = host
        lastLink = link
        roomName = host ? Engine.cleanRoomName(roomName) : Engine.roomName(link)
        screen = .walking(.connecting)
        Alerts.ask()
        let sendsCamera = MacCamera.available
        let pass = host && defaults.string(forKey: Keys.passOrigin) == link ? defaults.string(forKey: Keys.pass) : nil
        let files = self.files
        let held = self.held
        let door = Door.open(
            link: link, name: displayName, call: true, camera: sendsCamera,
            cameraOn: cameraOn, micOn: micOn, quiet: true,
            host: host ? link : nil, betaPass: pass, tone: nil,
            onStep: { [weak self] step in Task { @MainActor in self?.on(step) } },
            onRoom: { [weak self] event in Task { @MainActor in self?.on(event) } },
            onFile: { id, at, data in files.chunk(id, at: at, data, door: held.door) },
            onEnd: { [weak self] end in Task { @MainActor in self?.ended(end) } }
        )
        self.door = door
        held.door = door
        useAudio()
        if !peekWhileKnocking { door.peepholePreview(false) }
        camera.door = door
        if cameraOn { camera.start() }
    }

    func leave() { door?.cancel() }

    func knockAgain() {
        guard !lastLink.isEmpty else { return back() }
        screen = .ready(link: lastLink, host: hosting)
    }

    private func on(_ step: Step) {
        guard let door else { return }
        camera.peephole = step == .knocking && peekWhileKnocking && cameraOn
        switch step {
        case .inRoom:
            pictures.start(door)
            screen = .room
            applyProtection()
            if hosting && askNoCapture { door.captureDeterrence(true) }
        case .knocking:
            hostNote = nil
            doorCount = nil
            screen = .walking(step)
        case .returned:
            pictures.stop()
            screen = .walking(step)
        default:
            screen = .walking(step)
        }
    }

    private func ended(_ end: End) {
        screenShare.stop()
        films.stop()
        // Notes from what the captions kept, made once the call is over, then shown once.
        let transcript = captions.takeTranscript()
        captions.reset()
        notesRoom = (false, false, false)
        if !transcript.isEmpty {
            makingNotes = true
            Task { @MainActor in
                let notes = await NoteMaker.make(transcript)
                self.endNotes = notes
                self.makingNotes = false
            }
        }
        files.forget()
        floating.hide()
        camera.door = nil
        camera.peephole = false
        camera.stop()
        pictures.stop()
        held.door = nil
        door = nil
        people = []
        knocks = []
        chat = []
        unread = [:]
        threads = [roomThread]
        activeThread = roomThread
        room = RoomState()
        roomCode = nil
        inviteState = nil
        sharing = []
        speaking = nil
        recentSpeakers = []
        floaters = []
        hostNote = nil
        captureAsked = false
        away = false
        layout = RoomLayout()
        showInspector = false
        Alerts.clear()
        applyProtection()
        screen = .ended(end)
    }

    private func on(_ event: RoomEvent) {
        switch event {
        case .people(let list):
            people = list
            layout.pins = layout.pins.filter { id in list.contains { $0.id == id } }
        case .knocks(let list):
            let new = list.filter { w in !knocks.contains { $0.id == w.id } }
            knocks = list
            if !new.isEmpty && amModerator {
                Alerts.knock(new.first?.name)
                pane = .door
                showInspector = true
            }
        case .room(let state): room = state
        case .roomCode(_, let code): roomCode = code
        case .verifyAsk:
            verifyAsked = true
        case .invite(let state): inviteState = state
        case .speakers(let active, let recent):
            speaking = active
            recentSpeakers = recent
        case .sharing(let ids):
            sharing = ids
            if ids.isEmpty { layout.shareView = true }
        case .mine(let mine):
            if mine != .on && screenShare.sharing {
                screenShare.stop(note: shareNote(mine))
            }
        case let .message(key, from, fromName, _, fromHost, direct, body, _):
            let who = fromName ?? people.first(where: { $0.id == from }).map(shownName) ?? guestWord
            let thread = direct ? from : roomThread
            if direct { open(thread) }
            chat.append(ChatItem(id: key, thread: thread, mine: false, name: who, fromHost: fromHost, body: body))
            if chat.count > 500 { chat.removeFirst(chat.count - 500) }
            if !showInspector || pane != .chat || activeThread != thread { unread[thread, default: 0] += 1 }
            Alerts.message(from: who)
        case .reaction(let from, let emoji):
            let floater = Floater(from: from, emoji: emoji)
            floaters.append(floater)
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                floaters.removeAll { $0.id == floater.id }
            }
        case .delivered(let id, let crossed):
            if crossed { note("self:\(id)", "Sent as the room changed. It may not have reached anyone.") }
        case .refused(let id, let reason, _):
            note("self:\(id)", notSent(reason))
        case let .turnedOff(cam, mic, by):
            if cam { cameraOn = false }
            if mic { micOn = false }
            switch by {
            case .host: flash("The host muted you.")
            case .rules: flash(mic ? "The host has mics off in this room." : "The host has cameras off in this room.")
            case .cover: break
            }
        case .line(let up):
            lineDown = !up
            if !up { files.lose() }
        case .doorNote(let note): hostNote = note
        case .count(let count): doorCount = count
        case .doorNoteRefused: flash("Your note didn't go out: notes came too fast. Try again in a moment.")
        case .file(let f): files.on(f)
        case .capture(let on):
            captureAsked = on
            applyProtection()
        case let .notes(paid, on, lapsed):
            notesRoom = (paid, on, lapsed)
            keepNotes()
        }
    }

    private func shareNote(_ m: MyShare) -> String? {
        switch m {
        case .on, .off: return nil
        case .full: return "Two people are already sharing. Yours can start once one stops."
        case .rate: return "Screen sharing started and stopped too often. Try again in a moment."
        case .guestOff: return "The host turned off screen sharing for guests."
        case .noMedia: return "Screen sharing needs the call's sound and picture."
        }
    }

    // MARK: In the room

    func toggleMic() {
        micOn.toggle()
        sendDevices()
        if micOn && away { comeBack() }
    }

    func toggleCamera() {
        cameraOn.toggle()
        sendDevices()
        if cameraOn { camera.start() }
    }

    private func sendDevices() {
        door?.devices(camera: cameraOn && MacCamera.available, mic: micOn)
    }

    /// The chosen mic and speaker, while they are still plugged in.
    var chosenMic: AudioDevice? { AudioDevices.find(micUID, in: AudioDevices.inputs()) }
    var chosenSpeaker: AudioDevice? { AudioDevices.find(speakerUID, in: AudioDevices.outputs()) }

    /// Tells the call which mic and speaker to use; one that is gone falls back to the Mac's own.
    private func useAudio() {
        door?.useAudioDevices(mic: chosenMic?.engineID ?? "", speaker: chosenSpeaker?.engineID ?? "")
    }

    /// A short sound through the chosen speakers.
    func testSound() {
        guard let sound = NSSound(named: "Glass")?.copy() as? NSSound else { return }
        if let uid = chosenSpeaker?.uid { sound.playbackDeviceIdentifier = uid }
        sound.play()
    }

    func raiseHand() { door?.raiseHand(!handUp) }

    func react(_ emoji: String) {
        guard door?.react(emoji) == true, let me else { return }
        on(.reaction(from: me.id, emoji: emoji))
    }

    /// Steps out of the call's sound without leaving: hears no one, and no one hears them.
    func stepAway() {
        guard !away else { return comeBack() }
        away = true
        door?.setAway(true)
    }

    func comeBack() {
        away = false
        door?.setAway(false)
    }

    // MARK: Chat

    func open(_ thread: String) {
        if !threads.contains(thread) { threads.append(thread) }
    }

    func message(_ person: Person) {
        open(person.id)
        activeThread = person.id
        pane = .chat
        showInspector = true
    }

    func readThread() { unread[activeThread] = nil }

    func threadName(_ thread: String) -> String {
        thread == roomThread ? "Everyone" : people.first(where: { $0.id == thread }).map(shownName) ?? "Left the room"
    }

    func say(_ text: String) {
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty, let door else { return }
        let display = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let thread = activeThread
        let said = door.say(body, to: thread == roomThread ? nil : thread)
        switch said {
        case .sent(let id):
            chat.append(ChatItem(id: "self:\(id)", thread: thread, mine: true, name: display, fromHost: hosting, body: body))
        case .tooBig:
            chat.append(ChatItem(id: "self:big:\(UUID())", thread: thread, mine: true, name: display, fromHost: hosting, body: body, note: notSent(.size)))
        case .gone:
            chat.append(ChatItem(id: "self:gone:\(UUID())", thread: thread, mine: true, name: display, fromHost: hosting, body: body, note: notSent(.gone)))
        case .notInRoom:
            chat.append(ChatItem(id: "self:off:\(UUID())", thread: thread, mine: true, name: display, fromHost: hosting, body: body, note: notSent(.offline)))
        }
    }

    private func note(_ key: String, _ text: String) {
        if let i = chat.firstIndex(where: { $0.id == key }) { chat[i].note = text }
    }

    // MARK: Files

    /// Files the person picked or dropped, offered in the thread on screen.
    func offer(_ urls: [URL]) {
        guard let door, files.canSend else { return }
        let thread = activeThread
        if urls.count > dropMax {
            files.refused(fileProblem(.tooMany, max: 0))
            return
        }
        var picked: [Picked] = []
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            guard let size = (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize).flatMap({ $0 }) else {
                if scoped { url.stopAccessingSecurityScopedResource() }
                picked.forEach { $0.url.stopAccessingSecurityScopedResource() }
                files.refused(fileProblem(.failed, max: 0))
                return
            }
            picked.append(Picked(name: url.lastPathComponent, size: Int64(size), url: url))
        }
        offeringIn = thread
        let ids = door.offerFiles(picked.map { ($0.name, $0.size) }, to: thread == roomThread ? nil : thread)
        files.sending(picked, ids: ids, thread: thread)
    }

    private var offeringIn = roomThread

    /// Save: the whole file, then a save panel for where it goes.
    func save(_ id: String) {
        files.save(id)
    }

    /// The file FileShare made ready: the person picks where it goes.
    func saveReady() {
        guard let ready = files.ready else { return }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = ready.url.lastPathComponent
        panel.canCreateDirectories = true
        panel.begin { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                var done = false
                if answer == .OK, let target = panel.url {
                    try? FileManager.default.removeItem(at: target)
                    done = (try? FileManager.default.copyItem(at: ready.url, to: target)) != nil
                    if !done { self.flash("Cloche couldn't save that file there.") }
                }
                self.files.saved(ready.id, done)
            }
        }
    }

    private func fileLine(_ key: String, from: String, direct: Bool) {
        let mine = from.isEmpty
        let thread = mine ? offeringIn : direct ? from : roomThread
        if thread != roomThread { open(thread) }
        let shown = files.cards[key]?.from ?? ""
        chat.append(ChatItem(id: "file:\(key)", thread: thread, mine: mine, name: shown, fromHost: !mine && from == room.host, body: "", card: key))
        if !mine && (!showInspector || pane != .chat || activeThread != thread) { unread[thread, default: 0] += 1 }
    }

    // MARK: Screen sharing, captions, floating video

    func toggleShare(sound: Bool = true) {
        if films.playing {
            flash("Stop the film to share your screen.")
        } else if screenShare.sharing {
            screenShare.stop()
        } else if let door {
            screenShare.pick(for: door, sound: sound)
        }
    }

    func toggleCaptions() { captions.toggle() }

    /// Meeting notes are on in this room: everyone is shown.
    var notesMark: Bool { notesRoom.paid && notesRoom.on }

    /// Host of a paid room: meeting notes on or off for everyone.
    func setNotes(_ on: Bool) { door?.setNotes(on) }

    /// Keeps the call's words for notes only while every part allows it.
    private func keepNotes() {
        let allowed = notesRoom.paid && (notesRoom.on || notesRoom.lapsed) && notesWanted && NoteMaker.available
        captions.keepForNotes(allowed)
    }

    /// The notes have been seen: they go.
    func forgetNotes() {
        endNotes = nil
        makingNotes = false
    }

    /// Plays films into the room, if a share may start.
    func playFilms(_ urls: [URL]) {
        if !amModerator && room.guestShareOff {
            flash("The host turned off screen sharing for guests.")
            return
        }
        if sharingScreen {
            flash("Stop sharing your screen to play a film.")
            return
        }
        films.play(urls)
    }

    func toggleFloating() {
        if floating.shown { floating.hide() } else { floating.show(self) }
        objectWillChange.send()
    }

    func backToRoom() {
        floating.hide()
        NSApp.activate(ignoringOtherApps: true)
        NSApp.windows.first(where: { $0.identifier?.rawValue.contains("main") == true || $0.title == "Cloche" })?.makeKeyAndOrderFront(nil)
        objectWillChange.send()
    }

    /// Keeps Cloche's windows out of screenshots and recordings while protection is on, or
    /// while the host asks the room for it.
    func applyProtection() {
        let on = protecting
        for window in NSApp.windows { window.sharingType = on ? .none : .readOnly }
        floating.protect(on)
    }

    // MARK: Layout

    func pin(_ id: String) { layout.pins = Layout.pin(layout.pins, id) }

    func hideOnMyScreen(_ id: String) {
        if layout.hidden.contains(id) { layout.hidden.remove(id) } else { layout.hidden.insert(id) }
    }

    // MARK: The door and the room (hosts and co-hosts)

    func answer(_ waiting: Waiting, _ answer: Answer) { door?.answer(waiting.id, answer) }
    func letEveryoneIn() { door?.admitAll() }
    func mute(_ person: Person) { door?.mute(person.id) }
    func muteAll() { door?.muteAll() }
    func remove(_ person: Person) { door?.remove(person.id) }
    func sendToWaiting(_ person: Person) { door?.sendToWaiting(person.id) }
    func spotlight(_ person: Person) { door?.spotlight(person.id, on: !room.spotlight.contains(person.id)) }
    func cohost(_ person: Person) { door?.cohost(person.id, on: !room.cohosts.contains(person.id)) }
    func letSpeak(_ person: Person) { door?.letSpeak(person.id, on: !room.speakers.contains(person.id)) }
    func lock(_ on: Bool) { door?.lock(on) }
    func guestChatOff(_ off: Bool) { door?.guestChatOff(off) }
    func guestShareOff(_ off: Bool) { door?.guestShareOff(off) }
    func coverAll(_ on: Bool) { door?.coverAll(on) }
    func setRules(_ rules: RoomRules) { door?.setRules(rules) }
    func setFileShare(_ on: Bool) { door?.fileShare(on) }
    func setDeterrence(_ on: Bool) { door?.captureDeterrence(on) }
    func renewInvites() { door?.changeInvites(renew: true) }
    func stopInvites() { door?.changeInvites(renew: false) }
    func askVerify() { door?.askVerify() }
    func endForAll() { door?.endForAll() }
    func setDoorNote() {
        if door?.doorNote(doorNoteDraft.trimmingCharacters(in: .whitespacesAndNewlines)) == true { flash("Your note is on the door.") }
    }

    func copyInvite() {
        guard let inviteLink else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(inviteLink, forType: .string)
        flash("Invite link copied.")
    }

    func show(_ pane: Pane) {
        if showInspector && self.pane == pane {
            showInspector = false
        } else {
            self.pane = pane
            showInspector = true
        }
    }

    func flash(_ text: String) {
        toast = text
        toastTask?.cancel()
        toastTask = Task { @MainActor in
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            if !Task.isCancelled { toast = nil }
        }
    }

    // MARK: Screenshots

    /// Whether a screenshot's demo room is this member's own.
    func hostingForShots(_ on: Bool) { hosting = on }

    /// A room with people in it, for the screenshots CI takes. No door is opened.
    static func demo(_ screen: MacScreen) -> MacModel {
        let model = MacModel(screen: screen)
        model.name = "Jo"
        model.roomName = "Book club"
        model.hosting = true
        model.people = [
            Person(id: "me", name: "Jo", you: true, host: true, hand: false, camera: true, mic: true, tone: .saffron),
            Person(id: "ada", name: "Ada", you: false, host: false, hand: true, camera: false, mic: true, tone: .fig),
            Person(id: "mo", name: "Mo", you: false, host: false, hand: false, camera: false, mic: false, tone: .mintTea),
            Person(id: "lee", name: "Lee", you: false, host: false, hand: false, camera: false, mic: true, tone: .pistachio),
        ]
        model.room = RoomState(host: "me")
        model.roomCode = "4821 9370"
        model.inviteState = .live("https://getcloche.app/r/book-club#demo")
        model.speaking = "ada"
        model.chat = [
            ChatItem(id: "1", mine: false, name: "Ada", fromHost: false, body: "Chapter six changed my mind about the whole book."),
            ChatItem(id: "2", mine: true, name: "Jo", fromHost: true, body: "Same here. Let's start there."),
            ChatItem(id: "3", mine: false, name: "Mo", fromHost: false, body: "I'm a few pages behind, go easy on spoilers."),
        ]
        model.knocks = [Waiting(id: "sam", name: "Sam", returning: false, peek: .seen(camera: false, mic: true, rulesMet: true, previewOff: false, image: nil))]
        return model
    }

    /// Demo extras for single screenshots.
    func demoReaction() { floaters = [Floater(from: "ada", emoji: "👏")] }
    func demoSharing() { sharing = ["ada"] }
    func demoToast(_ text: String) { toast = text }
    func demoNotes() {
        endNotes = MeetingNotes(
            points: ["Chapter six changed how the group sees the ending.", "Next month's book is still open."],
            tasks: [NoteTask(who: "Mo", task: "Suggest three books for next month", quote: "I'll bring three ideas", quoteFound: true)],
            partial: false
        )
    }
    func demoNotesRoom() { notesRoom = (true, true, false) }
    func demoHostNote() { hostNote = "Starting at 7 sharp. Grab a cup of tea." ; doorCount = .few }
}

private func notSent(_ r: Refusal) -> String {
    switch r {
    case .size: return "Not sent. It's too long."
    case .rate: return "Not sent. Give it a moment, then send it again."
    case .offline: return "Not sent. The call isn't connected."
    case .gone: return "Not sent. They've left the room."
    case .off: return "Not sent. The host turned off chat for guests."
    }
}
