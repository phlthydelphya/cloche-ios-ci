import SwiftUI

/// Where each part of a real screen sits, by name, while the tour shows it.
struct TourMarks: PreferenceKey {
    static var defaultValue: [String: Anchor<CGRect>] = [:]
    static func reduce(value: inout [String: Anchor<CGRect>], nextValue: () -> [String: Anchor<CGRect>]) {
        value.merge(nextValue()) { $1 }
    }
}

extension View {
    /// Marks this as `key` for the tour's spotlight; nothing reads it outside the tour.
    func tourMark(_ key: String) -> some View {
        anchorPreference(key: TourMarks.self, value: .bounds) { [key: $0] }
    }
}

/// The tour's five stops, each with its numbered badge's shape and tone, and the marks it lights.
enum Stop: Int, CaseIterable {
    case doors, ready, door, tools, dock

    var title: String {
        ["Two ways in", "Look before you go in", "Who’s at the door", "The room’s four tools", "Everything within reach"][rawValue]
    }

    var line: String? {
        switch self {
        case .doors: return "Host opens a room of your own. Knock takes you to someone else’s, with the invite they sent."
        case .ready: return "Only you can see this. Check your camera and mic, or rest either one. You can go in with both resting."
        case .door: return "Knocks wait here. Let them in, ask them to wait, or say not today. You can leave a note on the door, too."
        case .tools: return nil
        case .dock: return "Rest your mic, raise a hand, open the chat. Step out is always at the end, and that’s the whole place."
        }
    }

    var badge: PersonShape { [PersonShape.cookie, .clover, .sunny, .burst, .clover][rawValue] }
    var badgeTone: Color { [Cl.tangerine, Cl.pistachio, Cl.limoncello, Cl.blueberry, Cl.saffron][rawValue] }
    var number: Color { self == .tools ? Cl.whippedCream : Cl.chocolate }
    var marks: [String] { [["Host", "Knock"], ["preview"], ["door"], ["encrypted", "tabs"], ["dock"]][rawValue] }

    /// The card's corners: the sharp one points at what it is about.
    var corners: (CGFloat, CGFloat, CGFloat, CGFloat) {
        [(28, 28, 10, 28), (10, 28, 28, 28), (28, 10, 28, 28), (28, 28, 28, 28), (28, 28, 28, 10)][rawValue]
    }
}

/// The four tools, as the Tools stop names them.
private let toolLines: [(String, String, String)] = [
    ("lock.shield", "Encrypted.", "Your room code, and the covers."),
    ("square.grid.2x2", "Layout.", "How people sit on your screen."),
    ("square.and.arrow.up", "Share this room.", "The invite, whenever you need it."),
    ("person.crop.circle", "Preferences.", "Sound, picture and your colour."),
]

/**
 Show me around: five stops over the app's own screens, each lit through a veil. Home and getting
 ready are the real screens, only shown; the room is a replica of Sunday supper.
 */
struct TourView<Home: View, Ready: View>: View {
    let model: CallModel
    var startAt = 0
    @ViewBuilder let home: () -> Home
    @ViewBuilder let ready: () -> Ready
    let onBack: () -> Void
    let onDone: () -> Void
    @State private var at = 0

    private var stop: Stop { Stop(rawValue: at)! }

