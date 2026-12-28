import ClocheEngine
import Foundation

/// What the apps call the device they run on, in what they tell the person.
#if os(macOS)
let thisDevice = "Mac"
#else
let thisDevice = "iPhone"
#endif

/// Where the guest is on the way in (rust/session `Step`).
enum Step: Int32, Sendable {
    case connecting = 0
    case knocking = 1
    case joining = 2
    case inRoom = 3
    /// A moderator sent this member back to the waiting room; it knocks again.
    case returned = 4
}

/// How a walk ended (rust/session `End`), with what the guest is told.
enum End: Int32, Sendable {
    case left = 0
    case notNow = 1
    case denied = 2
    case password = 3
    case incompatible = 4
    case expired = 10
    case noHost = 11
    case full = 12
    case inviteInvalid = 13
    case locked = 14
    case badInvite = 20
    case refused = 21
    case closed = 22
    case network = 23
    case local = 24
    case removed = 25
    case outOfStep = 26
    case media = 27
    case ended = 28
    case passRequired = 29
    case tokenInvalid = 30
    case tokenNotActive = 31
    case tokenExpired = 32
    case tokenLimit = 33
    case `internal` = 99

    static func of(_ code: Int32) -> End { End(rawValue: code) ?? .internal }

    var message: String {
        switch self {
        case .left: return "You left the room."
        case .notNow: return "The host can't let you in right now."
        case .denied: return "The host didn't let you in."
        case .password: return "This room needs its password. Ask the host for a new link."
        case .incompatible: return "The host's Cloche can't take this app yet."
        case .expired: return "Nobody answered in time."
        case .noHost: return "The host isn't in the room yet."
        case .full: return "The room is full."
        case .inviteInvalid: return "This invite no longer works. Ask the host for a new one."
        case .locked: return "The host has locked the room."
        case .badInvite: return "That isn't a Cloche invite link."
        case .refused: return "The room didn't check out, so Cloche didn't join it."
        case .closed: return "The room closed."
        case .network: return "Cloche couldn't reach the room. Check your connection."
        case .local: return "This \(thisDevice) couldn't make its keys for the room."
        case .removed: return "The host asked you to leave the room."
        case .outOfStep: return "Cloche lost its place in the room. Knock again to rejoin."
        case .media: return "The call's sound and picture stopped. Knock again to rejoin."
        case .ended: return "The meeting has ended."
        case .passRequired: return "Starting a room on this server needs a beta pass. Joining one never does."
        case .tokenInvalid: return "The server didn't take your Together pass, so no room opened."
        case .tokenNotActive: return "Your Together pass isn't valid yet. Check this \(thisDevice)'s date and time."
        case .tokenExpired: return "Your Together pass has expired. Try again for a new one."
        case .tokenLimit: return "You already have as many rooms open as your plan allows."
        case .internal: return "Something went wrong inside Cloche."
        }
    }

    var canKnockAgain: Bool {
        switch self {
        case .denied, .password, .incompatible, .inviteInvalid, .badInvite, .removed, .ended, .passRequired, .tokenLimit:
            return false
        default:
            return true
        }
    }
}

/// What `Door.say` did.
enum Said: Equatable {
    case sent(Int64)
    case tooBig
    case notInRoom
    /// The person it was for is not in the room.
    case gone
}

/// The host's answer to a knock (rust/session `Answer`).
enum Answer: Int32 {
    case letIn = 0, notNow = 1, deny = 2
}

/// A member's camera in the call: frames decoded so far, and the latest size.
struct Tile: Equatable, Identifiable {
    let member: String
    var frames: Int64
    let width: Int
    let height: Int
    var id: String { member }
}

/// The engine's free functions.
enum Engine {
    /// Takes a string the engine handed over, and frees it.
    static func take(_ p: UnsafeMutablePointer<CChar>?) -> String? {
        guard let p else { return nil }
        defer { cloche_string_free(p) }
        return String(cString: p)
    }

    static func selfCheck() -> Bool { cloche_self_check() }

    /// The encrypted two-member call inside this process. Blocks for a few seconds.
    static func mediaCheck() -> Bool { cloche_media_check() }

    static func isInvite(_ link: String) -> Bool { cloche_is_invite(link) }

    static func isRoomLink(_ link: String) -> Bool { cloche_is_room_link(link) }

