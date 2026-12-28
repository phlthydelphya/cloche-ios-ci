import Foundation
#if canImport(FoundationModels)
import FoundationModels
#endif

/// Something someone said they or someone else would do.
struct NoteTask: Identifiable, Equatable {
    let id = UUID()
    let who: String
    let task: String
    let quote: String
    /// The quote is in the transcript word for word.
    let quoteFound: Bool
}

/// A call's meeting notes, shown once when the call ends and then gone.
struct MeetingNotes: Equatable {
    var points: [String]
    var tasks: [NoteTask]
    /// Part of the call isn't in them.
    var partial: Bool
}

/// Meeting notes, made on this device by Apple's on-device model, from the captions' finished
/// lines. As on Linux: only in a paid room, only while the host has them on, and only if this
/// person wants them; the words live in memory, are handed to the model and wiped, and the
/// notes are shown once. Nothing is sent anywhere.
enum NoteMaker {
    /// The model is on this device and ready.
    static var available: Bool {
        #if canImport(FoundationModels)
        if #available(iOS 26.0, macOS 26.0, *) { return SystemLanguageModel.default.isAvailable }
        #endif
        return false
    }

    /// Why notes can't be made here, in words.
    static var unavailable: String {
        "Meeting notes need Apple Intelligence, on \(thisDevice == "Mac" ? "a Mac" : "an iPhone") that has it, turned on in Settings."
    }

    /// The most transcript one round reads, in characters.
    static let part = 6000
    /// Never more rounds than this; a longer call's start is left out, and the notes say so.
    static let rounds = 4

    /// The transcript in parts of at most `part` characters, the last `rounds` of them.
    static func parts(_ lines: [String]) -> (parts: [String], partial: Bool) {
        var parts: [String] = []
        var now = ""
        for line in lines {
            if !now.isEmpty, now.count + line.count + 1 > part {
                parts.append(now)
                now = ""
            }
            now += now.isEmpty ? line : "\n" + line
        }
        if !now.isEmpty { parts.append(now) }
        if parts.count > rounds { return (Array(parts.suffix(rounds)), true) }
        return (parts, false)
    }

    static func make(_ lines: [String]) async -> MeetingNotes? {
        guard !lines.isEmpty else { return nil }
        #if canImport(FoundationModels)
        if #available(iOS 26.0, macOS 26.0, *), available {
            return try? await generate(lines)
        }
        #endif
        return nil
    }

    #if canImport(FoundationModels)
    @available(iOS 26.0, macOS 26.0, *)
    @Generable
    struct Drafted {
        @Guide(description: "The main points of the meeting, each one short sentence.")
        var points: [String]
        @Guide(description: "Things someone said they or someone else would do.")
        var tasks: [DraftedTask]
    }

    @available(iOS 26.0, macOS 26.0, *)
    @Generable
    struct DraftedTask {
        @Guide(description: "Who will do it, as the transcript says, or Someone when it is unclear.")
        var who: String
        var task: String
        @Guide(description: "The words in the transcript where it was said.")
        var quote: String
    }

    @available(iOS 26.0, macOS 26.0, *)
    private static func generate(_ lines: [String]) async throws -> MeetingNotes {
        let (parts, cut) = parts(lines)
        let whole = lines.joined(separator: "\n")
        var points: [String] = []
        var tasks: [NoteTask] = []
        for p in parts {
            let session = LanguageModelSession(instructions: "You write short meeting notes. Use only what the transcript says. Don't add anything and don't repeat yourself.")
            let lead = parts.count == 1 ? "Below is a meeting transcript." : "Below is part of a meeting transcript."
            let r = try await session.respond(to: "\(lead)\n\n\(p)", generating: Drafted.self)
            points += r.content.points
            tasks += r.content.tasks.map {
                NoteTask(who: $0.who, task: $0.task, quote: $0.quote, quoteFound: !$0.quote.isEmpty && whole.contains($0.quote))
            }
        }
        if parts.count > 1, !points.isEmpty {
            let session = LanguageModelSession(instructions: "You put notes together. Use only what the notes say. Don't add anything and don't repeat yourself.")
            let r = try await session.respond(
                to: "Below are notes on the parts of one meeting, in order, one to a line. Put them together into one short list.\n\n" + points.joined(separator: "\n"),
                generating: Drafted.self
            )
            points = r.content.points
        }
        return MeetingNotes(points: points, tasks: tasks, partial: cut)
    }
    #endif
}
