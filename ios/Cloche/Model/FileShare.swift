import Foundation

// Files in the room, as Android's FileShare.kt and FileDesk.kt keep them: the offers in chat and
// what each person does with one. On iOS a file coming in is spooled to this app's own folder in
// its temporary directory until it is whole; Save then hands it to the share sheet (Save to Files,
// AirDrop, another app). Nothing is ever opened here, and everything goes with the room: the folder
// is emptied when the app starts and when the room ends. No name or byte is ever logged.

/// The most files one drop takes.
let dropMax = 20
let filesTurnedOff = "The host turned off file sharing"

enum FileStage: Equatable {
    /// Waiting for a yes: this person's, or for their own file someone else's.
    case offered
    /// Accepted here, and nothing of it has come yet.
    case waiting
    case moving
    /// Whole and checked, kept in this app's folder until it is saved or discarded.
    case held
    /// Over. The row's note says how.
    case over
}

/// One file's line on a card.
struct FileRow: Identifiable, Equatable {
    let id: String
    let name: String
    let size: Int64
    var stage = FileStage.offered
    var done: Int64 = 0
    /// For this person's own file, how many said yes.
    var accepted = 0
    var paused = false
    var note = ""
    /// This person's own file reached someone. Another may still accept it.
    var wasSent = false
}

/// One offer in a chat thread: a file, or a drop of several. Memory only, for the meeting.
struct FileCard: Identifiable, Equatable {
    let key: String
    let from: String
    let mine: Bool
    /// How many files the offer has; a drop's lines arrive one by one.
    let count: Int
    var rows: [FileRow] = []
    /// What this person answered; nil until they have. It holds for a drop's later lines.
    var answer: Bool?
    /// Why it didn't go out; empty otherwise.
    var note = ""
    var id: String { key }
    var canAnswer: Bool { !mine && answer == nil && rows.contains { $0.stage == .offered } }
}

/// A file picked to send: its name, its size and where to read it.
struct Picked {
    let name: String
    let size: Int64
    let url: URL
}

/// The bytes of the files on their way out and in, read and written one step at a time on its
/// own queue.
final class FileDesk: @unchecked Sendable {
    private struct Job {
        let size: Int64
        var source: FileHandle?
        var sourceURL: URL?
        var spool: FileHandle?
        var part: URL?
    }

    private let queue = DispatchQueue(label: "cloche-files")
    private var jobs: [String: Job] = [:]
    let dir: URL

    init() {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("transfers", isDirectory: true)
        let dir = dir
        queue.async {
            try? FileManager.default.removeItem(at: dir)
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
    }

    /// This member's own file, to read from until `drop`.
    func lend(_ id: String, _ picked: Picked, failed: @escaping () -> Void) {
        queue.async {
            guard let handle = try? FileHandle(forReadingFrom: picked.url) else { return failed() }
            self.jobs[id] = Job(size: picked.size, source: handle, sourceURL: picked.url)
        }
    }

    /// A file coming in, spooled to this app's own folder.
    func spool(_ id: String, size: Int64, failed: @escaping () -> Void) {
        queue.async {
            let part = self.dir.appendingPathComponent(id.replacingOccurrences(of: "/", with: "_"))
            guard FileManager.default.createFile(atPath: part.path, contents: nil),
                  let handle = try? FileHandle(forWritingTo: part) else { return failed() }
            self.jobs[id] = Job(size: size, spool: handle, part: part)
        }
    }

    func read(_ id: String, at: Int64, len: Int, push: @escaping (Data) -> Void, failed: @escaping () -> Void) {
        queue.async {
            guard let source = self.jobs[id]?.source else { return }
            do {
                try source.seek(toOffset: UInt64(at))
                let data = try source.read(upToCount: len) ?? Data()
                guard data.count == len else { return failed() }
                push(data)
            } catch {
                failed()
            }
        }
    }

    /// Puts a chunk in its place. More than the offered size ends the transfer.
    func write(_ id: String, at: Int64, _ bytes: Data, wrote: @escaping (Int64) -> Void, failed: @escaping () -> Void) {
        queue.async {
            guard let job = self.jobs[id], let spool = job.spool else { return }
            guard at >= 0, Int64(bytes.count) <= job.size - at else { return failed() }
            do {
                try spool.seek(toOffset: UInt64(at))
                try spool.write(contentsOf: bytes)
                wrote(at + Int64(bytes.count))
            } catch {
                failed()
            }
        }
    }

    /// The whole file, under a safe copy of its name, for the share sheet; nil if it couldn't be.
    func ready(_ id: String, name: String, done: @escaping (URL?) -> Void) {
        queue.async {
            guard let job = self.jobs[id], let part = job.part else { return done(nil) }
            try? job.spool?.synchronize()
            let folder = self.dir.appendingPathComponent("ready-" + UUID().uuidString, isDirectory: true)
            let named = folder.appendingPathComponent(SafeName.of(name))
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try FileManager.default.copyItem(at: part, to: named)
                done(named)
            } catch {
                done(nil)
            }
        }
    }