    static func roomName(_ link: String) -> String { take(cloche_room_name(link)) ?? "" }

    static func withRoomName(_ link: String, _ name: String) -> String {
        take(cloche_with_room_name(link, name)) ?? link
    }

    static func cleanRoomName(_ name: String) -> String { take(cloche_clean_room_name(name)) ?? "" }

    /// The longest room name, as the web's field stops there.
    static let roomNameMax = 60

    /// Blocks on the network: off the main thread.
    static func roomMeta(_ link: String) -> Meta { Meta.parse(take(cloche_room_meta(link))) }
}

/// The walk's callbacks, held by the engine through an opaque context.
private final class Listener {
    let onStep: (Step) -> Void
    let onRoom: (RoomEvent) -> Void
    let onFile: (String, Int64, Data) -> Void

    init(onStep: @escaping (Step) -> Void, onRoom: @escaping (RoomEvent) -> Void, onFile: @escaping (String, Int64, Data) -> Void) {
        self.onStep = onStep
        self.onRoom = onRoom
        self.onFile = onFile
    }
}

private let stepCallback: ClocheStepFn = { context, code in
    guard let context, let step = Step(rawValue: code) else { return }
    Unmanaged<Listener>.fromOpaque(context).takeUnretainedValue().onStep(step)
}

private let roomCallback: ClocheRoomFn = { context, line in
    guard let context, let line, let event = RoomEvent.parse(String(cString: line)) else { return }
    Unmanaged<Listener>.fromOpaque(context).takeUnretainedValue().onRoom(event)
}

private let fileCallback: ClocheFileFn = { context, fid, at, bytes, len in
    guard let context, let fid else { return }
    let data = bytes.map { Data(bytes: $0, count: len) } ?? Data()
    Unmanaged<Listener>.fromOpaque(context).takeUnretainedValue().onFile(String(cString: fid), Int64(at), data)
}

/**
 One attempt to get into one room, on its own thread. `cancel` from any thread
 ends it; `onEnd` then runs on the walk's thread. The engine's handles are freed
 exactly once, after the walk returns. With `call`, the guest also joins the
 room's call with the microphone and speaker once let in, sees the room's
 cameras, and with `camera` sends `cameraFrame`'s images.
 */
final class Door: @unchecked Sendable {
    private let handle: OpaquePointer?
    let video: OpaquePointer?
    private let lock = NSLock()
    private var freed = false

    private init(handle: OpaquePointer?, video: OpaquePointer?) {
        self.handle = handle
        self.video = video
    }

    private func live<T>(_ fallback: T, _ body: (OpaquePointer) -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        guard !freed, let handle else { return fallback }
        return body(handle)
    }

    func cancel() { live(()) { cloche_door_cancel($0) } }

    /// Says `body` to the room, or to the member `to` alone.
    func say(_ body: String, to: String? = nil) -> Said {
        let id = live(Int64(-1)) { h in to.map { cloche_door_say_to(h, $0, body) } ?? cloche_door_say(h, body) }
        switch id {
        case -2: return .tooBig
        case -1: return .notInRoom
        case -3: return .gone
        default: return .sent(id)
        }
    }

    @discardableResult func raiseHand(_ raised: Bool) -> Bool { live(false) { cloche_door_hand($0, raised) } }

    @discardableResult func react(_ emoji: String) -> Bool { live(false) { cloche_door_react($0, emoji) } }

    func devices(camera: Bool, mic: Bool) { live(()) { cloche_door_devices($0, camera, mic) } }

    func tone(_ tone: SeatTone) { live(()) { cloche_door_tone($0, tone.rawValue) } }

    @discardableResult func answer(_ id: String, _ answer: Answer) -> Bool {
        live(false) { cloche_door_answer($0, id, answer.rawValue) }
    }

    @discardableResult func admitAll() -> Bool { live(false) { cloche_door_admit_all($0) } }

    @discardableResult func changeInvites(renew: Bool) -> Bool { live(false) { cloche_door_change_invites($0, renew) } }

    @discardableResult func askVerify() -> Bool { live(false) { cloche_door_ask_verify($0) } }

    @discardableResult func endForAll() -> Bool { live(false) { cloche_door_end_for_all($0) } }

