import AVFoundation
import SwiftUI

/// One start-up check's circle: faint while it runs, then full, or a cross.
private enum Gate: Equatable { case waiting, running, passed, failed }

/// The words of the start-up checks, and how each came out.
struct StartupChecks {
    enum Reach { case reached, slow, unreached }

    /// The engine's crypto known answers, an MLS group of one and the session layer.
    static func encryption() async -> Bool {
        await Task.detached { Engine.selfCheck() }.value
    }

    /// One HEAD to the server rooms are opened on, for at most 5 seconds.
    static func reach(_ origin: String) async -> Reach {
        guard let url = URL(string: origin) else { return .unreached }
        var request = URLRequest(url: url, timeoutInterval: 5)
        request.httpMethod = "HEAD"
        do {
            let (_, response) = try await URLSession.shared.data(for: request)
            return (response as? HTTPURLResponse) != nil ? .reached : .unreached
        } catch let error as URLError where error.code == .timedOut {
            return .slow
        } catch {
            return .unreached
        }
    }

    /// The camera and microphone this iPhone has, in words.
    static func devices() -> String {
        let camera = Camera.hasCamera
        let mic = AVAudioSession.sharedInstance().isInputAvailable
        switch (camera, mic) {
        case (true, true): return "Found your camera and microphone"
        case (true, false): return "Found your camera, but no microphone"
        case (false, true): return "Found your microphone"
        case (false, false): return "No camera or microphone found"
        }
    }
}

/**
 The start-up screen (the unified splash for every Cloche app): one line draws the cloche and
 three empty circles, and each circle fills with its own colour as its start-up check passes:
 encryption, the server, the camera and microphone. The checks run while the line draws, and the
 splash leaves only when they are all done. A failed encryption check stops here.
 */
struct SplashView: View {
    let server: String
    let onDone: (_ encrypted: Bool) -> Void

    @Environment(\.accessibilityReduceMotion) private var still
    @Environment(\.colorScheme) private var scheme
    @State private var line: CGFloat = 0
    @State private var dashes: CGFloat = 0
    @State private var dashesShown = 0.0
    @State private var words = 0.0
    @State private var stop = 0.0
    @State private var gates: [Gate] = [.waiting, .waiting, .waiting]
    @State private var status = ""
    @State private var failed = false
    @State private var leaving = false

    private static let box = CGRect(x: 0, y: 24, width: 196, height: 100)
    private static let path =
        "M 6 120 H 20 A 78 78 0 0 1 98 42 A 6.5 6.5 0 0 0 98 29 A 6.5 6.5 0 0 0 98 42 A 78 78 0 0 1 176 120 H 190 H 140 V 100.5 A 12.5 12.5 0 0 0 140 75.5 A 12.5 12.5 0 0 0 140 100.5 V 120 H 98 V 100.5 A 12.5 12.5 0 0 0 98 75.5 A 12.5 12.5 0 0 0 98 100.5 V 120 H 56 V 100.5 A 12.5 12.5 0 0 0 56 75.5 A 12.5 12.5 0 0 0 56 100.5 V 120 H 6"

    private var dark: Bool { scheme == .dark }
    private var lineColour: Color { dark ? Cl.tangerine : Cl.avocado }
    private var fills: [Color] {
        dark ? [Cl.tangerine, Color(hex: 0xF4DF7C), Cl.pistachio] : [Cl.burntTangerine, Cl.saffron, Cl.avocado]
    }