    var body: some View {
        ZStack {
            Group {
                switch stop {
                case .doors: home()
                case .ready: ready()
                default: TourRoom(stop: stop, you: model.name.isEmpty ? "You" : model.name, tone: model.seatTone)
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
        .onAppear { at = min(max(startAt, 0), Stop.allCases.count - 1) }
        .overlayPreferenceValue(TourMarks.self) { anchors in
            GeometryReader { g in
                let holes = stop.marks.compactMap { anchors[$0].map { g[$0] } }.sorted { $0.minY < $1.minY }
                Spotlight(stop: stop, holes: holes, size: g.size, insets: g.safeAreaInsets, onBack: back, onNext: next)
            }
            .ignoresSafeArea()
            .id(stop)
        }
    }

    private func back() { if at > 0 { at -= 1 } else { onBack() } }
    private func next() { if at < Stop.allCases.count - 1 { at += 1 } else { onDone() } }
}

/// The veil with a hole for each mark, each ringed in tangerine as it is drawn in, and the card.
private struct Spotlight: View {
    let stop: Stop
    let holes: [CGRect]
    let size: CGSize
    let insets: EdgeInsets
    let onBack: () -> Void
    let onNext: () -> Void
    @State private var drawn: CGFloat = 0
    @State private var rise = 0.0
    @State private var cardHeight: CGFloat = 260
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        ZStack(alignment: .topLeading) {
            Canvas { ctx, s in
                var veil = Path(CGRect(origin: .zero, size: s))
                for h in holes { veil.addRoundedRect(in: h, cornerSize: CGSize(width: corner(h), height: corner(h))) }
                ctx.fill(veil, with: .color(Cl.nightChocolate.opacity(0.66)), style: FillStyle(eoFill: true))
                for h in holes {
                    let ring = Path(roundedRect: h.insetBy(dx: -5, dy: -5), cornerRadius: corner(h) + 5)
                    ctx.stroke(ring.trimmedPath(from: 0, to: drawn), with: .color(Cl.tangerine), lineWidth: 4)
                }
            }
            .contentShape(Rectangle())
            .onTapGesture {}
            TourCard(stop: stop, onBack: onBack, onNext: onNext)
                .background(GeometryReader { g in Color.clear.preference(key: CardHeight.self, value: g.size.height) })
                .onPreferenceChange(CardHeight.self) { cardHeight = $0 }
                .padding(.horizontal, 16)
                .frame(width: size.width)
                .offset(y: place(cardHeight) + 28 * (1 - rise))
                .opacity(rise)
        }
        .onAppear {
            if still {
                drawn = 1
                rise = 1
            } else {
                withAnimation(.timingCurve(0.22, 1, 0.36, 1, duration: 0.6)) { rise = 1 }
                withAnimation(.timingCurve(0.22, 1, 0.36, 1, duration: 1.1).delay(0.5)) { drawn = 1 }
            }
            UIAccessibility.post(notification: .screenChanged, argument: stop.title)
        }
    }

    private func corner(_ r: CGRect) -> CGFloat { min(32, r.height / 2, r.width / 2) }

    /// Where the card goes: in the largest space above, between or below the holes.
    private func place(_ card: CGFloat) -> CGFloat {
        let margin: CGFloat = 20
        let top = insets.top + 16
        let bottom = size.height - insets.bottom - 16
        guard let first = holes.first, let last = holes.last else { return bottom - card }
        var spaces: [(CGFloat, CGFloat, Int)] = [(top, first.minY - margin, 0)]
        for i in 1..<max(holes.count, 1) where i < holes.count {
            spaces.append((holes[i - 1].maxY + margin, holes[i].minY - margin, 1))
        }
        spaces.append((last.maxY + margin, bottom, 2))
        let best = spaces.max { ($0.1 - $0.0) < ($1.1 - $1.0) }!
        let y: CGFloat
        switch best.2 {
        case 0: y = best.1 - card
        case 2: y = best.0
        default: y = best.0 + (best.1 - best.0 - card) / 2
        }
        return min(max(y, top), max(top, bottom - card))
    }
}

private struct CardHeight: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = max(value, nextValue()) }
}

/// The stop's card: its number and name, what it is, then where you are in the tour, Back and Next.
private struct TourCard: View {
    let stop: Stop
    let onBack: () -> Void
    let onNext: () -> Void

    var body: some View {
        let c = stop.corners
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 14) {
                Text("\(stop.rawValue + 1)").font(.clFixed(19)).foregroundStyle(stop.number)
                    .frame(width: 48, height: 48).background(stop.badge.fill(stop.badgeTone))
                    .accessibilityHidden(true)
                Text(stop.title).font(.cl(.title2, .bold)).foregroundStyle(Cl.whippedCream)
                    .accessibilityAddTraits(.isHeader)
            }
            if let line = stop.line {
                Text(line).font(.cl(.body, .medium)).foregroundStyle(Cl.whippedCream).fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(toolLines.indices, id: \.self) { i in
                    let (icon, name, line) = toolLines[i]
                    HStack(spacing: 14) {
                        Image(systemName: icon).font(.system(size: 18, weight: .semibold)).foregroundStyle(Cl.tangerine)
                            .frame(width: 40, height: 40).background(Circle().fill(Cl.whippedCream.opacity(0.1)))
                        (Text(name).bold() + Text(" " + line)).font(.cl(.body)).foregroundStyle(Cl.whippedCream)
                    }
                }
            }
            HStack(spacing: 8) {
                HStack(spacing: 5) {
                    ForEach(Stop.allCases, id: \.self) { s in
                        Capsule().fill(s.rawValue <= stop.rawValue ? Cl.tangerine : Cl.whippedCream.opacity(0.3))
                            .frame(width: s == stop ? 22 : 8, height: 8)
                    }
                }
                .accessibilityElement()
                .accessibilityLabel("Stop \(stop.rawValue + 1) of \(Stop.allCases.count)")
                Spacer()
                Button(action: onBack) {
                    Image(systemName: "chevron.backward").font(.system(size: 18, weight: .bold)).foregroundStyle(Cl.whippedCream)
                        .frame(width: 48, height: 48).background(Circle().fill(Cl.whippedCream.opacity(0.14)))
                }
                .buttonStyle(PressStyle())
                .accessibilityLabel("Back")
                Button(action: onNext) {
                    Text(stop == .dock ? "Pull up a chair" : "Next").font(.cl(.headline, .bold)).foregroundStyle(Cl.nightChocolate)
                        .padding(.horizontal, 22).frame(minHeight: 48).background(Capsule().fill(Cl.tangerine))
                }
                .buttonStyle(PressStyle())
            }
            .padding(.top, 4)
        }
        .padding(.horizontal, 22)
        .padding(.vertical, 20)
        .frame(maxWidth: 440)
        .background(UnevenRect(tl: c.0, tr: c.1, br: c.3, bl: c.2).fill(Cl.chocolate))
        .frame(maxWidth: .infinity)
    }
}