    @discardableResult private func direct(_ action: String, op: String = "", target: String = "", enabled: Bool? = nil) -> Bool {
        let on: Int32 = enabled.map { $0 ? 1 : 0 } ?? -1
        return live(false) { cloche_door_direct($0, action, op, target, on) }
    }

    // The host's tools (app.js sendDirective and sendModeration). Each is false when not hosting;
    // a co-host has Rest their mic, Back to the door, See them out, guest share and chat, and the
    // cover. The server checks them.

    @discardableResult func spotlight(_ id: String, on: Bool) -> Bool { direct("spotlight", op: on ? "add" : "remove", target: id) }
    @discardableResult func clearSpotlight() -> Bool { direct("spotlight", op: "clear") }
    @discardableResult func mute(_ id: String) -> Bool { direct("mute_participant", target: id) }
    @discardableResult func muteAll() -> Bool { direct("mute_all") }
    @discardableResult func remove(_ id: String) -> Bool { direct("kick_participant", target: id) }
    @discardableResult func sendToWaiting(_ id: String) -> Bool { direct("send_to_waiting", target: id) }
    @discardableResult func cohost(_ id: String, on: Bool) -> Bool { direct(on ? "promote_cohost" : "demote_cohost", target: id) }
    @discardableResult func lock(_ on: Bool) -> Bool { direct("lock_room", enabled: on) }
    @discardableResult func guestShareOff(_ off: Bool) -> Bool { direct("disable_guest_share", enabled: off) }
    @discardableResult func guestChatOff(_ off: Bool) -> Bool { direct("disable_guest_chat", enabled: off) }
    @discardableResult func coverAll(_ on: Bool) -> Bool { direct("cover_all", enabled: on) }
    @discardableResult func letSpeak(_ id: String, on: Bool) -> Bool { direct("let_speak", target: id, enabled: on) }

    @discardableResult func setRules(_ rules: RoomRules) -> Bool {
        live(false) { cloche_door_set_rules($0, rules.camera.rawValue, rules.mic.rawValue) }
    }

    @discardableResult func doorNote(_ text: String) -> Bool { live(false) { cloche_door_note($0, text) } }

    func peepholePreview(_ on: Bool) { live(()) { cloche_door_peephole_preview($0, on) } }

