import Foundation

// The room as the engine tells it (rust/session), read from the lines
// rust/android/src/room.rs writes: the same lines the Android app reads in
// RoomEvent.kt. Change all three together.

/// One room rule (rust/core `Rule`): the camera or the mic must be on, off, or is the guest's choice.
enum Rule: String, CaseIterable, Sendable {
    case on, off, any

    static func of(_ wire: String) -> Rule { Rule(rawValue: wire) ?? .any }
}

/// The room's rules for cameras and mics (rust/core `RoomRules`).
struct RoomRules: Equatable, Sendable {
    var camera: Rule = .any
    var mic: Rule = .any
}

/// What a room's meta says before the knock (rust/session `Meta`).
enum Meta: Equatable, Sendable {
    /// The room is open, with its rules; nil when they ask nothing.
    case open(RoomRules?)
    /// No such room: it ended, or never was.
    case missing
    /// The server could not be reached.
    case offline
    /// The link is neither an invite nor a room link.
    case badLink

    /// Reads rust/android `meta_line`.
    static func parse(_ line: String?) -> Meta {
        guard let line else { return .offline }
        let f = line.components(separatedBy: RoomEvent.field)
        switch f[0] {
        case "open":
            let rules = RoomRules(camera: .of(f.count > 1 ? f[1] : ""), mic: .of(f.count > 2 ? f[2] : ""))
            return .open(rules == RoomRules() ? nil : rules)
        case "missing": return .missing
        case "bad": return .badLink
        default: return .offline
        }
    }
}

/// The seat tones a member may say (rust/session `talk::TONES`), by their word on the wire.
enum SeatTone: String, CaseIterable, Identifiable, Sendable {
    case saffron, terracotta, fig, blueberry
    case mintTea = "mint-tea"
    case pistachio, oat

    var id: String { rawValue }

    var label: String {
        switch self {
        case .mintTea: return "Mint tea"
        default: return rawValue.prefix(1).uppercased() + rawValue.dropFirst()
        }
    }
}

/// One person in the room (rust/session `Person`).
struct Person: Identifiable, Equatable, Sendable {
    let id: String
    /// The name the host let them in with; for this member, its own.
    let name: String?
    let you: Bool
    let host: Bool
    let hand: Bool
    /// As the member last said; nil until it has.
    let camera: Bool?
    let mic: Bool?
    var tone: SeatTone? = nil
    /// Stepped out of the call's sound: hears no one, and no one hears them.
    var away: Bool = false
}

/// What the peephole last showed of a waiting guest (rust/session `Peephole`).
enum Peephole: Equatable, Sendable {
    /// A peek came but did not open: "No preview".
    case unreadable
    /// `image`: a small JPEG in base64, or nil with the camera resting or the preview off.
    case seen(camera: Bool, mic: Bool, rulesMet: Bool, previewOff: Bool, image: String?)
}

/// Someone waiting at the door, as the host or a co-host sees it (rust/session `Waiting`).
struct Waiting: Identifiable, Equatable, Sendable {
    let id: String
    let name: String?
    /// Sent back to the waiting room by a moderator.
    let returning: Bool
    /// Co-host: an answer went to the host, who has not acted on it yet.
    var busy: Bool = false
    var peek: Peephole? = nil
}

/// About how many wait at the door, as a waiting guest is told (rust/session `DoorCount`).
enum DoorCount: String, Sendable {
    case justYou = "just-you", few, several, many
}

/// Where this member's own screen share stands (rust/session `MyShare`).
enum MyShare: String, Sendable {
    case on, off, full, rate
    case guestOff = "guest-off"
    case noMedia = "no-media"
}

/// Why a message did not go out (rust/session `Refusal`).
enum Refusal: String, Sendable {
    case size, rate, gone, off, offline

    /// An unknown word is read as rate: try again later.
    static func of(_ s: String) -> Refusal { Refusal(rawValue: s) ?? .rate }
}