/// The tour's room: Sunday supper, four seats, the top bar and the dock, and for the door and the
/// tools the room sheet as it opens.
private struct TourRoom: View {
    let stop: Stop
    let you: String
    let tone: SeatTone?

    var body: some View {
        ZStack(alignment: .bottom) {
            VStack(spacing: 12) {
                HStack(spacing: 8) {
                    VStack(alignment: .leading) {
                        Text("Sunday supper").font(.cl(.title3, .bold)).foregroundStyle(Cl.whippedCream)
                        Text("4 here · 2:40:00").font(.cl(.subheadline)).foregroundStyle(Cl.pistachio)
                    }
                    Spacer()
                    EncryptedPill(action: {}).tourMark("encrypted")
                }
                .padding(.horizontal, 8)
                .frame(minHeight: 56)
                VStack(spacing: 8) {
                    HStack(spacing: 8) {
                        seat("you", you, tone)
                        seat("ama", "Ama", nil)
                    }
                    HStack(spacing: 8) {
                        seat("theo", "Theo", nil)
                        seat("mina", "Mina", nil)
                    }
                }
                HStack {
                    CallButton(symbol: "mic.fill", label: "Mic on", on: true) {}
                    Spacer()
                    CallButton(symbol: "video.fill", label: "Camera on", on: true) {}
                    Spacer()
                    CallButton(symbol: "bubble.left.and.bubble.right.fill", label: "Chat", on: nil, badge: 1) {}
                    Spacer()
                    CallButton(symbol: "person.2.fill", label: "Who's here", on: nil, badge: stop == .door ? 1 : 0) {}
                    Spacer()
                    CallButton(symbol: "hand.raised.fill", label: "Raise a hand", on: nil) {}
                    Spacer()
                    StepOutButton {}
                }
                .padding(10)
                .background(RoundedRectangle(cornerRadius: 28, style: .continuous).fill(Cl.avocadoShade))
                .tourMark("dock")
            }
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 12)
            if stop == .door || stop == .tools { sheet }
        }
        .background(Cl.avocadoSkin.ignoresSafeArea())
        .environment(\.colorScheme, .dark)
    }

    private func seat(_ id: String, _ name: String, _ tone: SeatTone?) -> some View {
        ZStack {
            RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.espresso)
            Initial(id: id, name: name, size: 72, tone: tone)
            Text(name).font(.cl(.caption, .bold)).foregroundStyle(Cl.whippedCream).lineLimit(1)
                .padding(.horizontal, 10).padding(.vertical, 4)
                .background(RoundedRectangle(cornerRadius: 12).fill(Cl.avocadoSkin))
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).padding(10)
            if id == "mina" {
                Image(systemName: "hand.raised.fill").font(.system(size: 16, weight: .semibold)).foregroundStyle(Cl.chocolate)
                    .frame(width: 32, height: 32).background(RoundedRectangle(cornerRadius: 12).fill(Cl.limoncello))
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing).padding(10)
            }
        }
        .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous).strokeBorder(id == "ama" ? Cl.tangerine : .clear, lineWidth: 3))
    }

    private var sheet: some View {
        VStack(alignment: .leading, spacing: 14) {
            Capsule().fill(Cl.whippedCream.opacity(0.3)).frame(width: 36, height: 5).frame(maxWidth: .infinity)
            Picker("", selection: .constant(stop == .door ? 2 : 0)) {
                Text("You").tag(0)
                Text("Invite").tag(1)
                Text("Who's here").tag(2)
                Text("Chat").tag(3)
                Text("Room").tag(4)
            }
            .pickerStyle(.segmented)
            .tourMark("tabs")
            if stop == .door {
                VStack(alignment: .leading, spacing: 12) {
                    CapsLabel("At the door", color: Cl.pistachio)
                    HStack(spacing: 12) {
                        Initial(id: "ama", name: "Ama", size: 48)
                        VStack(alignment: .leading) {
                            Text("Ama").font(.cl(.headline, .bold)).foregroundStyle(Cl.whippedCream)
                            Text("Through the peephole: camera on").font(.cl(.subheadline)).foregroundStyle(Cl.pistachio)
                        }
                    }
                    PrimaryPill("Let in") {}
                    HStack(spacing: 8) {
                        OutlinePill("Not now") {}
                        OutlinePill("Not today", kind: .danger) {}
                    }
                }
                .padding(16)
                .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.avocadoShade))
                .tourMark("door")
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    SheetRow(title: "Arrange the room", detail: "Choose how people sit on your screen.") { EmptyView() }
                    SheetRow(title: "Your seat colour", detail: "Pistachio") { EmptyView() }
                }
                .padding(16)
                .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(Cl.avocadoShade))
            }
        }
        .padding(16)
        .padding(.bottom, 24)
        .background(UnevenRect(tl: 28, tr: 28, br: 0, bl: 0).fill(Cl.avocadoSkin).ignoresSafeArea(edges: .bottom))
        .foregroundStyle(Cl.whippedCream)
    }
}
