import AVFoundation
import Foundation
import SwiftUI

/// Where the app is: the order of a visit, from Home to the room and out again.
enum Screen: Equatable {
    case start(link: String = "")
    /// This iPhone failed the security check: no room opens on it.
    case broken
    /// A bare room link: the door that takes the invite or its code.
    case password(roomLink: String)
    /// Getting ready: a knock with an invite, or, `host`, a room to open on that server.
    case greenRoom(link: String, host: Bool)
    case walking(Step, returned: Bool)
    case inRoom(sound: Bool, camera: Bool)
    case ended(End, link: String, host: Bool)
}

/// The camera and mic as this member has them, and the call's sound.
struct Setup: Equatable {
    var camera = true
    var mic = true
    var front = true
    /// The mic's noise suppression (the PWA's "Reduce background noise").
    var quiet = true
}

/// How Cloche looks: the phone boards' cream in the light, and cocoa or aubergine in the dark.
/// The room's stage stays dark in every look.
enum Look: String, CaseIterable, Identifiable {
    case system, light, dark, aubergine
    var id: String { rawValue }
    var label: String {
        switch self {
        case .system: return "Match iPhone"
        case .light: return "Cream"
        case .dark: return "Cocoa"
        case .aubergine: return "Aubergine"
        }
    }
    var scheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light: return .light
        case .dark, .aubergine: return .dark
        }
    }
}

/// The host asked to compare the room code, or this member did.
enum CodeAsk { case byHost, mine }

/// One line of the room's chat, to the room or to one person.
struct ChatLine: Identifiable, Equatable {
    let key: String
    /// `roomThread`, or the other member's id for a direct conversation.
    let thread: String
    let mine: Bool
    let name: String?
    let claimedName: String?
    let fromHost: Bool
    let body: String
    let ts: Double?
    var note: String? = nil
    /// A file card's key, for a line that is a file offer.
    var card: String? = nil
    var id: String { key }
}

/// A reaction floating over the stage for a few seconds.
struct Floating: Identifiable, Equatable {
    let key: Int
    let from: String
    let emoji: String
    var id: Int { key }
}

/// A host's rule alert: a guest's camera or mic breaks the room's rules.
struct RuleToast: Identifiable, Equatable {
    let id: Int
    let person: String
    let text: String
}

let roomThread = "room"
let betaPassRequest = URL(string: "https://t.me/cloche_beta_bot")!
let defaultHostOrigin = "https://getcloche.app"
let returnedText = "The host moved you to the waiting room. Chat from before you stepped out isn't kept."
let gateRetry = "That password doesn't look right. Check it and try again."
let passwordAlone = "That's the room's password on its own. Cloche lets a guest knock only with an invite's code: paste the whole invite link, or ask the host to send it."

/// The link the door tries for `code`: a whole link as it is, else the code after `roomLink`'s #.
func doorLink(_ roomLink: String, _ code: String) -> String {
    var c = code.trimmingCharacters(in: .whitespacesAndNewlines)
    if c.hasPrefix("#") { c.removeFirst() }
    if c.hasPrefix("https://") || c.hasPrefix("http://") { return c }
    let base = roomLink.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "#", maxSplits: 1).first.map(String.init) ?? ""
    return base + "#" + c
}

/// A room password alone: one word of the password's 27 symbols, with no invite parts.
func looksLikePassword(_ code: String) -> Bool {
    var c = code.trimmingCharacters(in: .whitespacesAndNewlines)
    if c.hasPrefix("#") { c.removeFirst() }
    c = c.filter { $0 != "-" && $0 != " " }
    return c.count == 27 && !c.contains(".") && c.allSatisfy { $0.isLetter || $0.isNumber || "*~$=".contains($0) }
}