/// The host-held room state (rust/session `RoomState`).
struct RoomState: Equatable, Sendable {
    var host: String? = nil
    var locked = false
    var guestShareOff = false
    var guestChatOff = false
    var covered = false
    var rules = RoomRules()
    var spotlight: [String] = []
    var cohosts: [String] = []
    var speakers: [String] = []
    /// Opened with a verified host token (Together); only the server says so.
    var paid = false

    func isModerator(_ id: String) -> Bool { !id.isEmpty && (id == host || cohosts.contains(id)) }
}

/// Why the engine turned this member's camera or mic off (rust/session `OffBy`).
enum OffBy: String, Sendable {
    case host, rules, cover
}

/// The room's invite link (rust/session `InviteLink`).
enum InviteLink: Equatable, Sendable {
    /// A link is on its way; one from before no longer works.
    case making
    case live(String)
    /// Every link was revoked: no one new can knock until a fresh one is made.
    case revoked
}

enum RoomEvent: Equatable, Sendable {
    /// Everyone in the room now, this member first.
    case people([Person])
    /// A message from someone else, to the room or, `direct`, to this member alone.
    case message(key: String, from: String, fromName: String?, claimedName: String?, fromHost: Bool, direct: Bool, body: String, ts: Double?)
    case reaction(from: String, emoji: String)
    /// This member's message `id` reached the room; `crossed`: no one could open it.
    case delivered(id: Int64, crossed: Bool)
    /// This member's message `id` did not go out.
    case refused(id: Int64, reason: Refusal, retryAfterMs: Int64)
    /// The host asks everyone to compare the room code.
    case verifyAsk
    /// This epoch's code, to compare aloud.
    case roomCode(epoch: Int64, code: String)
    /// Who is speaking: the active speaker, and everyone who spoke lately, newest first. Never this member.
    case speakers(active: String?, recent: [String])
    /// The other members sharing a screen, in the order they began.
    case sharing([String])
    case mine(MyShare)
    case room(RoomState)
    /// The engine turned this member's camera or mic off (each true if it did).
    case turnedOff(camera: Bool, mic: Bool, by: OffBy)
    /// Host: the line to the server dropped (not `up`) and the engine is taking the seat back.
    case line(up: Bool)
    case invite(InviteLink)
    case knocks([Waiting])
    /// The host's note to the waiting room; nil: there is none.
    case doorNote(String?)
    case count(DoorCount)
    case doorNoteRefused
    /// What happens to a file.
    case file(FileEvent)
    /// Screen Capture Deterrence: the host asks every device to keep the room off screen captures.
    case capture(Bool)
    /// Meeting notes: the room is paid, the host has them on, and an off that only waits for
    /// the host's word in a new epoch.
    case notes(paid: Bool, on: Bool, lapsed: Bool)

    static let field = "\u{1F}"
    private static let personField = "\u{1E}"

    /// The four reactions a member may send (chatEnvelope.ts REACTIONS).
    static let reactions = ["👍", "👏", "❤️", "😂"]

    private static func flag(_ s: String) -> Bool { s == "1" }
    private static func maybe(_ s: String) -> Bool? { s.isEmpty ? nil : flag(s) }
    private static func text(_ s: String) -> String? { s.isEmpty ? nil : s }

    private static func person(_ s: String) -> Person? {
        let f = s.components(separatedBy: personField)
        guard (7...9).contains(f.count), !f[0].isEmpty else { return nil }
        return Person(
            id: f[0], name: text(f[1]), you: flag(f[2]), host: flag(f[3]), hand: flag(f[4]),
            camera: maybe(f[5]), mic: maybe(f[6]),
            tone: f.count > 7 ? SeatTone(rawValue: f[7]) : nil,
            away: f.count > 8 && f[8] == "1"
        )
    }