    /// Lets go of a file: a spooled one is deleted.
    func drop(_ id: String) {
        queue.async {
            if let job = self.jobs.removeValue(forKey: id) { self.end(job) }
        }
    }

    /// The room is over: lets go of every file, and empties the folder.
    func dropAll() {
        queue.async {
            self.jobs.values.forEach(self.end)
            self.jobs.removeAll()
            try? FileManager.default.removeItem(at: self.dir)
            try? FileManager.default.createDirectory(at: self.dir, withIntermediateDirectories: true)
        }
    }

    private func end(_ job: Job) {
        try? job.source?.close()
        job.sourceURL?.stopAccessingSecurityScopedResource()
        try? job.spool?.close()
        if let part = job.part { try? FileManager.default.removeItem(at: part) }
    }
}

/// The name a received file is saved under: one plain file, never a path or a hidden file, and
/// short enough for any filesystem.
enum SafeName {
    private static let maxBytes = 200
    private static let maxExtension = 20
    private static let refused = Set("<>:\"|?*/\\\u{FFFD}")

    static func of(_ shown: String) -> String {
        var name = trim(String(shown.map { $0.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) } || refused.contains($0) ? "_" : $0 }))
        if name.utf8.count > maxBytes {
            var ending = ""
            if let dot = name.lastIndex(of: "."), dot > name.startIndex { ending = String(name[dot...]) }
            if ending.utf8.count > maxExtension { ending = "" }
            let stem = String(name.dropLast(ending.count))
            name = trim(cut(stem, maxBytes - ending.utf8.count) + ending)
        }
        return name.isEmpty ? "file" : name
    }

    private static func trim(_ s: String) -> String {
        var t = Substring(s)
        while let f = t.first, f == " " || f == "." { t = t.dropFirst() }
        while let l = t.last, l == " " || l == "." { t = t.dropLast() }
        return String(t)
    }

    private static func cut(_ text: String, _ bytes: Int) -> String {
        var left = bytes
        var out = ""
        for c in text {
            let w = String(c).utf8.count
            if w > left { break }
            left -= w
            out.append(c)
        }
        return out
    }
}

/// Why files did not go out; `max` is the room's limit for one, in bytes.
func fileProblem(_ why: FileProblem, max: Int64) -> String {
    "Not sent. " + {
        switch why {
        case .blocked: return "File sharing is off."
        case .noOne: return "There’s nobody here to send it to."
        case .oneAtATime: return "One file at a time here."
        case .tooMany: return "20 files at a time is the most."
        case .tooBig: return "Files can be up to \(sizeWords(max)) here."
        case .dropTooBig: return "Together they’re over 500 MB."
        case .waiting: return "Wait for an answer to what you’ve already offered."
        case .failed: return "It couldn’t be read."
        }
    }()
}

/// "4 MB", counting 1,048,576 bytes to the MB.
func sizeWords(_ bytes: Int64) -> String {
    if bytes < 1024 { return bytes == 1 ? "1 byte" : "\(bytes) bytes" }
    let units = ["KB", "MB", "GB"]
    var value = Double(bytes) / 1024
    var unit = 0
    func shown() -> Double { unit == 0 ? value.rounded() : (value * 10).rounded() / 10 }
    while shown() >= 1024 && unit < units.count - 1 {
        value /= 1024
        unit += 1
    }
    let n = shown()
    return (n == n.rounded() ? String(Int64(n)) : String(n)) + " " + units[unit]
}

/// One file's line under its name.
func fileDetail(_ row: FileRow, mine: Bool) -> String {
    let size = sizeWords(row.size)
    let amount = "\(sizeWords(row.done)) of \(size)"
    switch row.stage {
    case .offered: return mine ? "\(size) · Waiting for a yes" : size
    case .waiting: return "\(size) · Starting"
    case .moving:
        if row.paused { return "\(amount) · Paused for a while" }
        return row.accepted > 1 ? "\(amount) · To \(row.accepted) people" : amount
    case .held: return "\(size) · Not saved yet"
    case .over: return row.note.isEmpty ? size : "\(size) · \(row.note)"
    }
}

/**
 The files of one visit: the cards the chat shows and how file sharing stands. Main actor only;
 the desk's answers come back to it.
 */
