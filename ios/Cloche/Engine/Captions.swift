import AVFoundation
import Speech

/// One caption: who said it and what. Memory only: never logged or stored.
struct CaptionLine: Identifiable, Equatable {
    let id: Int
    let who: String
    var text: String
    var done: Bool
}

/// Live captions, made on this device and free for everyone. Each member's voice comes from
/// the engine (`Door.takeAudio`), and your own from the call's mic while it is on, and goes to
/// Apple's speech recogniser with on-device recognition required, so no sound leaves the phone.
/// Where on-device recognition isn't there for the language, captions say so and stay off.
/// The words live in `lines` only, and are wiped when captions turn off or the call ends.
@MainActor
final class Captions: ObservableObject {
    @Published private(set) var on = false
    @Published private(set) var lines: [CaptionLine] = []
    @Published private(set) var problem: String?

    var door: () -> Door? = { nil }
    /// The others in the room: id and the name shown.
    var members: () -> [(id: String, name: String)] = { [] }

    private static let kept = 200
    private var recognizer: SFSpeechRecognizer?
    private var heard: [String: Listening] = [:]
    private var loop: Task<Void, Never>?
    private var buffer = [Int16](repeating: 0, count: 96_000)
    private var next = 0

    private final class Listening {
        let who: String
        let request = SFSpeechAudioBufferRecognitionRequest()
        var task: SFSpeechRecognitionTask?
        var line: Int?
        var started = Date()
        var changed = Date()
        init(who: String) { self.who = who }
    }

    func toggle() { on ? stop() : start() }

    #if DEBUG
    /// Captions to photograph in CI.
    func demo(_ shown: [(String, String)]) {
        on = true
        lines = shown.enumerated().map { CaptionLine(id: $0.offset, who: $0.element.0, text: $0.element.1, done: true) }
    }
    #endif

    func start() {
        guard !on else { return }
        on = true
        problem = nil
        SFSpeechRecognizer.requestAuthorization { status in
            Task { @MainActor [weak self] in self?.authorized(status) }
        }
    }

    func stop() {
        on = false
        loop?.cancel()
        loop = nil
        for l in heard.values { end(l) }
        heard = [:]
        lines = []
        recognizer = nil
        if let d = door() {
            d.setOwnCaptions(false)
            d.setCaptions(false)
        }
    }

    private func authorized(_ status: SFSpeechRecognizerAuthorizationStatus) {
        guard on else { return }
        guard status == .authorized else {
            stop()
            problem = "Captions need Speech Recognition, which is off for Cloche in Settings."
            return
        }
        let r = SFSpeechRecognizer(locale: Locale.current) ?? SFSpeechRecognizer(locale: Locale(identifier: "en-US"))
        guard let r, r.supportsOnDeviceRecognition else {
            stop()
            problem = "This \(thisDevice) can’t make captions on the device in your language, and Cloche doesn’t send the room’s sound anywhere."
            return
        }
        recognizer = r
        door()?.setCaptions(true)
        door()?.setOwnCaptions(true)
        loop = Task { [weak self] in
            while !Task.isCancelled {
                self?.pull()
                try? await Task.sleep(nanoseconds: 100_000_000)
            }
        }
    }

    private func pull() {
        guard on, let door = door(), let recognizer else { return }
        var who: [(String?, String)] = members().map { ($0.id, $0.name) }
        who.append((nil, "You"))
        let now = Date()
        for (id, name) in who {
            let key = id ?? ""
            let (n, rate) = door.takeAudio(id, into: &buffer)
            if n > 0, rate > 0 { feed(key, name, n, Double(rate), recognizer) }
            // A pause ends the line; Apple's recogniser also stops a request after a minute.
            if let l = heard[key], now.timeIntervalSince(l.changed) > 2 || now.timeIntervalSince(l.started) > 50 {
                heard[key] = nil
                end(l)
            }
        }
        let gone = Set(heard.keys).subtracting(who.map { $0.0 ?? "" })
        for key in gone {
            if let l = heard.removeValue(forKey: key) { end(l) }
        }
    }

    private func feed(_ key: String, _ name: String, _ n: Int, _ rate: Double, _ recognizer: SFSpeechRecognizer) {
        guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: 1, interleaved: false),
              let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(n)),
              let ch = pcm.floatChannelData?[0] else { return }
        pcm.frameLength = AVAudioFrameCount(n)
        for i in 0..<n {
            ch[i] = Float(buffer[i]) / 32768
            buffer[i] = 0
        }
        let l = heard[key] ?? begin(key, name, recognizer)
        l.request.append(pcm)
    }

    private func begin(_ key: String, _ name: String, _ recognizer: SFSpeechRecognizer) -> Listening {
        let l = Listening(who: name)
        l.request.requiresOnDeviceRecognition = true
        l.request.shouldReportPartialResults = true
        l.request.addsPunctuation = true
        l.task = recognizer.recognitionTask(with: l.request) { result, error in
            let text = result?.bestTranscription.formattedString
            let final = result?.isFinal ?? (error != nil)
            Task { @MainActor [weak self] in self?.said(l, text, final) }
        }
        heard[key] = l
        return l
    }

    private func said(_ l: Listening, _ text: String?, _ final: Bool) {
        guard on else { return }
        if let text, !text.isEmpty {
            if let id = l.line, let i = lines.firstIndex(where: { $0.id == id }) {
                if lines[i].text != text {
                    lines[i].text = text
                    l.changed = Date()
                }
            } else {
                next += 1
                l.line = next
                l.changed = Date()
                lines.append(CaptionLine(id: next, who: l.who, text: text, done: false))
                if lines.count > Self.kept { lines.removeFirst(lines.count - Self.kept) }
            }
        }
        if final {
            if let id = l.line, let i = lines.firstIndex(where: { $0.id == id }) { lines[i].done = true }
            l.task = nil
        }
    }

    private func end(_ l: Listening) {
        l.request.endAudio()
        if let id = l.line, let i = lines.firstIndex(where: { $0.id == id }) { lines[i].done = true }
    }
}