    var body: some View {
        GeometryReader { g in
            let markWidth = min(g.size.width - 48, 260.0)
            let k = markWidth / Self.box.width
            VStack(spacing: 0) {
                Spacer()
                ZStack(alignment: .topLeading) {
                    // The dashes run in from the screen's left edge to the foot of the dome.
                    let foot = (g.size.width - markWidth) / 2 + 6 * k
                    Path { p in
                        p.move(to: CGPoint(x: -foot, y: (120 - 24) * k))
                        p.addLine(to: CGPoint(x: 6 * k, y: (120 - 24) * k))
                    }
                    .trim(from: 0, to: dashes)
                    .stroke(lineColour, style: StrokeStyle(lineWidth: 2.6 * k, lineCap: .round, dash: [8 * k, 9 * k]))
                    .opacity(dashesShown)
                    ForEach(0..<3, id: \.self) { i in circle(i, k: k) }
                    DrawnPath(Self.path, box: Self.box)
                        .trim(from: 0, to: line)
                        .stroke(lineColour, style: StrokeStyle(lineWidth: 2.6 * k, lineCap: .round, lineJoin: .round))
                        .frame(width: markWidth, height: Self.box.height * k)
                }
                .frame(width: markWidth, height: Self.box.height * k)
                .accessibilityHidden(true)

                VStack(spacing: 8) {
                    Text("Cloche").font(.clFixed(42)).tracking(-0.4).foregroundStyle(Cl.ink)
                        .accessibilityAddTraits(.isHeader)
                    HStack(spacing: 0) {
                        Text("you're covered").font(.cl(.title3)).foregroundStyle(Cl.ink)
                        Text(".").font(.cl(.title3, .bold)).foregroundStyle(lineColour)
                            .scaleEffect(stop, anchor: UnitPoint(x: 0.5, y: 0.78))
                            .offset(y: -12 * (1 - stop))
                            .accessibilityHidden(true)
                    }
                }
                .padding(.top, 26)
                .opacity(words)

                Text(status)
                    .font(.cl(failed ? .body : .footnote, .semibold))
                    .foregroundStyle(Cl.ink)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 420, minHeight: 18)
                    .padding(.top, 72)
                    .padding(.horizontal, 24)
                    .accessibilityHidden(!failed)
                if failed {
                    OutlinePill("Try again") { Task { await run() } }
                        .frame(maxWidth: 240)
                        .padding(.top, 12)
                }
                Spacer()
                HStack(spacing: 8) {
                    ForEach([Cl.saffron, Cl.fig, Cl.mintTea], id: \.self) { c in Circle().fill(c).frame(width: 8, height: 8) }
                    CapsLabel("a PhlthyPhresh Production", color: dark ? Cl.pistachio : Cl.cocoa)
                }
                .padding(.bottom, 20)
                .opacity(words)
            }
            .frame(maxWidth: .infinity)
        }
        .background(Cl.ground.ignoresSafeArea())
        .opacity(leaving ? 0 : 1)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Cloche: you're covered")
        .task { await run() }
    }

    @ViewBuilder private func circle(_ i: Int, k: CGFloat) -> some View {
        let x = [56.0, 98.0, 140.0][i]
        let gate = gates[i]
        ZStack {
            Circle().fill(fills[i]).opacity(gate == .waiting ? 0 : 0.22)
            Circle().fill(fills[i]).scaleEffect(gate == .passed ? 1 : 0.2).opacity(gate == .passed ? 1 : 0)
            if gate == .failed {
                Image(systemName: "xmark").font(.system(size: 10 * k, weight: .bold)).foregroundStyle(Cl.ink)
            }
        }
        .frame(width: 25 * k, height: 25 * k)
        .position(x: x * k, y: (88 - 24) * k)
        .animation(still ? nil : .spring(response: 0.42, dampingFraction: 0.6), value: gate)
    }

    private func draw() async {
        if still {
            line = 1
            words = 1
            stop = 1
            return
        }
        dashesShown = 1
        withAnimation(.linear(duration: 0.95)) { dashes = 1 }
        try? await Task.sleep(nanoseconds: 950_000_000)
        withAnimation(.timingCurve(0.2, 0.6, 0.35, 1, duration: 2.74)) { line = 1 }
        withAnimation(.easeOut(duration: 2.74)) { dashesShown = 0 }
        Task {
            try? await Task.sleep(nanoseconds: 2_550_000_000)
            withAnimation(.easeOut(duration: 0.4)) { words = 1 }
            try? await Task.sleep(nanoseconds: 300_000_000)
            withAnimation(.spring(response: 0.6, dampingFraction: 0.45)) { stop = 1 }
        }
        try? await Task.sleep(nanoseconds: 2_740_000_000)
    }

    private func show(_ i: Int, _ words: String, _ gate: Gate) async {
        status = words
        gates[i] = gate
        if gate != .running { try? await Task.sleep(nanoseconds: 500_000_000) }
    }

    private func run() async {
        failed = false
        gates = [.waiting, .waiting, .waiting]
        status = ""
        // The three checks run at once, while the line draws.
        async let encrypted = StartupChecks.encryption()
        async let reach = StartupChecks.reach(server)
        if line < 1 { await draw() }

        await show(0, "Checking encryption on this iPhone", .running)
        guard await encrypted else {
            failed = true
            await show(0, "We couldn't check encryption on this iPhone, so Cloche won't open a room. Restart your iPhone and try again.", .failed)
            UIAccessibility.post(notification: .announcement, argument: status)
            return
        }
        await show(0, "Encryption checked", .passed)

        await show(1, "Reaching the Cloche server", .running)
        let r = await reach
        let serverWords: String
        switch r {
        case .reached: serverWords = "Reached the Cloche server"
        case .slow: serverWords = "The Cloche server is slow to answer"
        case .unreached: serverWords = "Couldn't reach the Cloche server"
        }
        await show(1, serverWords, r == .reached ? .passed : .failed)
        if r != .reached { UIAccessibility.post(notification: .announcement, argument: serverWords) }

        await show(2, r == .reached ? "Finding your camera and microphone" : serverWords, .running)
        await show(2, r == .reached ? StartupChecks.devices() : serverWords, .passed)

        // Long enough to read that the server didn't answer: Cloche opens either way.
        try? await Task.sleep(nanoseconds: r == .reached ? 400_000_000 : 1_500_000_000)
        withAnimation(.easeIn(duration: 0.3)) { leaving = true }
        try? await Task.sleep(nanoseconds: 300_000_000)
        onDone(true)
    }
}