    private static func waiting(_ s: String) -> Waiting? {
        let f = s.components(separatedBy: personField)
        guard f.count >= 5, !f[0].isEmpty else { return nil }
        var peek: Peephole?
        if f[4] == "0" {
            peek = .unreadable
        } else if f[4] == "1", f.count == 10 {
            peek = .seen(camera: flag(f[5]), mic: flag(f[6]), rulesMet: flag(f[7]), previewOff: flag(f[8]), image: text(f[9]))
        }
        return Waiting(id: f[0], name: text(f[1]), returning: flag(f[2]), busy: flag(f[3]), peek: peek)
    }

    private static func ids(_ s: String) -> [String] { s.split(separator: ",").map(String.init) }

    /// One event, or nil for a line this build does not know.
    static func parse(_ line: String) -> RoomEvent? {
        let f = line.components(separatedBy: field)
        func at(_ i: Int) -> String { i < f.count ? f[i] : "" }
        switch f[0] {
        case "people":
            return .people(f.dropFirst().compactMap(person))
        case "message":
            // The body is last and may hold anything but the separators.
            guard f.count >= 9 else { return nil }
            return .message(
                key: f[1], from: f[2], fromName: text(f[3]), claimedName: text(f[4]),
                fromHost: flag(f[5]), direct: flag(f[6]),
                body: f[8...].joined(separator: field), ts: Double(f[7])
            )
        case "reaction":
            return f.count == 3 ? .reaction(from: f[1], emoji: f[2]) : nil
        case "delivered":
            return Int64(at(1)).map { .delivered(id: $0, crossed: flag(at(2))) }
        case "refused":
            return Int64(at(1)).map { .refused(id: $0, reason: .of(at(2)), retryAfterMs: Int64(at(3)) ?? 0) }
        case "verify":
            return .verifyAsk
        case "code":
            return Int64(at(1)).map { .roomCode(epoch: $0, code: at(2)) }
        case "myshare":
            return MyShare(rawValue: at(1)).map { .mine($0) }
        case "sharing":
            return .sharing(f.dropFirst().filter { !$0.isEmpty })
        case "speakers":
            guard f.count >= 2 else { return nil }
            return .speakers(active: text(f[1]), recent: f.dropFirst(2).filter { !$0.isEmpty })
        case "room":
            // A twelfth field, paid, came later; an engine without it says a free room.
            guard f.count == 11 || f.count == 12 else { return nil }
            return .room(RoomState(
                host: text(f[1]), locked: flag(f[2]), guestShareOff: flag(f[3]), guestChatOff: flag(f[4]),
                covered: flag(f[5]), rules: RoomRules(camera: .of(f[6]), mic: .of(f[7])),
                spotlight: ids(f[8]), cohosts: ids(f[9]), speakers: ids(f[10]),
                paid: f.count == 12 && flag(f[11])
            ))
        case "invite":
            switch at(1) {
            case "making": return .invite(.making)
            case "revoked": return .invite(.revoked)
            case "live": return text(at(2)).map { .invite(.live($0)) }
            default: return nil
            }
        case "knocks":
            return .knocks(f.dropFirst().compactMap(waiting))
        case "doornote":
            // The note is last and may hold line feeds.
            return .doorNote(text(f.dropFirst().joined(separator: field)))
        case "doorcount":
            return DoorCount(rawValue: at(1)).map { .count($0) }
        case "line":
            return f.count > 1 ? .line(up: flag(f[1])) : nil
        case "doornote-refused":
            return .doorNoteRefused
        case "file":
            return FileEvent.parse(Array(f.dropFirst())).map { .file($0) }
        case "notes":
            guard f.count >= 4 else { return nil }
            return .notes(paid: f[1] == "1", on: f[2] == "1", lapsed: f[3] == "1")
        case "capture":
            return f.count == 2 ? .capture(flag(f[1])) : nil
        case "off":
            guard f.count == 4, let by = OffBy(rawValue: f[3]) else { return nil }
            return .turnedOff(camera: flag(f[1]), mic: flag(f[2]), by: by)
        default:
            return nil
        }
    }
}