@MainActor
final class FileShare: ObservableObject {
    @Published private(set) var room: (block: FileBlock?, on: Bool, canSet: Bool)?
    @Published private(set) var cards: [String: FileCard] = [:]
    /// A file ready for the share sheet, after Save.
    @Published var ready: (id: String, url: URL)?

    private let desk = FileDesk()
    /// The card of every file still on its way, held or on offer, by its id.
    private var live: [String: String] = [:]
    var door: () -> Door?
    /// A new card from `from` (a member id; empty for this member's own).
    var onCard: (_ key: String, _ from: String, _ direct: Bool) -> Void = { _, _, _ in }
    /// News to show: an offer, an arrival, a failure.
    var news: (String) -> Void = { _ in }
    var nameOf: (String) -> String = { _ in guestWord }

    init(door: @escaping () -> Door?) {
        self.door = door
    }

    var canSend: Bool { room.map { $0.block == nil } ?? false }

    func on(_ e: FileEvent) {
        switch e {
        case let .room(block, on, canSet):
            let was = room
            room = (block, on, canSet)
            if was?.on == true, !on, !canSet { news(filesTurnedOff) }
        case let .offer(id, from, fromName, direct, name, size, drop):
            offered(id: id, from: from, fromName: fromName, direct: direct, name: name, size: size, drop: drop)
        case let .need(id, at, len):
            desk.read(id, at: at, len: len, push: { data in Task { @MainActor in self.door()?.pushFile(id, at: at, data) } },
                      failed: { Task { @MainActor in self.door()?.failFile(id) } })
        case let .notOffered(ids, why, max):
            for id in ids {
                guard let card = live[id] else { continue }
                update(card) { $0.note = fileProblem(why, max: max) }
                row(id) { $0.stage = .over; $0.note = "" }
                letGo(id)
            }
        case let .progress(id, done, accepted, arrived, paused):
            _ = arrived
            progress(id, done: done, accepted: accepted, paused: paused)
        case .received(let id):
            guard case let (_, r)? = find(id) else { return }
            row(id) { $0.stage = .held }
            news("\(r.name) received")
        case let .sent(id, arrived):
            guard case let (_, r)? = find(id) else { return }
            row(id) { $0.stage = .over; $0.note = arrived > 1 ? "Sent to \(arrived) people" : "Sent"; $0.wasSent = true }
            news("\(r.name) sent")
        case let .dropped(id, by):
            if case let (_, r)? = find(id) { news("\(nameOf(by)) cancelled \(r.name)") }
        case let .failed(id, off):
            guard case let (c, r)? = find(id) else { return }
            over(id, c.mine ? "Couldn’t be sent" : "Didn’t arrive")
            if !off { news(c.mine ? "\(r.name) couldn’t be sent" : "\(r.name) didn’t arrive") }
        case let .cancelled(id, bySender):
            guard case let (c, r)? = find(id) else { return }
            let theirs = bySender && !c.mine
            over(id, theirs ? "\(c.from) cancelled" : "Cancelled")
            if theirs { news("\(c.from) cancelled \(r.name)") }
        case .expired(let id):
            if case let (c, _)? = find(id) { over(id, c.mine ? "Nobody accepted it" : "No longer offered") }
        case .withdrawn(let id):
            over(id, "No longer offered")
        case .closed(let id):
            if case let (_, r)? = find(id), r.stage != .over { row(id) { $0.stage = .over; $0.note = "Couldn’t be sent" } }
            letGo(id)
        }
    }

    /// A file's bytes, as the walk brings them.
    nonisolated func chunk(_ id: String, at: Int64, _ bytes: Data, door: Door?) {
        desk.write(id, at: at, bytes, wrote: { upto in door?.wroteFile(id, upto: upto) }, failed: { door?.failFile(id) })
    }

    func accept(_ key: String) {
        guard let card = cards[key], card.canAnswer else { return }
        update(key) { $0.answer = true; $0.note = "" }
        for r in card.rows where r.stage == .offered { receive(r) }
    }

    func decline(_ key: String) {
        guard let card = cards[key], card.canAnswer else { return }
        update(key) { $0.answer = false }
        for r in card.rows where r.stage == .offered { decline1(r.id) }
    }

    func cancel(_ id: String) {
        guard case let (c, r)? = find(id) else { return }
        if r.stage == .waiting || r.stage == .moving || (c.mine && r.stage == .offered) { door()?.cancelFile(id) }
    }

    func discard(_ id: String) {
        if find(id)?.1.stage == .held { over(id, "Discarded") }
    }

    /// Save: the whole file for the share sheet.
    func save(_ id: String) {
        guard case let (_, r)? = find(id), r.stage == .held else { return }
        desk.ready(id, name: r.name) { url in
            Task { @MainActor in
                if let url { self.ready = (id, url) } else { self.update(self.live[id] ?? "") { $0.note = "It couldn’t be saved. Try again." } }
            }
        }
    }

