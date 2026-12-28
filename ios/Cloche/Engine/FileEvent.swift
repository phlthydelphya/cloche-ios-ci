import Foundation

/// Why nobody can send a file here now (rust/session `FileBlock`).
enum FileBlock: String, Sendable {
    case fips, oldServer = "old-server", notHeard = "not-heard", off, guestChat = "guest-chat"
}

/// Why the files offered did not go out (rust/session `FileProblem`).
enum FileProblem: String, Sendable {
    case blocked, noOne = "no-one", oneAtATime = "one-at-a-time", tooMany = "too-many"
    case tooBig = "too-big", dropTooBig = "drop-too-big", waiting, failed
}

/// Several files offered at once: the drop's id, this file's index from 0, and its count.
struct Drop: Equatable, Sendable {
    let id: String
    let index: Int
    let count: Int
}

/**
 What happens to files (rust/session `FileEvent`), read from the `file` lines that rust/android's
 room.rs writes, as Android's FileEvent.kt reads them; change them together. A file's bytes come
 apart, through the walk's file callback.
 */
enum FileEvent: Equatable, Sendable {
    /// Whether this member can send a file (`block` nil), whether the host has sharing on, and
    /// whether this member may switch it.
    case room(block: FileBlock?, on: Bool, canSet: Bool)
    /// None of these went out. `max` is the room's limit for one file, for `.tooBig`.
    case notOffered(ids: [String], why: FileProblem, max: Int64)
    /// Someone offers a file; `name` is cleaned by the engine, and still a stranger's.
    case offer(id: String, from: String, fromName: String?, direct: Bool, name: String, size: Int64, drop: Drop?)
    /// Read `len` bytes at `at` of this member's file and push them.
    case need(id: String, at: Int64, len: Int)
    case progress(id: String, done: Int64, accepted: Int, arrived: Int, paused: Bool)
    /// The file is whole, checked and written.
    case received(id: String)
    case sent(id: String, arrived: Int)
    /// `by`, who had accepted this member's file, cancelled it.
    case dropped(id: String, by: String)
    /// It didn't arrive, or couldn't be sent. `off`: because the host turned sharing off.
    case failed(id: String, off: Bool)
    case cancelled(id: String, bySender: Bool)
    case expired(id: String)
    case withdrawn(id: String)
    /// No one else can have this member's file.
    case closed(id: String)

    /// The fields after `file`; nil for a line this build does not know.
    static func parse(_ f: [String]) -> FileEvent? {
        func at(_ i: Int) -> String? { i < f.count ? f[i] : nil }
        func id() -> String? { at(1).flatMap { $0.isEmpty ? nil : $0 } }
        func long(_ i: Int) -> Int64? { at(i).flatMap { Int64($0) }.flatMap { $0 >= 0 ? $0 : nil } }
        func int(_ i: Int) -> Int? { at(i).flatMap { Int($0) }.flatMap { $0 >= 0 ? $0 : nil } }
        func flag(_ i: Int) -> Bool { at(i) == "1" }
        switch f.first {
        case "room":
            guard f.count == 4 else { return nil }
            return .room(block: FileBlock(rawValue: f[1]), on: flag(2), canSet: flag(3))
        case "not-offered":
            guard f.count == 4, let why = FileProblem(rawValue: f[1]), let max = long(2) else { return nil }
            return .notOffered(ids: f[3].split(separator: ",").map(String.init), why: why, max: max)
        case "offer":
            guard f.count == 10, let id = id(), let size = long(6), let index = int(8), let count = int(9) else { return nil }
            let drop = f[7].isEmpty ? nil : Drop(id: f[7], index: index, count: count)
            return .offer(id: id, from: f[2], fromName: f[3].isEmpty ? nil : f[3], direct: flag(4), name: f[5], size: size, drop: drop)
        case "need":
            guard let id = id(), let at = long(2), let len = int(3) else { return nil }
            return .need(id: id, at: at, len: len)
        case "progress":
            guard let id = id(), let done = long(2), let accepted = int(3), let arrived = int(4) else { return nil }
            return .progress(id: id, done: done, accepted: accepted, arrived: arrived, paused: flag(5))
        case "received": return id().map { .received(id: $0) }
        case "sent":
            guard let id = id(), let arrived = int(2) else { return nil }
            return .sent(id: id, arrived: arrived)
        case "dropped":
            guard let id = id(), let by = at(2) else { return nil }
            return .dropped(id: id, by: by)
        case "failed": return id().map { .failed(id: $0, off: at(2) == "off") }
        case "cancelled": return id().map { .cancelled(id: $0, bySender: flag(2)) }
        case "expired": return id().map { .expired(id: $0) }
        case "withdrawn": return id().map { .withdrawn(id: $0) }
        case "closed": return id().map { .closed(id: $0) }
        default: return nil
        }
    }
}
