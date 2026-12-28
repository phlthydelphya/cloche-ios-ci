import Foundation

// The same checks as the iOS app's (ios/Cloche/Model/CallModel.swift), kept apart from its
// iPhone-only model. Change both together.

let defaultHostOrigin = "https://getcloche.app"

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

/// What the walk tells the person while it runs.
func stepText(_ step: Step, hosting: Bool) -> String {
    switch step {
    case .connecting: return hosting ? "Opening your room…" : "Finding the room…"
    case .knocking: return "You knocked. The host sees your name and decides when to let you in."
    case .joining: return "You're let in. Getting the room's keys…"
    case .inRoom: return "You're in."
    case .returned: return "The host moved you to the waiting room. Chat from before you stepped out isn't kept."
    }
}

/// What a person with no name is called, as on iOS and Android.
let guestWord = "Guest"
func shownName(_ p: Person) -> String { p.name ?? guestWord }

/// The chat thread for the whole room; a direct thread is the other person's id.
let roomThread = "room"

/// What a film or share says when the call isn't up, as on iOS (ScreenIn.swift there).
let shareNoCall = "Your screen wasn't shared: the call isn't connected yet."

/// The languages captions can be translated into, as on iOS.
let captionLanguages = ["ar", "zh-Hans", "nl", "en", "fr", "de", "hi", "id", "it", "ja", "ko", "pl", "pt", "ru", "es", "th", "tr", "uk", "vi"]