    func peekImage(_ jpeg: Data?) {
        live(()) { h in
            guard let jpeg else { return cloche_door_peek_image(h, nil, 0) }
            jpeg.withUnsafeBytes { raw in
                cloche_door_peek_image(h, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
            }
        }
    }

    func setAway(_ away: Bool) { live(()) { cloche_door_set_away($0, away) } }

    func hearRoom(_ on: Bool) { live(()) { cloche_door_hear_room($0, on) } }

    func reduceNoise(_ on: Bool) { live(()) { cloche_door_reduce_noise($0, on) } }

    /// The call's mic and speaker (`name:` and a device's name on a Mac); empty for the default.
    func useAudioDevices(mic: String, speaker: String) { live(()) { cloche_door_audio_devices($0, mic, speaker) } }

    func framesOpened() -> UInt64 { live(0) { cloche_door_frames_opened($0) } }

    func micLevel() -> Double? {
        let level = live(-1.0) { cloche_door_mic_level($0) }
        return level >= 0 ? level : nil
    }

    func levels() -> [String: Double] {
        let text = live(nil as String?) { Engine.take(cloche_door_levels($0)) } ?? ""
        var out: [String: Double] = [:]
        for line in text.split(separator: "\n") {
            let f = line.split(separator: " ")
            if f.count == 2, let v = Double(f[1]) { out[String(f[0])] = v }
        }
        return out
    }

    // MARK: Files and capture

    /// Host: Screen Capture Deterrence for the room.
    @discardableResult func captureDeterrence(_ on: Bool) -> Bool { live(false) { cloche_door_capture_deterrence($0, on) } }

    /// Host of a paid room: meeting notes on or off for the room.
    @discardableResult func setNotes(_ on: Bool) -> Bool { live(false) { cloche_door_set_notes($0, on) } }

    /// Host: file sharing for the room.
    @discardableResult func fileShare(_ on: Bool) -> Bool { live(false) { cloche_door_file_share($0, on) } }

    /// Offers files (name and size each) to the room, or to `to` alone: their ids in order, or nil.
    func offerFiles(_ files: [(name: String, size: Int64)], to: String?) -> [String]? {
        let rows = files.map { $0.name.replacingOccurrences(of: RoomEvent.field, with: " ").replacingOccurrences(of: "\u{1E}", with: " ") + RoomEvent.field + String($0.size) }
            .joined(separator: "\u{1E}")
        let text = live(nil as String?) { Engine.take(cloche_door_file_offer($0, to ?? "", rows)) }
        return text.map { $0.split(separator: ",").map(String.init) }
    }

    @discardableResult func answerFile(_ id: String, accept: Bool) -> Bool { live(false) { cloche_door_file_answer($0, id, accept) } }
    @discardableResult func cancelFile(_ id: String) -> Bool { live(false) { cloche_door_file_cancel($0, id) } }
    @discardableResult func wroteFile(_ id: String, upto: Int64) -> Bool { live(false) { cloche_door_file_wrote($0, id, UInt64(max(0, upto))) } }
    @discardableResult func failFile(_ id: String) -> Bool { live(false) { cloche_door_file_fail($0, id) } }

    /// The bytes a `need` asked for.
    @discardableResult func pushFile(_ id: String, at: Int64, _ data: Data) -> Bool {
        live(false) { h in
            data.withUnsafeBytes { raw in
                cloche_door_file_push(h, id, UInt64(max(0, at)), raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
            }
        }
    }

    // MARK: Screen share

    /// Starts sharing this member's screen at `width` x `height`, with its sound when `sound`.
    @discardableResult func shareStart(width: Int, height: Int, sound: Bool) -> Bool {
        live(false) { h in video.map { cloche_door_share_start(h, $0, UInt32(width), UInt32(height), sound) } ?? false }
    }

    func shareStop() { live(()) { h in cloche_door_share_stop(h, video) } }

    /// One screen image (NV12) to send while sharing.
    func screenFrame(
        y: UnsafePointer<UInt8>, yLength: Int, yStride: Int,
        uv: UnsafePointer<UInt8>, uvLength: Int, uvStride: Int,
        width: Int, height: Int, timestampUs: Int64
    ) {
        live(()) { _ in
            guard let video else { return }
            cloche_video_screen_frame(video, y, yLength, yStride, uv, uvLength, uvStride, UInt32(width), UInt32(height), timestampUs)
        }
    }

    /// The samples `screenSound` takes at a time: 10 ms, 16-bit stereo, 48 kHz.
    static let soundFeed = Int(cloche_screen_sound_feed())

    /// 10 ms of the share's sound.
    func screenSound(_ samples: [Int16]) {
        live(()) { _ in
            guard let video, samples.count == Door.soundFeed else { return }
            samples.withUnsafeBufferPointer { cloche_video_screen_sound(video, $0.baseAddress, $0.count) }
        }
    }

    // MARK: Captions

    /// Live captions on or off: while on, each heard member's voice waits for `takeAudio`.
    func setCaptions(_ on: Bool) { live(()) { cloche_door_set_captions($0, on) } }

    /// This member's own voice for captions too (while the mic is on).
    func setOwnCaptions(_ on: Bool) { live(()) { cloche_door_set_own_captions($0, on) } }

    /// Moves `member`'s waiting voice (nil: this member's own) into `out`: (samples, rate).
    func takeAudio(_ member: String?, into out: inout [Int16]) -> (count: Int, rate: Int) {
        let cap = out.count
        return out.withUnsafeMutableBufferPointer { b in
            live((0, 0)) { h in
                var rate: UInt32 = 0
                let n: Int
                if let member {
                    n = cloche_door_take_audio(h, member, b.baseAddress, cap, &rate)
                } else {
                    n = cloche_door_take_audio(h, nil, b.baseAddress, cap, &rate)
                }
                return (n, Int(rate))
            }
        }
    }

    // MARK: Video

    /// One camera image (NV12) to send. The planes stay locked until this returns.
    func cameraFrame(
        y: UnsafePointer<UInt8>, yLength: Int, yStride: Int,
        uv: UnsafePointer<UInt8>, uvLength: Int, uvStride: Int,
        width: Int, height: Int, rotation: Int32, timestampUs: Int64
    ) {
        live(()) { _ in
            guard let video else { return }
            cloche_video_camera_frame(
                video, y, yLength, yStride, uv, uvLength, uvStride,
                UInt32(width), UInt32(height), rotation, timestampUs
            )
        }
    }

    func tiles() -> [Tile] {
        let text = live(nil as String?) { _ in video.flatMap { Engine.take(cloche_video_tiles($0)) } } ?? ""
        return text.split(separator: "\n").compactMap { line in
            let f = line.split(separator: " ")
            guard f.count == 4, let frames = Int64(f[1]), let w = Int(f[2]), let h = Int(f[3]) else { return nil }
            return Tile(member: String(f[0]), frames: frames, width: w, height: h)
        }
    }

    /// Keeps `member`'s latest frame for `picture` from now on, or lets it go.
    func show(_ member: String, _ shown: Bool) {
        live(()) { _ in
            if let video { cloche_video_show(video, member, shown) }
        }
    }

    /// `member`'s newest frame after `seen`, into `buffer` (grown as needed).
    func picture(_ member: String, after seen: UInt64, into buffer: inout [UInt8]) -> (width: Int, height: Int, degrees: Int, seq: UInt64)? {
        lock.lock()
        defer { lock.unlock() }
        guard !freed, let video else { return nil }
        var w: UInt32 = 0, h: UInt32 = 0, degrees: Int32 = 0, seq: UInt64 = 0
        var needed = buffer.withUnsafeMutableBytes { raw in
            cloche_video_frame(video, member, seen, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, &w, &h, &degrees, &seq)
        }
        if needed == 0 { return nil }
        if buffer.count < needed {
            buffer = [UInt8](repeating: 0, count: needed)
            needed = buffer.withUnsafeMutableBytes { raw in
                cloche_video_frame(video, member, seen, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, &w, &h, &degrees, &seq)
            }
        }
        guard needed > 0, seq > seen else { return nil }
        return (Int(w), Int(h), Int(degrees), seq)
    }

    // MARK: Opening

    /**
     Starts a walk on its own thread: a knock with `link`, or, with `host`, a new room on
     that server's origin. `onStep` and `onRoom` run on the walk's thread.
     */
    static func open(
        link: String,
        name: String,
        call: Bool,
        camera: Bool,
        cameraOn: Bool,
        micOn: Bool,
        quiet: Bool,
        host: String?,
        betaPass: String?,
        tone: SeatTone?,
        onStep: @escaping (Step) -> Void,
        onRoom: @escaping (RoomEvent) -> Void,
        onFile: @escaping (String, Int64, Data) -> Void = { _, _, _ in },
        onEnd: @escaping (End) -> Void
    ) -> Door {
        let video = call ? cloche_video_new(camera) : nil
        let door = Door(handle: cloche_door_new(), video: video)
        if host != nil, let betaPass { door.live(()) { cloche_door_beta_pass($0, betaPass) } }
        if let tone { door.tone(tone) }
        // Said on getting in, and what the call sends: without a call nothing is, so both are off.
        door.devices(camera: call && camera && cameraOn, mic: call && micOn)
        let listener = Listener(onStep: onStep, onRoom: onRoom, onFile: onFile)
        let thread = Thread {
            let context = Unmanaged.passRetained(listener).toOpaque()
            let code: Int32 = door.handle.map { (h: OpaquePointer) -> Int32 in
                switch (host, call) {
                case let (origin?, true): return cloche_door_host_call(h, origin, name, context, stepCallback, roomCallback, fileCallback, video, quiet)
                case let (origin?, false): return cloche_door_host(h, origin, name, context, stepCallback, roomCallback, fileCallback)
                case (nil, true): return cloche_door_enter_call(h, link, name, context, stepCallback, roomCallback, fileCallback, video, quiet)
                case (nil, false): return cloche_door_enter(h, link, name, context, stepCallback, roomCallback, fileCallback)
                }
            } ?? End.internal.rawValue
            Unmanaged<Listener>.fromOpaque(context).release()
            door.lock.lock()
            door.freed = true
            if let video { cloche_video_free(video) }
            cloche_door_free(door.handle)
            door.lock.unlock()
            onEnd(End.of(code))
        }
        thread.name = "cloche-door"
        // The engine's own runtime does the work; the walk only waits on it.
        thread.stackSize = 4 << 20
        thread.start()
        return door
    }
}