    /// The share sheet closed: saved where the person put it, or not.
    func saved(_ id: String, _ done: Bool) {
        ready = nil
        if done { over(id, "Saved") }
    }

    /// This member's own offer: `ids` in `files`' order, or none when the room took nothing.
    func sending(_ files: [Picked], ids: [String]?, thread: String) {
        guard let ids, ids.count == files.count, let key = ids.first else {
            files.forEach { $0.url.stopAccessingSecurityScopedResource() }
            refused(fileProblem(.failed, max: 0))
            return
        }
        for (f, id) in zip(files, ids) {
            live[id] = key
            desk.lend(id, f) { Task { @MainActor in self.door()?.failFile(id) } }
        }
        put(FileCard(key: key, from: "You", mine: true, count: files.count, rows: zip(files, ids).map { FileRow(id: $1, name: $0.name, size: $0.size) }))
        onCard(key, "", false)
    }

    /// Files picked that never became an offer: a card that says why.
    func refused(_ note: String) {
        let key = "refused:\(cards.count)"
        put(FileCard(key: key, from: "You", mine: true, count: 0, note: note))
        onCard(key, "", false)
    }

    /// The line dropped and the call with it: what was moving is lost. A file received stays.
    func lose() {
        room = nil
        for id in Array(live.keys) {
            guard case let (c, r)? = find(id) else { continue }
            if r.stage == .held { continue }
            if r.stage != .over {
                let note = c.mine ? "Couldn’t be sent" : r.stage == .offered ? "No longer offered" : "Didn’t arrive"
                row(id) { $0.stage = .over; $0.note = note }
            }
            letGo(id)
        }
    }

    /// Out of the room: every file kept is deleted.
    func forget() {
        live.removeAll()
        desk.dropAll()
        room = nil
        cards = [:]
        ready = nil
    }

    private func offered(id: String, from: String, fromName: String?, direct: Bool, name: String, size: Int64, drop: Drop?) {
        let who = fromName ?? guestWord
        let key = "\(from)/\(drop?.id ?? id)"
        let count = drop?.count ?? 1
        if cards[key] == nil {
            put(FileCard(key: key, from: who, mine: false, count: count))
            onCard(key, from, direct)
            news(count > 1 ? "\(who) wants to send you \(count) files" : "\(who) wants to send you \(name), \(sizeWords(size))")
        }
        live[id] = key
        let r = FileRow(id: id, name: name, size: size)
        update(key) { $0.rows.append(r) }
        switch cards[key]?.answer {
        case false?: decline1(id)
        case true?: receive(r)
        default: break
        }
    }

    private func receive(_ r: FileRow) {
        desk.spool(r.id, size: r.size) { Task { @MainActor in self.door()?.failFile(r.id) } }
        row(r.id) { $0.stage = .waiting }
        door()?.answerFile(r.id, accept: true)
    }

    private func decline1(_ id: String) {
        door()?.answerFile(id, accept: false)
        over(id, "Declined")
    }

    private func progress(_ id: String, done: Int64, accepted: Int, paused: Bool) {
        guard case let (c, r)? = find(id), r.stage != .held else { return }
        // The last word on a file can follow its end; only someone new saying yes starts it again.
        let again = r.wasSent ? done < r.size : accepted > r.accepted
        row(id) {
            if $0.stage == .over && !(c.mine && again) {
                $0.accepted = accepted
            } else {
                $0.accepted = accepted
                $0.paused = paused
                $0.done = done
                $0.stage = .moving
            }
        }
    }

    /// A file is over. One from someone else goes at once; this person's own may yet be accepted by another.
    private func over(_ id: String, _ note: String) {
        guard case let (c, _)? = find(id) else { return }
        row(id) { $0.stage = .over; $0.note = note }
        if !c.mine { letGo(id) }
    }

    private func letGo(_ id: String) {
        live.removeValue(forKey: id)
        desk.drop(id)
    }

    private func put(_ card: FileCard) { cards[card.key] = card }

    private func update(_ key: String, _ change: (inout FileCard) -> Void) {
        guard var c = cards[key] else { return }
        change(&c)
        cards[key] = c
    }

    private func find(_ id: String) -> (FileCard, FileRow)? {
        guard let key = live[id], let card = cards[key], let r = card.rows.first(where: { $0.id == id }) else { return nil }
        return (card, r)
    }

    private func row(_ id: String, _ change: (inout FileRow) -> Void) {
        guard let key = live[id] else { return }
        update(key) { c in
            if let i = c.rows.firstIndex(where: { $0.id == id }) { change(&c.rows[i]) }
        }
    }
}