/// A server origin to host on, `http(s)://host[:port]`, without a trailing slash.
func hostOrigin(_ input: String) -> String? {
    var s = input.trimmingCharacters(in: .whitespacesAndNewlines)
    while s.hasSuffix("/") { s.removeLast() }
    return s.range(of: #"^https?://[A-Za-z0-9.-]+(:[0-9]{1,5})?$"#, options: .regularExpression) != nil ? s : nil
}

/// A beta pass link, as the beta's bot sends it: `https://host/?beta_pass=…`.
func betaPass(_ input: String) -> (origin: String, pass: String)? {
    let s = input.trimmingCharacters(in: .whitespacesAndNewlines)
    let pattern = #"^(https?://[A-Za-z0-9.-]+(:[0-9]{1,5})?)/?\?beta_pass=([A-Za-z0-9_-]{16,128})$"#
    guard let re = try? NSRegularExpression(pattern: pattern),
          let m = re.firstMatch(in: s, range: NSRange(s.startIndex..., in: s)),
          let o = Range(m.range(at: 1), in: s), let p = Range(m.range(at: 3), in: s) else { return nil }
    return (String(s[o]), String(s[p]))
}

/// What the room's rules hold this member's mic and camera at: on, off, or nil when free.
func ruleLocks(_ room: RoomState, _ me: String?) -> (mic: Rule?, camera: Rule?) {
    guard let me, !room.isModerator(me) else { return (nil, nil) }
    let speaker = room.speakers.contains(me)
    let mic: Rule? = (room.rules.mic == .any || (room.rules.mic == .off && speaker)) ? nil : room.rules.mic
    let camera: Rule? = room.rules.camera == .any ? nil : room.rules.camera
    return (mic, camera)
}

/// Whether a guest's camera and mic break the room's rules, for a moderator's Who's here.
func breaksRules(_ room: RoomState, _ id: String, camera: Bool?, mic: Bool?) -> Bool {
    if room.isModerator(id) { return false }
    func off(_ rule: Rule, _ v: Bool?) -> Bool { (rule == .on && v == false) || (rule == .off && v == true) }
    let speaker = room.speakers.contains(id)
    return off(room.rules.camera, camera) || (!(room.rules.mic == .off && speaker) && off(room.rules.mic, mic))
}

/// Good morning, afternoon or evening, by this iPhone's clock, with the name the room last saw.
func greeting(_ name: String, hour: Int = Calendar.current.component(.hour, from: Date())) -> String {
    let part: String
    switch hour {
    case 5...11: part = "Good morning"
    case 12...17: part = "Good afternoon"
    default: part = "Good evening"
    }
    let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
    return n.isEmpty ? "\(part)." : "\(part), \(n)."
}

/// Media state in words: only what is resting.
func resting(_ p: Person) -> String? {
    switch (p.camera == false, p.mic == false) {
    case (true, true): return "Camera and mic resting"
    case (true, false): return "Camera resting"
    case (false, true): return "Mic resting"
    default: return nil
    }
}

let guestWord = "Guest"
func shownName(_ p: Person) -> String { p.name ?? guestWord }

private func notSent(_ r: Refusal) -> String {
    switch r {
    case .size: return "Not sent. It’s too long."
    case .rate: return "Not sent. Give it a moment, then send it again."
    case .offline: return "Not sent. The call isn’t connected."
    case .gone: return "Not sent. They’ve left the room."
    case .off: return "Not sent. The host turned off chat for guests."
    }
}

/**
 The whole visit, in memory only: the link and the room are never written to the device, and
 the name only when asked to remember it.
 */
@MainActor
final class CallModel: ObservableObject {
    @Published var screen: Screen
    @Published private(set) var name: String
    @Published var setup = Setup()
    @Published private(set) var meta: Meta?
    @Published private(set) var room = RoomState()
    @Published private(set) var people: [Person] = []
    @Published private(set) var speakers: (active: String?, recent: [String]) = (nil, [])
    @Published private(set) var sharing: [String] = []
    @Published private(set) var reactions: [Floating] = []
    @Published private(set) var chat: [ChatLine] = []
    @Published private(set) var threads: [String] = []
    @Published var activeThread = roomThread
    @Published private(set) var unread: [String: Int] = [:]
    @Published private(set) var notice: String?
    @Published private(set) var ruleToasts: [RuleToast] = []
    @Published private(set) var uncovered = false
    @Published private(set) var selfCovered = false
    @Published private(set) var roomCode: String?
    @Published var codeAsk: CodeAsk?
    @Published private(set) var roomSince: Date?
    @Published private(set) var away = false
    @Published private(set) var roomName = ""
    @Published private(set) var invite: InviteLink = .making
    @Published private(set) var knocks: [Waiting] = []
    @Published private(set) var lineDown = false
    @Published private(set) var hosting = false
    @Published private(set) var doorNote: String?
    @Published private(set) var doorCount: DoorCount?
    @Published private(set) var previewOff = false
    @Published private(set) var tiles: [Tile] = []
    @Published private(set) var hearing = false
    @Published private(set) var micLevel: Double = 0

    @Published var look: Look {
        didSet {
            defaults.set(look.rawValue, forKey: Keys.look)
            Board.aubergine = look == .aubergine
        }
    }
    @Published var seatTone: SeatTone? { didSet { defaults.set(seatTone?.rawValue, forKey: Keys.tone) } }
    @Published var rememberName: Bool {
        didSet {
            defaults.set(rememberName, forKey: Keys.rememberName)
            defaults.set(rememberName ? name : nil, forKey: Keys.name)
        }
    }
    @Published var joinDefaults: Setup {
        didSet {
            defaults.set(joinDefaults.camera, forKey: Keys.joinCamera)
            defaults.set(joinDefaults.mic, forKey: Keys.joinMic)
            defaults.set(joinDefaults.quiet, forKey: Keys.quiet)
        }
    }

    let camera = Camera()
    /// Live captions, made on this iPhone.
    let captions = Captions()
    /// Films and playlists played into the room.
    let films = Films()
    /// Meeting notes: the room is paid and the host has them on (shown to everyone).
    @Published private(set) var notesRoom = (paid: false, on: false, lapsed: false)
    /// This member wants notes at the end of a call where they're on.
    @Published var notesWanted: Bool {
        didSet {
            defaults.set(notesWanted, forKey: Keys.notesWanted)
            keepNotes()
        }
    }
    /// The last call's notes, shown once on the ended screen.
    @Published private(set) var endNotes: MeetingNotes?
    @Published private(set) var makingNotes = false
    /// The camera effects, kept for the next time.
    @Published var effects: CameraEffects {
        didSet {
            notesWanted = defaults.object(forKey: Keys.notesWanted) as? Bool ?? true
        camera.effects.current = effects
        films.door = { [weak self] in self?.door }
        films.note = { [weak self] in self?.flash($0) }
            defaults.set(try? JSONEncoder().encode(effects), forKey: Keys.effects)
        }
    }
    /// The files of the visit: their cards and how file sharing stands.
    let files = FileShare(door: { nil })
    /// The room floating in picture-in-picture.
    let floating = PictureFloat()
    /// How this member lays out the room. Kept for the visit only.
    @Published var layout = RoomLayout()
    /// The host's Screen Capture Deterrence, while in a room that asks for it.
    @Published private(set) var captureAsked = false
    /// This member's own screen share, and why it last stopped or failed.
    @Published private(set) var myShare: MyShare?
    /// This member's screen is going to the room from the broadcast.
    @Published private(set) var sharingScreen = false
    let screenIn = ScreenIn()
    /// Keep the room off screenshots and recordings, on this iPhone (Android's secure window).
    @Published var secure: Bool { didSet { defaults.set(secure, forKey: Keys.secure) } }
    /// Hosting: the room about to open starts with Screen Capture Deterrence on, as the last did.
    private var openingCapture = false
    /// The thread this member's offer being made goes to.
    private var offeringIn = roomThread
    private(set) var door: Door?
    private var sends = (mic: false, camera: false)
    private var chatOpen = false
    private var nextFloat = 0
    private var nextToast = 0
    private var reading: Task<Void, Never>?
    private var polling: Task<Void, Never>?
    private var peekedAt = Date.distantPast
    private var returnedToDoor = false
    private let defaults: UserDefaults

    private enum Keys {
        static let hostServer = "host_server", betaPass = "beta_pass", betaOrigin = "beta_pass_origin"
        static let look = "look", walked = "walked", tone = "seat_tone"
        static let joinCamera = "join_camera", joinMic = "join_mic", quiet = "quiet"
        static let rememberName = "remember_name", name = "name"
        static let secure = "secure", captureDeterrence = "capture_deterrence"
        static let effects = "camera_effects"
        static let notesWanted = "notes_wanted"
    }

    init(defaults: UserDefaults = .standard, selfCheck: Bool = Engine.selfCheck()) {
        self.defaults = defaults
        screen = selfCheck ? .start() : .broken
        look = Look(rawValue: defaults.string(forKey: Keys.look) ?? "") ?? .system
        seatTone = defaults.string(forKey: Keys.tone).flatMap(SeatTone.init(rawValue:))
        let remember = defaults.bool(forKey: Keys.rememberName)
        rememberName = remember
        name = remember ? defaults.string(forKey: Keys.name) ?? "" : ""
        joinDefaults = Setup(
            camera: defaults.object(forKey: Keys.joinCamera) as? Bool ?? true,
            mic: defaults.object(forKey: Keys.joinMic) as? Bool ?? true,
            front: true,
            quiet: defaults.object(forKey: Keys.quiet) as? Bool ?? true
        )
        secure = defaults.object(forKey: Keys.secure) as? Bool ?? true
        effects = defaults.data(forKey: Keys.effects).flatMap { try? JSONDecoder().decode(CameraEffects.self, from: $0) } ?? CameraEffects()
        setup = joinDefaults
        camera.effects.current = effects
        captions.door = { [weak self] in self?.door }
        captions.members = { [weak self] in
            guard let self else { return [] }
            return self.people.filter { !$0.you }.map { ($0.id, shownName($0)) }
        }
        files.door = { [weak self] in self?.door }
        floating.door = { [weak self] in self?.door }
        floating.pick = { [weak self] in self?.floatingMember() }
        files.news = { [weak self] in self?.flash($0) }
        screenIn.changed = { [weak self] on, note in
            self?.sharingScreen = on
            if let note { self?.flash(note) }
        }
        files.nameOf = { [weak self] id in self?.people.first { $0.id == id }.map(shownName) ?? guestWord }
        files.onCard = { [weak self] key, from, direct in self?.fileLine(key, from: from, direct: direct) }
    }

    // MARK: Preferences

    var walked: Bool { defaults.bool(forKey: Keys.walked) }
    func walkedThrough() { defaults.set(true, forKey: Keys.walked) }
    func replayWalkthrough() { defaults.set(false, forKey: Keys.walked) }

    /// The server rooms are opened on: the last one used, else this build's.
    var hostServer: String { defaults.string(forKey: Keys.hostServer) ?? defaultHostOrigin }

    private func passFor(_ origin: String) -> String? {
        defaults.string(forKey: Keys.betaOrigin) == origin ? defaults.string(forKey: Keys.betaPass) : nil
    }

    func hasPass(_ origin: String) -> Bool { passFor(origin) != nil }

    func forgetPass() {
        defaults.removeObject(forKey: Keys.betaPass)
        defaults.removeObject(forKey: Keys.betaOrigin)
        objectWillChange.send()
    }

    /// Keeps `server` as where this iPhone hosts: a server's address, or a beta pass link.
    @discardableResult func saveServer(_ server: String) -> String? {
        let pass = betaPass(server)
        guard let origin = pass?.origin ?? hostOrigin(server) else { return nil }
        defaults.set(origin, forKey: Keys.hostServer)
        if let pass {
            defaults.set(pass.pass, forKey: Keys.betaPass)
            defaults.set(origin, forKey: Keys.betaOrigin)
        }
        objectWillChange.send()
        return origin
    }

    func rename(_ newName: String) {
        name = newName.trimmingCharacters(in: .whitespacesAndNewlines)
        if rememberName { defaults.set(name, forKey: Keys.name) }
    }

    // MARK: The way in

    func isInvite(_ link: String) -> Bool { Engine.isInvite(link.trimmingCharacters(in: .whitespacesAndNewlines)) }
    func isRoomLink(_ link: String) -> Bool { Engine.isRoomLink(link.trimmingCharacters(in: .whitespacesAndNewlines)) }

    /// A getcloche.app link opened from outside: an invite to getting ready, a room link to its door.
    func openTapped(_ link: String) {
        guard door == nil, screen != .broken else { return }
        toGreenRoom(link)
    }

    func toGreenRoom(_ link: String) {
        let l = link.trimmingCharacters(in: .whitespacesAndNewlines)
        if isInvite(l) {
            screen = .greenRoom(link: l, host: false)
            readMeta(l)
        } else if isRoomLink(l) {
            screen = .password(roomLink: l)
        }
    }

    /// The password door: nil once it opens on getting ready; otherwise what the door says.
    func openDoor(_ roomLink: String, _ code: String) -> String? {
        let link = doorLink(roomLink, code)
        guard isInvite(link) else { return looksLikePassword(code) ? passwordAlone : gateRetry }
        toGreenRoom(link)
        return nil
    }

    func readMeta(_ link: String) {
        reading?.cancel()
        meta = nil
        reading = Task {
            let m = await Task.detached { Engine.roomMeta(link) }.value
            if !Task.isCancelled { meta = m }
        }
    }

    /// On from Host: getting ready, to open a room on `server`.
    @discardableResult func toHostRoom(_ server: String) -> Bool {
        guard let origin = saveServer(server) else { return false }
        screen = .greenRoom(link: origin, host: true)
        return true
    }

    func toStart(_ link: String = "") {
        if door == nil { screen = .start(link: link) }
    }

    func change(_ edit: (inout Setup) -> Void) {
        edit(&setup)
        door?.devices(camera: sends.camera && setup.camera, mic: sends.mic && setup.mic)
        door?.reduceNoise(setup.quiet)
        if setup.mic && away { comeBack() }
    }

    // MARK: A visit

    func knock(_ link: String, name displayName: String, mic: Bool, camera: Bool) {
        visit(link, displayName, mic: mic, camera: camera, host: false)
    }

    func host(_ origin: String, name displayName: String, mic: Bool, camera: Bool, roomName: String) {
        visit(origin, displayName, mic: mic, camera: camera, host: true, roomName: roomName)
    }

    private func visit(_ link: String, _ displayName: String, mic: Bool, camera: Bool, host: Bool, roomName: String = "") {
        guard door == nil else { return }
        hosting = host
        rename(displayName)
        let call = mic
        let sendsCamera = call && camera
        sends = (call, sendsCamera)
        screen = .walking(.connecting, returned: false)
        self.roomName = host ? Engine.cleanRoomName(roomName) : Engine.roomName(link)
        if call { CallAudio.begin() }
        returnedToDoor = false
        openingCapture = host && defaults.bool(forKey: Keys.captureDeterrence)
        let setup = self.setup
        let files = self.files
        let held = HeldDoor()
        let door = Door.open(
            link: link, name: name, call: call, camera: sendsCamera,
            cameraOn: setup.camera, micOn: setup.mic, quiet: setup.quiet,
            host: host ? link : nil, betaPass: host ? passFor(link) : nil, tone: seatTone,
            onStep: { [weak self] step in
                Task { @MainActor in
                    guard let self else { return }
                    switch step {
                    case .inRoom:
                        self.returnedToDoor = false
                        self.roomSince = Date()
                        self.startPolling()
                    case .knocking:
                        self.doorNote = nil
                        self.doorCount = nil
                    case .returned:
                        self.returnedToDoor = true
                        self.leftRoom()
                    default: break
                    }
                    self.screen = step == .inRoom ? .inRoom(sound: call, camera: sendsCamera) : .walking(step, returned: self.returnedToDoor)
                }
            },
            onRoom: { [weak self] event in Task { @MainActor in self?.onRoom(event) } },
            onFile: { id, at, data in files.chunk(id, at: at, data, door: held.door) },
            onEnd: { [weak self] end in
                Task { @MainActor in
                    guard let self else { return }
                    self.camera.onFrame(nil)
                    if call { CallAudio.end() }
                    self.door = nil
                    self.leftRoom()
                    self.invite = .making
                    self.knocks = []
                    self.doorNote = nil
                    self.doorCount = nil
                    self.hosting = false
                    self.lineDown = false
                    if host, end == .passRequired, self.passFor(link) != nil { self.forgetPass() }
                    self.screen = .ended(end, link: link, host: host)
                }
            }
        )
        self.door = door
        held.door = door
        screenIn.door = door
        screenIn.open()
        if previewOff { door.peepholePreview(false) }
        sendCamera(sendsCamera)
    }

    /// The camera's frames go to the door's call, and about every 2 s one to the peephole.
    private func sendCamera(_ on: Bool) {
        guard on, let door else {
            camera.onFrame(nil)
            return
        }
        let front = setup.front
        camera.onFrame { [weak self] pixels, time in
            Camera.send(pixels, at: time, to: door)
            Task { @MainActor in self?.peek(pixels, mirror: front) }
        }
        camera.start(front: setup.front)
    }

    private func peek(_ pixels: CVPixelBuffer, mirror: Bool) {
        guard case .walking(.knocking, _) = screen, !previewOff, Date().timeIntervalSince(peekedAt) > 2 else { return }
        peekedAt = Date()
        door?.peekImage(Camera.peek(pixels, mirror: mirror))
    }

    private func startPolling() {
        polling?.cancel()
        polling = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, let door = self.door else { return }
                self.hearing = self.hearing || door.framesOpened() > 0
                let now = door.tiles().map { Tile(member: $0.member, frames: 0, width: $0.width, height: $0.height) }
                if now != self.tiles { self.tiles = now }
                self.micLevel = door.micLevel() ?? 0
                try? await Task.sleep(nanoseconds: 300_000_000)
            }
        }
    }

    func leave() { door?.cancel() }

    func endForAll() { door?.endForAll() }

    /// What this member saw of the room goes with it.
    private func leftRoom() {
        polling?.cancel()
        people = []
        reactions = []
        chat = []
        threads = []
        activeThread = roomThread
        unread = [:]
        speakers = (nil, [])
        sharing = []
        room = RoomState()
        ruleToasts = []
        notice = nil
        uncovered = false
        selfCovered = false
        roomCode = nil
        codeAsk = nil
        roomSince = nil
        roomName = ""
        away = false
        tiles = []
        hearing = false
        layout = RoomLayout()
        floating.detach()
        captureAsked = false
        myShare = nil
        screenIn.close()
        screenIn.door = nil
        films.stop()
        // Notes from what the captions kept, made once the call is over, then shown once.
        let transcript = captions.takeTranscript()
        captions.reset()
        notesRoom = (false, false, false)
        if !transcript.isEmpty {
            makingNotes = true
            Task {
                let notes = await NoteMaker.make(transcript)
                self.endNotes = notes
                self.makingNotes = false
            }
        }
        sharingScreen = false
        files.forget()
    }

    private func onRoom(_ e: RoomEvent) {
        switch e {
        case .people(let p):
            let was = people
            people = p
            alertPeople(was: was)
            let here = Set(p.map(\.id))
            if layout.pins.contains(where: { !here.contains($0) }) || !layout.hidden.isSubset(of: here) {
                layout.pins = layout.pins.filter(here.contains)
                layout.hidden = layout.hidden.intersection(here)
            }
        case .speakers(let active, let recent): speakers = (active, recent)
        case .sharing(let ids):
            sharing = ids
            if ids.isEmpty {
                layout.shareView = true
                layout.shareChoice = nil
            }
        case .mine(let m):
            myShare = m
            if m != .on {
                // Stopped here, by the server, or refused: the broadcast ends with it.
                screenIn.end()
                switch m {
                case .full: flash(shareFull)
                case .rate: flash(shareRate)
                case .guestOff: flash(shareGuestOff)
                case .noMedia: flash(shareNoCall)
                default: break
                }
            }
        case .file(let f): files.on(f)
        case .capture(let on): captureAsked = on
        case let .notes(paid, on, lapsed):
            notesRoom = (paid, on, lapsed)
            keepNotes()
        case .reaction(let from, let emoji): float(from, emoji)
        case let .message(key, from, fromName, claimedName, fromHost, direct, body, ts):
            let thread = direct ? from : roomThread
            if direct { open(thread) }
            chat.append(ChatLine(key: key, thread: thread, mine: false, name: fromName, claimedName: claimedName, fromHost: fromHost, body: body, ts: ts))
            if chat.count > 500 { chat.removeFirst(chat.count - 500) }
            if !chatOpen || activeThread != thread { unread[thread, default: 0] += 1 }
        case .delivered(let id, let crossed):
            if crossed { note("self:\(id)", "Sent as the room changed. It may not have reached anyone.") }
        case .refused(let id, let reason, _): note("self:\(id)", notSent(reason))
        case .room(let state):
            let was = room
            room = state
            if state.covered && !was.covered { uncovered = false }
            if openingCapture, state.paid, door?.captureDeterrence(true) == true { openingCapture = false }
            alertPeople(was: people)
            hearRoom()
        case .roomCode(_, let code): roomCode = code
        case .verifyAsk: codeAsk = .byHost
        case .line(let up):
            lineDown = !up
            if !up { files.lose() }
        case .invite(let link):
            if case .live(let l) = link { invite = .live(Engine.withRoomName(l, roomName)) } else { invite = link }
        case .knocks(let w): knocks = w
        case .doorNote(let t): doorNote = t
        case .count(let c): doorCount = c
        case .doorNoteRefused: flash("Your note didn't go out: notes came too fast. Try again in a moment.")
        case let .turnedOff(cam, mic, by):
            setup.camera = setup.camera && !cam
            setup.mic = setup.mic && !mic
            switch by {
            case .host: flash("Muted by host")
            case .rules: if mic { flash("The host has mics off in this room") } else if cam { flash("The host has cameras off in this room") }
            case .cover: break
            }
        }
    }

    /// Host: a rule alert for each guest whose camera or mic breaks the room's rules.
    private func alertPeople(was: [Person]) {
        guard hosting else { return }
        let breaking = people.filter { !$0.you && breaksRules(room, $0.id, camera: $0.camera, mic: $0.mic) }
        let ids = Set(breaking.map(\.id))
        ruleToasts.removeAll { !ids.contains($0.person) }
        for p in breaking where !ruleToasts.contains(where: { $0.person == p.id }) {
            let wasBreaking = was.first { $0.id == p.id }.map { breaksRules(room, $0.id, camera: $0.camera, mic: $0.mic) } ?? false
            if wasBreaking { continue }
            nextToast += 1
            let what = room.rules.camera == .on && p.camera == false ? "camera is resting while the room asks for cameras on" : "mic doesn't follow the room's rules"
            ruleToasts.append(RuleToast(id: nextToast, person: p.id, text: "\(shownName(p))’s \(what)."))
        }
    }

    func dismissRuleToast(_ id: Int) { ruleToasts.removeAll { $0.id == id } }

    private func flash(_ text: String) {
        notice = text
        Task {
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            if notice == text { notice = nil }
        }
    }

    private func note(_ key: String, _ text: String) {
        if let i = chat.firstIndex(where: { $0.key == key }) { chat[i].note = text }
    }

    private func open(_ thread: String) {
        if thread != roomThread, !threads.contains(thread) { threads.append(thread) }
    }

    private func float(_ from: String, _ emoji: String) {
        nextFloat += 1
        let f = Floating(key: nextFloat, from: from, emoji: emoji)
        reactions.append(f)
        if reactions.count > 24 { reactions.removeFirst() }
        Task {
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            reactions.removeAll { $0.key == f.key }
        }
    }

    // MARK: In the room

    @discardableResult func say(_ body: String) -> Bool {
        let text = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, let door else { return false }
        let thread = activeThread
        let said = door.say(text, to: thread == roomThread ? nil : thread)
        let now = Date().timeIntervalSince1970 * 1000
        switch said {
        case .sent(let id):
            chat.append(ChatLine(key: "self:\(id)", thread: thread, mine: true, name: name, claimedName: nil, fromHost: hosting, body: text, ts: now))
            return true
        case .tooBig:
            chat.append(ChatLine(key: "self:big:\(now)", thread: thread, mine: true, name: name, claimedName: nil, fromHost: hosting, body: text, ts: now, note: notSent(.size)))
        case .gone:
            chat.append(ChatLine(key: "self:gone:\(now)", thread: thread, mine: true, name: name, claimedName: nil, fromHost: hosting, body: text, ts: now, note: notSent(.gone)))
        case .notInRoom:
            chat.append(ChatLine(key: "self:off:\(now)", thread: thread, mine: true, name: name, claimedName: nil, fromHost: hosting, body: text, ts: now, note: notSent(.offline)))
        }
        return false
    }

    func select(thread: String) {
        activeThread = thread
        unread[thread] = nil
    }

    func startDirect(_ personId: String) {
        open(personId)
        select(thread: personId)
    }

    func chatShown(_ open: Bool) {
        chatOpen = open
        if open { unread[activeThread] = nil }
    }

    func raiseHand(_ raised: Bool) { door?.raiseHand(raised) }
    func react(_ emoji: String) { door?.react(emoji) }
    func answer(_ id: String, _ a: Answer) { door?.answer(id, a) }
    func admitAll() { door?.admitAll() }
    func sendDoorNote(_ text: String) { door?.doorNote(text) }
    func changeInvites(renew: Bool) { door?.changeInvites(renew: renew) }
    func setRules(_ rules: RoomRules) { door?.setRules(rules) }
    func direct(_ tool: (Door) -> Void) { if let door { tool(door) } }

    func askVerify() { if door?.askVerify() == true { codeAsk = .mine } }
    func codeChecked() { codeAsk = nil }

    func setPeepholePreview(_ on: Bool) {
        previewOff = !on
        if let door {
            if !on { door.peekImage(nil) }
            door.peepholePreview(on)
        }
    }

    /// Steps out of the call's sound without leaving the room.
    func stepOut() {
        guard !away else { return }
        away = true
        door?.setAway(true)
        change { $0.mic = false }
        hearRoom()
    }

    func comeBack() {
        guard away else { return }
        away = false
        door?.setAway(false)
        hearRoom()
    }

    /// Covers this member's own screen: camera and mic rest and the room goes quiet.
    func cover() {
        selfCovered = true
        change { $0.camera = false; $0.mic = false }
        hearRoom()
    }

    func uncover() {
        selfCovered = false
        uncovered = room.covered
        hearRoom()
    }

    private func hearRoom() {
        let covered = (room.covered && !uncovered) || selfCovered
        door?.hearRoom(!covered && !away)
    }

    func flip() {
        setup.front.toggle()
        camera.use(front: setup.front)
    }

    // MARK: Layout

    func setView(_ view: StageView) {
        layout.view = view
        layout.shareView = layout.shareView && sharing.isEmpty
    }

    func showShares() { layout.shareView = true }
    func setPresentation(_ p: Presentation) { layout.presentation = p }
    func toggleSwap() { layout.swap.toggle() }
    func chooseShare(_ choice: String) { layout.shareChoice = choice }
    func setOrder(_ order: GalleryOrder) { layout.order = order }
    func pin(_ id: String) { layout.pins = Layout.pin(layout.pins, id) }
    func toggleHidden(_ id: String) {
        if layout.hidden.contains(id) { layout.hidden.remove(id) } else { layout.hidden.insert(id) }
    }
    func toggleHideSelf() { layout.hideSelf.toggle() }
    func toggleHideAudioOnly() { layout.hideAudioOnly.toggle() }

    /// Who floats in picture-in-picture: a share first, else the stage's first person.
    private func floatingMember() -> String? {
        if let s = Layout.screens(sharing, choice: layout.shareChoice).first { return s + shareSuffix }
        let ids = people.filter { !$0.you && !layout.hidden.contains($0.id) }.map(\.id)
        let lead = Layout.featured(spotlight: room.spotlight, pins: layout.pins, ids: ids)
        return Layout.stage(ids: ids, others: ids, pins: lead, active: speakers.active, recent: speakers.recent, multi: false).first
    }

    // MARK: Capture and files

    /// Host: Screen Capture Deterrence; the choice opens the next hosted room the same way.
    /// Meeting notes are on in this room: everyone is shown.
    var notesMark: Bool { notesRoom.paid && notesRoom.on }

    /// Host of a paid room: meeting notes on or off for everyone.
    func setNotes(_ on: Bool) { door?.setNotes(on) }

    /// Keeps the call's words for notes only while every part allows it (notes' `Switch`).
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
        if shareTurnedOff || sharingScreen {
            flash(shareTurnedOff ? shareGuestOff : "Stop sharing your screen to play a film.")
            return
        }
        films.play(urls)
    }

    /// Screen sharing needs the app group the broadcast reaches the app through.
    var canShareScreen: Bool { ScreenPipe.path != nil }

    /// Whether a guest's share is turned off by the host.
    var shareTurnedOff: Bool {
        guard let me = people.first(where: \.you) else { return false }
        return room.guestShareOff && !room.isModerator(me.id)
    }

    /// Ends this member's screen share.
    func stopScreen() { screenIn.end() }

    /// Says why the share tile does nothing.
    func shareRefused() {
        flash(shareTurnedOff ? shareGuestOff : "Sharing your screen needs Cloche’s signed build.")
    }

    func setCaptureDeterrence(_ on: Bool) {
        defaults.set(on, forKey: Keys.captureDeterrence)
        door?.captureDeterrence(on)
    }

    /// Host: file sharing on or off. The room's word moves the switch.
    func setFileShare(_ on: Bool) { door?.fileShare(on) }

    /// The files picked to send, offered in the thread on screen.
    func offer(_ urls: [URL]) {
        guard let door, files.canSend else { return }
        let thread = activeThread
        offeringIn = thread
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
        let ids = door.offerFiles(picked.map { ($0.name, $0.size) }, to: thread == roomThread ? nil : thread)
        files.sending(picked, ids: ids, thread: thread)
    }

    /// A card's place in the chat: `from` is its sender's id, empty for this member's own.
    private func fileLine(_ key: String, from: String, direct: Bool) {
        let mine = from.isEmpty
        let thread = mine ? offeringIn : direct ? from : roomThread
        if thread != roomThread { open(thread) }
        let shown = files.cards[key]?.from
        chat.append(ChatLine(key: "file:\(key)", thread: thread, mine: mine, name: shown, claimedName: nil,
                             fromHost: !mine && from == room.host, body: "", ts: Date().timeIntervalSince1970 * 1000, card: key))
        if !mine && (!chatOpen || activeThread != thread) { unread[thread, default: 0] += 1 }
    }

    #if DEBUG
    /// A room to photograph in CI: `duo` is you and Ada, `table` four of you; `knock` puts Mo at
    /// the door, `chat` a few lines in the chat.
    func demoRoom(_ kind: String = "table") {
        hosting = true
        roomName = ""
        roomSince = Date().addingTimeInterval(-1240)
        setup.camera = false
        let you = Person(id: "you", name: "Alex", you: true, host: true, hand: false, camera: false, mic: true, tone: seatTone)
        if kind.contains("table") {
            roomName = "Book club"
            people = [
                you,
                Person(id: "ada", name: "Ada", you: false, host: false, hand: false, camera: false, mic: true),
                Person(id: "grace", name: "Grace", you: false, host: false, hand: true, camera: false, mic: true),
                Person(id: "sam", name: "Sam", you: false, host: false, hand: false, camera: false, mic: false),
            ]
        } else {
            people = [you, Person(id: "ada", name: "Ada", you: false, host: false, hand: false, camera: false, mic: true)]
        }
        speakers = ("ada", ["ada"])
        knocks = kind.contains("knock")
            ? [Waiting(id: "mo", name: "Mo", returning: false, peek: .seen(camera: false, mic: true, rulesMet: true, previewOff: false, image: nil))]
            : []
        if kind.contains("chat") {
            chat = [
                ChatLine(key: "1", thread: roomThread, mine: false, name: "Ada", claimedName: nil, fromHost: false, body: "is the soup ready?", ts: nil),
                ChatLine(key: "2", thread: roomThread, mine: true, name: "Alex", claimedName: nil, fromHost: true, body: "ten minutes. stop hovering.", ts: nil),
                ChatLine(key: "3", thread: roomThread, mine: false, name: "Ada", claimedName: nil, fromHost: false, body: "i’m not hovering.", ts: nil),
            ]
        }
        invite = .live("https://getcloche.app/r/demo#demo")
        roomCode = "41902 77315 06284 59937"
        hearing = true
        if kind.contains("gallery") { layout.view = .gallery }
        if kind.contains("speaker") { layout.view = .speaker }
        if kind.contains("captions") {
            captions.demo([("Ada", "Did everyone get the reading for Thursday?"), ("You", "Yes, I'm halfway through it.")])
        }
        if kind.contains("files") {
            files.on(.room(block: nil, on: true, canSet: true))
            files.on(.offer(id: "f1", from: "ada", fromName: "Ada", direct: false, name: "soup recipe.pdf", size: 2_400_000, drop: nil))
        }
        screen = .inRoom(sound: true, camera: true)
    }
    #endif
}

/// The door a walk's file callback writes to, set once the door is open.
final class HeldDoor: @unchecked Sendable {
    weak var door: Door?
}
