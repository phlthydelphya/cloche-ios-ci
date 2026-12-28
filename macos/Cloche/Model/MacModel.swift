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

/// One line of the room's chat.
struct ChatItem: Identifiable, Equatable {
    let id: String
    let mine: Bool
    let name: String
    let fromHost: Bool
    let body: String
    var note: String? = nil
}

/// The inspector's pages beside the room.
enum Pane: String, CaseIterable, Identifiable {
    case people, chat, door

    var id: String { rawValue }

    var label: String {
        switch self {
        case .people: return "Who's here"
        case .chat: return "Chat"
        case .door: return "At the door"
        }
    }
}

/// The app's state and the one door it may hold. Names, rooms, links and chat stay in
/// memory: only the look, the host server and the beta pass are kept on this Mac.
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

    @Published private(set) var hosting = false
    @Published private(set) var people: [Person] = []
    @Published private(set) var knocks: [Waiting] = []
    @Published private(set) var chat: [ChatItem] = []
    @Published private(set) var room = RoomState()
    @Published private(set) var roomCode: String?
    @Published private(set) var inviteLink: String?
    @Published private(set) var speaking: String?

    /// The server to host on, or a beta pass link for it.
    @Published var server = UserDefaults.standard.string(forKey: Keys.server) ?? defaultHostOrigin {
        didSet { defaults.set(server, forKey: Keys.server) }
    }

    private let defaults = UserDefaults.standard
    private enum Keys {
        static let server = "host_server", pass = "beta_pass", passOrigin = "beta_pass_origin", seenWelcome = "seen_welcome"
    }

    let camera = MacCamera()
    let pictures = Pictures()
    private var door: Door?
    private var lastLink = ""

    /// A model for the window, or for a screenshot when `demo` names a screen.
    init(screen: MacScreen? = nil) {
        self.screen = screen ?? (UserDefaults.standard.bool(forKey: Keys.seenWelcome) ? .home : .welcome)
    }

    var inRoom: Bool { screen == .room }
    var me: Person? { people.first(where: \.you) }
    var handUp: Bool { me?.hand ?? false }
    var amModerator: Bool { me.map { room.isModerator($0.id) } ?? hosting }

    // MARK: Start

    /// The engine's start-up check (crypto known answers, an MLS group of one): Cloche
    /// opens nothing if it fails.
    func checkEngine() {
        Task.detached(priority: .userInitiated) {
            let ok = Engine.selfCheck()
            await MainActor.run { if !ok { self.screen = .failedCheck } }
        }
    }

    func finishWelcome() {
        defaults.set(true, forKey: Keys.seenWelcome)
        screen = .home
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
        camera.stop()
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
        hosting = host
        lastLink = link
        roomName = host ? Engine.cleanRoomName(roomName) : Engine.roomName(link)
        screen = .walking(.connecting)
        let sendsCamera = MacCamera.available
        let pass = host && defaults.string(forKey: Keys.passOrigin) == link ? defaults.string(forKey: Keys.pass) : nil
        let door = Door.open(
            link: link, name: displayName, call: true, camera: sendsCamera,
            cameraOn: cameraOn, micOn: micOn, quiet: true,
            host: host ? link : nil, betaPass: pass, tone: nil,
            onStep: { [weak self] step in Task { @MainActor in self?.on(step) } },
            onRoom: { [weak self] event in Task { @MainActor in self?.on(event) } },
            onEnd: { [weak self] end in Task { @MainActor in self?.ended(end) } }
        )
        self.door = door
        camera.door = door
    }

    func leave() { door?.cancel() }

    func knockAgain() {
        guard !lastLink.isEmpty else { return back() }
        screen = .ready(link: lastLink, host: hosting)
    }

    private func on(_ step: Step) {
        guard let door else { return }
        if step == .inRoom {
            pictures.start(door)
            screen = .room
        } else {
            screen = .walking(step)
        }
    }

    private func ended(_ end: End) {
        camera.door = nil
        camera.stop()
        pictures.stop()
        door = nil
        people = []
        knocks = []
        chat = []
        room = RoomState()
        roomCode = nil
        inviteLink = nil
        showInspector = false
        screen = .ended(end)
    }

    private func on(_ event: RoomEvent) {
        switch event {
        case .people(let list): people = list
        case .knocks(let list):
            knocks = list
            if !list.isEmpty && amModerator {
                pane = .door
                showInspector = true
            }
        case .room(let state): room = state
        case .roomCode(_, let code): roomCode = code
        case .invite(.live(let link)): inviteLink = link
        case .invite: inviteLink = nil
        case .speakers(let active, _): speaking = active
        case let .message(key, from, fromName, _, fromHost, _, body, _):
            let who = fromName ?? people.first(where: { $0.id == from })?.name ?? "Someone"
            chat.append(ChatItem(id: key, mine: false, name: who, fromHost: fromHost, body: body))
            if chat.count > 500 { chat.removeFirst(chat.count - 500) }
        case .refused(let id, _, _):
            if let i = chat.firstIndex(where: { $0.id == "self:\(id)" }) {
                chat[i].note = "This didn't reach the room."
            }
        default:
            // Reactions, captions, files, shares and the rest come in later slices.
            break
        }
    }

    // MARK: In the room

    func toggleMic() {
        micOn.toggle()
        door?.devices(camera: cameraOn && MacCamera.available, mic: micOn)
    }

    func toggleCamera() {
        cameraOn.toggle()
        door?.devices(camera: cameraOn && MacCamera.available, mic: micOn)
        if cameraOn { camera.start() }
    }

    func raiseHand() { door?.raiseHand(!handUp) }

    func react(_ emoji: String) { door?.react(emoji) }

    func say(_ text: String) {
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty, let door else { return }
        let display = name.trimmingCharacters(in: .whitespacesAndNewlines)
        switch door.say(body) {
        case .sent(let id):
            chat.append(ChatItem(id: "self:\(id)", mine: true, name: display, fromHost: hosting, body: body))
        case .tooBig:
            chat.append(ChatItem(id: "self:big:\(UUID())", mine: true, name: display, fromHost: hosting, body: body, note: "That's too long to send."))
        case .notInRoom, .gone:
            chat.append(ChatItem(id: "self:off:\(UUID())", mine: true, name: display, fromHost: hosting, body: body, note: "This didn't reach the room."))
        }
    }

    func answer(_ waiting: Waiting, _ answer: Answer) { door?.answer(waiting.id, answer) }

    func letEveryoneIn() { door?.admitAll() }

    func mute(_ person: Person) { door?.mute(person.id) }

    func remove(_ person: Person) { door?.remove(person.id) }

    func show(_ pane: Pane) {
        if showInspector && self.pane == pane {
            showInspector = false
        } else {
            self.pane = pane
            showInspector = true
        }
    }

    func copyInvite() {
        guard let inviteLink else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(inviteLink, forType: .string)
    }

    // MARK: Screenshots

    /// Whether a screenshot's demo room is this member's own.
    func hostingForShots(_ on: Bool) { hosting = on }

    /// A room with people in it, for the screenshots CI takes. No door is opened.
    static func demo(_ screen: MacScreen) -> MacModel {
        let model = MacModel(screen: screen)
        model.name = "Jo"
        model.roomName = "Book club"
        model.invite = "https://getcloche.app/r/book-club#…"
        model.hosting = true
        model.people = [
            Person(id: "me", name: "Jo", you: true, host: true, hand: false, camera: true, mic: true, tone: .saffron),
            Person(id: "ada", name: "Ada", you: false, host: false, hand: true, camera: false, mic: true, tone: .fig),
            Person(id: "mo", name: "Mo", you: false, host: false, hand: false, camera: false, mic: false, tone: .mintTea),
            Person(id: "lee", name: "Lee", you: false, host: false, hand: false, camera: false, mic: true, tone: .pistachio),
        ]
        model.room = RoomState(host: "me")
        model.roomCode = "4821 9370"
        model.speaking = "ada"
        model.chat = [
            ChatItem(id: "1", mine: false, name: "Ada", fromHost: false, body: "Chapter six changed my mind about the whole book."),
            ChatItem(id: "2", mine: true, name: "Jo", fromHost: true, body: "Same here. Let's start there."),
            ChatItem(id: "3", mine: false, name: "Mo", fromHost: false, body: "I'm a few pages behind, go easy on spoilers."),
        ]
        model.knocks = [Waiting(id: "sam", name: "Sam", returning: false)]
        return model
    }
}
