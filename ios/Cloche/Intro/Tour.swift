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
        case .dock: return "Rest your mic or camera, open the chat or More. Step out is always at the end, and that’s the whole place."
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
    ("lock.shield", "Encrypted.", "Tap it for your room code."),
    ("ellipsis", "More.", "Hands, reactions, sound, the invite and the door."),
    ("person.2", "Who’s here.", "Everyone in the room, and who’s knocking."),
    ("bubble.left", "Side talk.", "A chat only the room can read."),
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

/// The tour's room: Sunday supper at a full table, with the top bar and the dock; for the door, a
/// knock rising; for the tools, More open over it.
private struct TourRoom: View {
    let stop: Stop
    let you: String
    let tone: SeatTone?

    var body: some View {
        ZStack(alignment: .bottom) {
            VStack(spacing: 12) {
                ZStack {
                    VStack(spacing: 0) {
                        Text("sunday supper").font(.board(21)).foregroundStyle(Cl.whippedCream)
                        HStack(spacing: 5) {
                            Glyph("lock.fill", size: 13, ink: Cl.oat, accent: Cl.tangerine)
                            Text("encrypted · 2:40:00").font(.board(13, .bold)).foregroundStyle(Cl.oat)
                        }
                        .padding(.horizontal, 10).padding(.vertical, 4)
                        .tourMark("encrypted")
                    }
                    HStack {
                        Spacer()
                        HStack(spacing: 6) {
                            Glyph("person.2.fill", size: 22, ink: Cl.whippedCream, accent: Cl.tangerine)
                            Text("4").font(.board(16)).foregroundStyle(Cl.whippedCream)
                        }
                        .padding(.horizontal, 15).frame(minHeight: 48)
                        .background(Capsule().fill(Cl.tableRaised))
                    }
                }
                .frame(minHeight: 50)
                seat("ama", "ama · talking", talking: true)
                seat("theo", "theo · camera off", talking: false)
                seat("mina", "mina", talking: false, hand: true)
                HStack {
                    MicButton(on: true, size: 62) {}
                    Spacer(minLength: 4)
                    DockButton(symbol: "video.fill", label: "Camera", fill: Cl.tableRaised, on: true) {}
                    Spacer(minLength: 4)
                    DockButton(symbol: "bubble.left.fill", label: "Chat", fill: Cl.tableRaised, badge: 1) {}
                    Spacer(minLength: 4)
                    DockButton(symbol: "ellipsis", label: "More", fill: Cl.tableRaised, badge: stop == .door ? 1 : 0) {}
                    Spacer(minLength: 4)
                    Glyph("door.left.hand.open", size: 28, ink: Cl.nightChocolate, accent: Cl.whippedCream)
                        .frame(width: 80, height: 58).background(Capsule().fill(Cl.tangerine))
                }
                .padding(.horizontal, 11)
                .frame(height: 80)
                .background(Capsule().fill(Cl.dock))
                .tourMark("dock")
            }
            .padding(.horizontal, 14)
            .padding(.top, 4)
            .padding(.bottom, 12)
            .overlay(alignment: .bottomTrailing) {
                Wavy.cookie.fill(tone?.colour ?? Cl.pistachio).frame(width: 92, height: 92)
                    .overlay(Text(initials(you)).font(.board(28)).foregroundStyle(Cl.wine))
                    .padding(.trailing, 22).padding(.bottom, 108)
            }
            if stop == .door { knock }
            if stop == .tools { more }
        }
        .background(Cl.table.ignoresSafeArea())
        .environment(\.colorScheme, .dark)
    }

    private func seat(_ id: String, _ chip: String, talking: Bool, hand: Bool = false) -> some View {
        ZStack(alignment: .bottomLeading) {
            RoundedRectangle(cornerRadius: 28, style: .continuous).fill(talking ? Cl.slate : Cl.tableRaised)
            Initial(id: id, name: String(chip.prefix(1)).uppercased(), size: 84).frame(maxWidth: .infinity, maxHeight: .infinity)
            HStack(spacing: 6) {
                NameChip(text: chip)
                if hand {
                    Glyph("hand.raised.fill", size: 16, ink: Cl.chocolate, accent: Cl.wine)
                        .frame(width: 30, height: 30).background(Circle().fill(Cl.limoncello))
                }
            }
            .padding(12)
        }
        .overlay(RoundedRectangle(cornerRadius: 28, style: .continuous).inset(by: -4).stroke(talking ? Cl.tangerine : .clear, lineWidth: 4))
        .frame(maxHeight: 170)
    }

    private var knock: some View {
        VStack(spacing: 10) {
            Grabber().padding(.top, 12)
            Doorway(tone: Cl.doorKnob).frame(height: 150)
            Horizon(color: Cl.tangerine).padding(.horizontal, -24)
            (Text("priya’s at ") + Text("the door.").foregroundColor(Cl.tangerine))
                .font(.board(32)).foregroundStyle(Cl.whippedCream).padding(.top, 8)
            Text("They see nothing until you say so.").font(.board(15, .semibold)).foregroundStyle(Cl.oat)
            BoardPill("let them in", symbol: "door.left.hand.open") {}
            Text("we’re not home").font(.board(17)).foregroundStyle(Cl.whippedCream)
                .frame(maxWidth: .infinity, minHeight: 52).background(Capsule().fill(Color(hex: 0x462C1E)))
        }
        .padding(.horizontal, 24)
        .padding(.bottom, 28)
        .background(UnevenRect(tl: 40, tr: 40, br: 0, bl: 0).fill(Cl.dock).ignoresSafeArea(edges: .bottom))
        .tourMark("door")
    }

    private var more: some View {
        let tiles: [(String, String, Color, Color)] = [
            ("raise a hand", "hand.raised.fill", Cl.saffron, Cl.nightChocolate),
            ("react", "face.smiling.inverse", Cl.wine, Cl.whippedCream),
            ("who’s here", "person.2.fill", Cl.pistachio, Cl.nightChocolate),
            ("bring someone", "person.badge.plus", Cl.avocado, Cl.whippedCream),
            ("sound", "speaker.wave.2.fill", Cl.cream, Cl.chocolate),
            ("room code", "lock.shield.fill", Cl.blueberry, Cl.whippedCream),
        ]
        return VStack(spacing: 14) {
            Grabber().padding(.top, 12)
            (Text("more ") + Text("stuff.").foregroundColor(Cl.tangerine)).font(.board(36)).foregroundStyle(Cl.whippedCream)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: 3), spacing: 10) {
                ForEach(tiles.indices, id: \.self) { i in
                    let t = tiles[i]
                    VStack(alignment: .leading) {
                        Glyph(t.1, size: 30, ink: t.3, accent: Cl.tangerine)
                        Spacer()
                        Text(t.0).font(.board(14)).foregroundStyle(t.3).lineLimit(2)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, minHeight: 104, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 22, style: .continuous).fill(t.2))
                }
            }
            .tourMark("tabs")
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 28)
        .background(UnevenRect(tl: 40, tr: 40, br: 0, bl: 0).fill(Cl.dock).ignoresSafeArea(edges: .bottom))
    }
}
