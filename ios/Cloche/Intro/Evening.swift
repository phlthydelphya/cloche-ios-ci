import SwiftUI

/*
 The opening walkthrough (the "Cloche opening walkthrough" boards), as Android, Linux and Windows
 have it: One evening, the story in six parts, then Show me around, five stops on the app's own
 screens. Each story scene is drawn in the boards' own units and scaled to fit the iPhone; one
 clock in seconds drives each, with the boards' timings. With Reduce Motion on, each scene shows
 its last frame.
 */

/// The six parts of One evening, each with its ground, ink, thread colour and the evening's clock.
enum Part: Int, CaseIterable {
    case welcome, open, knock, code, evening, gone

    var ground: Color {
        switch self {
        case .welcome: return Cl.whippedCream
        case .open: return Cl.cream
        case .knock: return Cl.limoncello
        case .code: return Cl.tangerine
        case .evening: return Cl.avocado
        case .gone: return Cl.aubergine
        }
    }

    var ink: Color { dark ? Cl.whippedCream : Cl.chocolate }
    var dark: Bool { self == .evening || self == .gone }

    var thread: Color {
        switch self {
        case .code: return Cl.chocolate
        case .evening, .gone: return Cl.tangerine
        default: return Cl.burntTangerine
        }
    }

    var time: String { ["5:55 pm", "6:00 pm", "6:04 pm", "6:05 pm", "8:40 pm", "10:15 pm"][rawValue] }

    var title: String {
        [
            "Come\non in.", "You open a room.", "Ada\nknocks.", "Read it to each other.",
            "Stay as long as you like.", "Everyone steps out, and the room is gone.",
        ][rawValue]
    }

    var line: String {
        [
            "Cloche is a small room for you and your people. Come and see how an evening in one goes.",
            "Call it what you like, then send the invite to the people you want there. No one needs an account.",
            "You see who it is before they’re in. Nobody comes in until you say so.",
            // The boards say "your computer"; on iOS, the iPhone.
            "This is your room code. If yours match, it’s only you and your people in here. Everything is encrypted before it leaves your iPhone.",
            "Talk, show your screen, play a film, raise a hand. The room is yours until you step out of it.",
            "No recording, and no messages kept. Next time starts with a fresh room.",
        ][rawValue]
    }

    var action: String {
        ["Start the evening", "Open the room", "Let Ada in to go on.", "They match", "Step out", "Open your first room"][rawValue]
    }

    /// Where the thread's wave stops, in the boards' 244-unit thread.
    var wave: CGFloat { [50, 86, 122, 170, 206, 242][rawValue] }

    /// How small each scene may get before the page scrolls instead: its words stay readable.
    var floor: CGFloat { [180, 150, 330, 230, 430, 180][rawValue] }
}

/**
 One evening: the six parts, `at` the one showing. Skip to the tour and Show me around open the
 tour; Open your first room ends the walkthrough and goes to getting ready. Back steps back.
 */
struct EveningView: View {
    @Binding var at: Int
    let onTour: () -> Void
    let onFirstRoom: () -> Void

    private var part: Part { Part(rawValue: min(max(at, 0), Part.allCases.count - 1))! }

    var body: some View {
        GeometryReader { g in
            VStack(spacing: 0) {
                top
                ScrollView {
                    VStack(alignment: part == .code ? .center : .leading, spacing: 20) {
                        words
                        SceneView(part: part, onLetIn: next)
                            .frame(minHeight: part.floor, maxHeight: .infinity)
                    }
                    .frame(minHeight: max(g.size.height - 230, part.floor + 120))
                }
                .scrollIndicators(.hidden)
                foot
            }
            .padding(.horizontal, 20)
            .frame(maxWidth: 1000)
            .frame(maxWidth: .infinity)
        }
        .background(part.ground.ignoresSafeArea())
        .foregroundStyle(part.ink)
        .preferredColorScheme(part.dark ? .dark : .light)
        .id(part)
        .transition(.opacity)
        .animation(.easeInOut(duration: 0.25), value: at)
        .gesture(DragGesture(minimumDistance: 40).onEnded { v in
            if v.translation.width > 80, at > 0 { at -= 1 }
        })
    }

    private func next() { if at < Part.allCases.count - 1 { at += 1 } }

    /// The mark and the name, with Skip to the tour on the right.
    private var top: some View {
        HStack(spacing: 10) {
            ClocheMark(ink: part.ink, accent: part.thread).frame(width: 24, height: 24)
            Text("Cloche").font(.cl(.headline, .bold))
            Spacer()
            if part != .gone {
                Button("Skip to the tour", action: onTour).font(.cl(.subheadline, .bold)).foregroundStyle(part.ink)
            }
        }
        .frame(minHeight: 56)
    }

    /// The headline and the line under it; Open adds the room's name being typed.
    private var words: some View {
        VStack(alignment: part == .code ? .center : .leading, spacing: 16) {
            Text(part.title)
                .font(.clFixed(part == .welcome ? 60 : 44))
                .tracking(-0.02 * (part == .welcome ? 60 : 44))
                .lineSpacing(-6)
                .multilineTextAlignment(part == .code ? .center : .leading)
                .accessibilityAddTraits(.isHeader)
                .fixedSize(horizontal: false, vertical: true)
            Text(part.line)
                .font(.cl(.title3, .medium))
                .multilineTextAlignment(part == .code ? .center : .leading)
                .fixedSize(horizontal: false, vertical: true)
            if part == .open { roomName }
        }
        .frame(maxWidth: .infinity, alignment: part == .code ? .center : .leading)
        .padding(.top, 8)
    }

    /// Open's field: the room's name, Book club, with the caret after it. Shown, not typed in.
    private var roomName: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Name the room").font(.cl(.callout, .bold)).foregroundStyle(Cl.chocolate)
            HStack(spacing: 4) {
                Text("Book club").font(.clFixed(26)).foregroundStyle(Cl.chocolate)
                RoundedRectangle(cornerRadius: 2).fill(Cl.burntTangerine).frame(width: 3, height: 28)
            }
            .padding(.horizontal, 24)
            .frame(minHeight: 60)
            .background(UnevenRect(tl: 30, tr: 30, br: 30, bl: 10).fill(Cl.whippedCream))
            .overlay(UnevenRect(tl: 30, tr: 30, br: 30, bl: 10).stroke(Cl.chocolate, lineWidth: 2))
        }
        .padding(.top, 8)
        .accessibilityElement(children: .combine)
    }

    /// Back, the evening's thread so far and its clock; then the part's button.
    private var foot: some View {
        VStack(spacing: 14) {
            HStack(spacing: 16) {
                if at > 0 {
                    Button { at -= 1 } label: {
                        Image(systemName: "chevron.backward")
                            .font(.system(size: 18, weight: .bold))
                            .frame(width: 48, height: 48)
                            .background(Circle().fill(part.ink.opacity(part == .code || part.dark ? 0.14 : 0.09)))
                    }
                    .buttonStyle(PressStyle())
                    .accessibilityLabel("Back")
                }
                EveningThread(part: part)
                Text(part.time).font(.cl(.callout, .bold)).monospacedDigit()
                Spacer(minLength: 0)
            }
            switch part {
            case .knock:
                Text(part.action).font(.cl(.headline, .semibold)).frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
            case .gone:
                VStack(spacing: 10) {
                    storyButton(part.action, fill: Cl.tangerine, words: Cl.nightChocolate, action: onFirstRoom)
                    Button("Show me around", action: onTour)
                        .buttonStyle(PillStyle(kind: .outline, height: 60))
                        .foregroundStyle(Cl.whippedCream)
                        .environment(\.colorScheme, .dark)
                }
            default:
                storyButton(
                    part.action,
                    fill: part == .code ? Cl.chocolate : Cl.tangerine,
                    words: part == .code ? Cl.whippedCream : part == .evening ? Cl.nightChocolate : Cl.chocolate,
                    action: next
                )
            }
        }
        .padding(.top, 12)
        .padding(.bottom, 16)
    }

    private func storyButton(_ text: String, fill: Color, words: Color, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(text).font(.cl(.title3, .bold)).foregroundStyle(words).frame(maxWidth: .infinity, minHeight: 60)
                .background(Capsule().fill(fill))
        }
        .buttonStyle(PressStyle())
    }
}

/// A rectangle with its own radius at each corner, as the boards' cards point with one sharp corner.
struct UnevenRect: Shape {
    var tl: CGFloat, tr: CGFloat, br: CGFloat, bl: CGFloat

    func path(in r: CGRect) -> Path {
        var p = Path()
        p.move(to: CGPoint(x: r.minX + tl, y: r.minY))
        p.addLine(to: CGPoint(x: r.maxX - tr, y: r.minY))
        p.addArc(center: CGPoint(x: r.maxX - tr, y: r.minY + tr), radius: tr, startAngle: .degrees(-90), endAngle: .degrees(0), clockwise: false)
        p.addLine(to: CGPoint(x: r.maxX, y: r.maxY - br))
        p.addArc(center: CGPoint(x: r.maxX - br, y: r.maxY - br), radius: br, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: CGPoint(x: r.minX + bl, y: r.maxY))
        p.addArc(center: CGPoint(x: r.minX + bl, y: r.maxY - bl), radius: bl, startAngle: .degrees(90), endAngle: .degrees(180), clockwise: false)
        p.addLine(to: CGPoint(x: r.minX, y: r.minY + tl))
        p.addArc(center: CGPoint(x: r.minX + tl, y: r.minY + tl), radius: tl, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.closeSubpath()
        return p
    }
}

/// The boards' thread: a wave as far as this part, then the rest of the evening as a faint line.
func threadWave(_ end: CGFloat) -> String {
    var s = "M2 12"
    var x: CGFloat = 2
    var up = true
    while x < end - 1 {
        s += " Q\(x + 6) \(up ? 4 : 20) \(x + 12) 12"
        x += 12
        up.toggle()
    }
    return s
}

struct EveningThread: View {
    let part: Part
    @State private var drawn: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        let wave = SVGPath.parse(threadWave(part.wave))
        Canvas { ctx, size in
            ctx.scaleBy(x: size.width / 244, y: size.width / 244)
            ctx.stroke(wave.trimmedPath(from: 0, to: drawn), with: .color(part.thread), style: StrokeStyle(lineWidth: 5, lineCap: .round, lineJoin: .round))
            if part.wave < 238 {
                var rest = Path()
                rest.move(to: CGPoint(x: part.wave + 10, y: 12))
                rest.addLine(to: CGPoint(x: 238, y: 12))
                ctx.stroke(rest, with: .color(part.thread.opacity(0.35)), style: StrokeStyle(lineWidth: 5, lineCap: .round))
                ctx.fill(Path(ellipseIn: CGRect(x: 235.5, y: 9.5, width: 5, height: 5)), with: .color(part.thread))
            }
        }
        .frame(width: 122, height: 12)
        .onAppear {
            if still { drawn = 1 } else { withAnimation(.timingCurve(0.22, 1, 0.36, 1, duration: 1.1)) { drawn = 1 } }
        }
        .accessibilityElement()
        .accessibilityLabel("Part \(part.rawValue + 1) of \(Part.allCases.count)")
    }
}

// MARK: Scenes

/// The seconds since a scene opened, for its drawings; its end at once with Reduce Motion on.
struct SceneClock<Content: View>: View {
    let length: Double
    @ViewBuilder let content: (Double) -> Content
    @State private var start = Date()
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        TimelineView(.animation(minimumInterval: nil, paused: still)) { tl in
            let t = still ? length + 2 : tl.date.timeIntervalSince(start)
            content(min(t, length + 2))
        }
    }
}

/// A piece of the boards' canvas, `w` by `h` units, fitted to the space given.
struct Fitted<Content: View>: View {
    let w: CGFloat
    let h: CGFloat
    var maxScale: CGFloat = 1.2
    @ViewBuilder let content: () -> Content

    var body: some View {
        GeometryReader { g in
            let k = min(maxScale, g.size.width / w, g.size.height / h)
            content()
                .frame(width: w, height: h, alignment: .topLeading)
                .scaleEffect(k, anchor: .topLeading)
                .frame(width: w * k, height: h * k, alignment: .topLeading)
                .position(x: g.size.width / 2, y: g.size.height / 2)
        }
    }
}

private let platePath = SVGPath.parse(
    "M892 421Q898 423.4 902.8 428.4Q907.7 433.4 912 437.1Q916.4 440.7 922 441.2Q927.6 441.8 934.6 441.6Q941.7 441.4 947.6 444Q953.5 446.6 956 452.4Q958.6 458.3 958.4 465.3Q958.2 472.2 958.8 477.9Q959.3 483.6 963 488Q966.6 492.3 971.6 497.2Q976.6 502 979 508Q981.4 514 979 520Q976.6 526 971.6 530.8Q966.6 535.7 963 540Q959.3 544.4 958.8 550Q958.2 555.6 958.4 562.6Q958.6 569.7 956 575.6Q953.5 581.5 947.6 584Q941.7 586.6 934.6 586.4Q927.6 586.2 922 586.8Q916.4 587.3 912 591Q907.7 594.6 902.8 599.6Q898 604.6 892 607Q886 609.4 880 607Q874 604.6 869.2 599.6Q864.3 594.6 860 591Q855.6 587.3 850 586.8Q844.4 586.2 837.4 586.4Q830.3 586.6 824.4 584Q818.5 581.5 816 575.6Q813.4 569.7 813.6 562.7Q813.8 555.8 813.2 550.1Q812.7 544.4 809 540Q805.4 535.7 800.4 530.8Q795.4 526 793 520Q790.6 514 793 508Q795.4 502 800.4 497.2Q805.4 492.3 809 488Q812.7 483.6 813.2 477.9Q813.8 472.2 813.6 465.3Q813.4 458.3 816 452.4Q818.5 446.6 824.4 444Q830.3 441.4 837.3 441.6Q844.2 441.8 849.9 441.2Q855.6 440.7 860 437.1Q864.3 433.4 869.2 428.4Q874 423.4 880 421Q886 418.6 892 421Z"
)

/// The cloche's lid over a plate whose middle is at `cx`: a half round 180 across from `y`, and its knob.
private func lidPath(_ cx: CGFloat, _ y: CGFloat) -> Path {
    var p = SVGPath.parse("M\(cx - 171.6) \(y)A180 180 0 1 1 \(cx + 171.6) \(y)")
    p.addEllipse(in: CGRect(x: cx - 42, y: y - 366.2 - 42, width: 84, height: 84))
    return p
}

private func about(_ m: CGPoint, turn: Double, scale: Double) -> CGAffineTransform {
    CGAffineTransform(translationX: m.x, y: m.y)
        .rotated(by: turn * .pi / 180)
        .scaledBy(x: scale, y: scale)
        .translatedBy(x: -m.x, y: -m.y)
}

extension GraphicsContext {
    /// A person shape, filled: `size` across at `left`, `top`, grown by `grow`, turned by `turn`.
    func blob(_ shape: PersonShape, _ colour: Color, _ left: CGFloat, _ top: CGFloat, _ size: CGFloat, grow: Double = 1, turn: Double = 0, alpha: Double = 1) {
        guard grow > 0, alpha > 0 else { return }
        let inner = size * 100 / 106, pad = size * 3 / 106
        let path = shape.path(in: CGRect(x: left + pad, y: top + pad, width: inner, height: inner))
            .applying(about(CGPoint(x: left + size / 2, y: top + size / 2), turn: turn, scale: grow))
        fill(path, with: .color(colour.opacity(min(alpha, 1))))
    }

    func plate(_ colour: Color, _ cx: CGFloat, _ cy: CGFloat, k: Double = 1, turn: Double = 0, alpha: Double = 1) {
        guard k > 0, alpha > 0 else { return }
        let t = CGAffineTransform(translationX: cx, y: cy).rotated(by: turn * .pi / 180).scaledBy(x: k, y: k).translatedBy(x: -886, y: -514)
        fill(platePath.applying(t), with: .color(colour.opacity(min(alpha, 1))))
    }

    func traced(_ path: Path, _ fraction: Double, _ colour: Color, _ width: CGFloat) {
        guard fraction > 0 else { return }
        stroke(path.trimmedPath(from: 0, to: min(fraction, 1)), with: .color(colour), style: StrokeStyle(lineWidth: width, lineCap: .round, lineJoin: .round))
    }
}

/// A view's pop: grown, turned and faded as a part's scene brings it in.
private extension View {
    func pop(_ p: Double) -> some View {
        opacity(min(max(p, 0), 1)).scaleEffect(popGrow(p)).rotationEffect(.degrees(popTurn(p)))
    }
}

/// Something at `x`, `y` in its piece, `w` by `h`, with its content in its middle.
private extension View {
    func placed(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> some View {
        frame(width: w, height: h).offset(x: x, y: y)
    }
}

struct SceneView: View {
    let part: Part
    let onLetIn: () -> Void

    var body: some View {
        Group {
            switch part {
            case .welcome: WelcomeScene()
            case .open: OpenScene()
            case .knock: KnockScene(onLetIn: onLetIn)
            case .code: CodeScene()
            case .evening: EveningScene()
            case .gone: GoneScene()
            }
        }
        .accessibilityHidden(part != .knock)
    }
}

/// Part 1: the sun comes up behind the line, the plate pops on, and the lid lifts.
private struct WelcomeScene: View {
    private let line = SVGPath.parse("M600 612H1270")
    private let lid = lidPath(900, 522)

    var body: some View {
        Fitted(w: 670, h: 600) {
            SceneClock(length: 1.45) { t in
                Canvas { ctx, _ in
                    ctx.translateBy(x: -600, y: -40)
                    let sun = span(t, 0, 0.6, .spring)
                    ctx.blob(.clover, Cl.limoncello, 628, 54, 548, grow: popGrow(sun), turn: popTurn(sun), alpha: sun)
                    ctx.traced(line, span(t, 0.35, 1.1, .glide), Cl.burntTangerine, 6)
                    let p = span(t, 0.5, 0.6, .spring)
                    var plateCtx = ctx
                    plateCtx.concatenate(about(CGPoint(x: 886, y: 512), turn: popTurn(p), scale: popGrow(p)))
                    plateCtx.plate(Cl.tangerine, 886, 514, alpha: p)
                    let lift = span(t, 0.5, 0.9, .spring)
                    var lidCtx = ctx
                    lidCtx.concatenate(about(CGPoint(x: 1071.6, y: 522), turn: 17 * lift, scale: 1))
                    lidCtx.stroke(lid, with: .color(Cl.chocolate), style: StrokeStyle(lineWidth: 10, lineCap: .round, lineJoin: .round))
                }
            }
        }
    }
}

/// Part 2: the sun settles behind the line, two empty chairs are drawn in, and your seat pops up.
private struct OpenScene: View {
    private let line = SVGPath.parse("M600 612H1270")
    private let chairs = [
        PersonShape.cookie.path(in: CGRect(x: 882.2 + 3.84, y: 466.2 + 3.84, width: 128, height: 128)),
        PersonShape.burst.path(in: CGRect(x: 1030.2 + 3.84, y: 468.2 + 3.84, width: 128, height: 128)),
    ]

    var body: some View {
        Fitted(w: 620, h: 320) {
            SceneClock(length: 1.9) { t in
                let you = span(t, 0.5, 0.6, .spring)
                ZStack(alignment: .topLeading) {
                    Canvas { ctx, _ in
                        ctx.translateBy(x: -620, y: -320)
                        var sun = ctx
                        sun.clip(to: Path(CGRect(x: 0, y: 0, width: 10000, height: 612)))
                        sun.translateBy(x: 0, y: -120 * (1 - span(t, 0, 1.4, .glide)))
                        sun.plate(Cl.saffron, 926, 618, k: 3)
                        ctx.traced(line, span(t, 0.1, 1.1, .glide), Cl.burntTangerine, 6)
                        for chair in chairs { ctx.traced(chair, span(t, 0.8, 1.1, .glide), Cl.chocolate, 4) }
                        ctx.blob(.sunny, Cl.pistachio, 690, 436, 168, grow: popGrow(you), turn: popTurn(you), alpha: you)
                    }
                    Text("You").font(.clFixed(47)).foregroundStyle(Cl.chocolate)
                        .pop(you)
                        .placed(690 - 620, 436 - 320, 168, 168)
                }
            }
        }
    }
}

/// The boards' knock, `t` seconds in: Ada comes in from the left, then two knocks.
func knockAt(_ t: Double) -> (x: Double, alpha: Double) {
    let p = min(max(t / 0.9, 0), 1)
    let frames: [(Double, Double)] = [(0, -90), (0.5, 0), (0.65, 14), (0.78, 0), (0.9, 10), (1, 0)]
    for i in 1..<frames.count {
        let (a, x0) = frames[i - 1], (b, x1) = frames[i]
        if p <= b {
            let e = Bezier.spring((p - a) / (b - a))
            return (x0 + (x1 - x0) * e, i == 1 ? min(max(e, 0), 1) : 1)
        }
    }
    return (0, 1)
}

/// Part 3: Ada comes to the door and knocks. Let in is the real button: the story goes on only
/// once you let her in. Not now and Not today are shown, not used.
private struct KnockScene: View {
    let onLetIn: () -> Void
    private let door = SVGPath.parse("M112.8 100A140 140 0 1 1 112.8 280")
    private let ground = SVGPath.parse("M-10 372H4Q18 372 18 358V204Q18 190 32 190H60")

    var body: some View {
        Fitted(w: 360, h: 400, maxScale: 1.3) {
            SceneClock(length: 1.6) { t in
                let you = span(t, 0.3, 0.6, .spring)
                let words = span(t, 0.5, 0.6, .glide)
                let k = knockAt(t - 0.5)
                ZStack(alignment: .topLeading) {
                    Canvas { ctx, _ in
                        ctx.traced(ground, span(t, 0.1, 1.1, .glide), Cl.burntTangerine, 4)
                        ctx.traced(door, span(t, 0.1, 1.1, .glide), Cl.chocolate, 7)
                        ctx.blob(.sunny, Cl.pistachio, 188, 62, 64, grow: popGrow(you), turn: popTurn(you), alpha: you)
                    }
                    .accessibilityHidden(true)
                    ZStack {
                        PersonShape.cookie.fill(Cl.tangerine).padding(104 * 3 / 106)
                        Text("Ada").font(.clFixed(29)).foregroundStyle(Cl.chocolate)
                    }
                    .opacity(k.alpha)
                    .offset(x: k.x)
                    .placed(8, 138, 104, 104)
                    .accessibilityHidden(true)
                    Text("You").font(.clFixed(19)).foregroundStyle(Cl.chocolate).pop(you).placed(188, 62, 64, 64)
                        .accessibilityHidden(true)
                    VStack(spacing: 10) {
                        Text("Ada is at the door").font(.clFixed(15)).foregroundStyle(Cl.chocolate)
                        Button(action: onLetIn) {
                            Text("Let in").font(.clFixed(17)).foregroundStyle(Cl.chocolate)
                                .frame(width: 200, height: 56).background(Capsule().fill(Cl.tangerine))
                        }
                        .buttonStyle(PressStyle())
                        .accessibilityLabel("Let Ada in")
                        HStack(spacing: 8) {
                            Text("Not now").font(.clFixed(15)).foregroundStyle(Cl.chocolate)
                                .frame(width: 96, height: 46).background(UnevenRect(tl: 23, tr: 10, br: 10, bl: 23).fill(Cl.whippedCream))
                            Text("Not today").font(.clFixed(15)).foregroundStyle(Cl.chocolate)
                                .frame(width: 96, height: 46).background(UnevenRect(tl: 10, tr: 23, br: 23, bl: 10).fill(Cl.whippedCream))
                        }
                        .accessibilityHidden(true)
                    }
                    .frame(width: 200)
                    .offset(x: 120, y: 132 + 28 * (1 - words))
                    .opacity(min(max(words, 0), 1))
                }
            }
        }
    }
}

/// Part 4: you and Ada at either end of your room code.
private struct CodeScene: View {
    private let ground = SVGPath.parse("M-10 262H370")
    private let stem = SVGPath.parse("M180 262V240")
    private let ring = Path(roundedRect: CGRect(x: 6, y: 40, width: 348, height: 200), cornerRadius: 100)

    var body: some View {
        Fitted(w: 360, h: 280, maxScale: 1.3) {
            SceneClock(length: 1.6) { t in
                let you = span(t, 0.4, 0.6, .spring)
                let ada = span(t, 0.55, 0.6, .spring)
                let code = span(t, 0.6, 0.6, .glide)
                ZStack(alignment: .topLeading) {
                    Canvas { ctx, _ in
                        ctx.traced(ground, span(t, 0.1, 1.1, .glide), Cl.chocolate, 4)
                        ctx.traced(stem, span(t, 0.4, 1.1, .glide), Cl.chocolate, 4)
                        ctx.traced(ring, span(t, 0.5, 1.1, .glide), Cl.chocolate, 4)
                        ctx.fill(Path(roundedRect: CGRect(x: 16, y: 50, width: 328, height: 180), cornerRadius: 90), with: .color(Cl.chocolate))
                        ctx.blob(.sunny, Cl.pistachio, 24, 102, 76, grow: popGrow(you), turn: popTurn(you), alpha: you)
                        ctx.blob(.cookie, Cl.tangerine, 260, 102, 76, grow: popGrow(ada), turn: popTurn(ada), alpha: ada)
                    }
                    Text("You").font(.clFixed(21)).foregroundStyle(Cl.chocolate).pop(you).placed(24, 102, 76, 76)
                    Text("Ada").font(.clFixed(21)).foregroundStyle(Cl.chocolate).pop(ada).placed(260, 102, 76, 76)
                    VStack(spacing: 0) {
                        ForEach(["41902  77315", "06284  59937"], id: \.self) { row in
                            Text(row).font(.clFixed(21)).monospacedDigit().foregroundStyle(Cl.whippedCream).fixedSize()
                        }
                    }
                    .frame(width: 160, height: 180)
                    .offset(x: 100, y: 50 + 28 * (1 - code))
                    .opacity(min(max(code, 0), 1))
                }
            }
        }
    }
}

/// Part 5: the room in the evening: Theo's film, Ada talking, Mina's hand up, you, and Mo in chat.
private struct EveningScene: View {
    private let ground = SVGPath.parse("M-10 522H370")
    private let ticks = [SVGPath.parse("M92 522V508"), SVGPath.parse("M268 522V508")]
    private let hills: [(Path, Color)] = [
        (SVGPath.parse("M0 236Q90 150 190 214T436 190V316H0Z"), Cl.wine),
        (SVGPath.parse("M0 276Q140 216 260 262T436 246V316H0Z"), Cl.nightChocolate),
    ]

    var body: some View {
        Fitted(w: 360, h: 530, maxScale: 1.3) {
            SceneClock(length: 1.8) { t in
                ZStack(alignment: .topLeading) {
                    Canvas { ctx, _ in
                        ctx.traced(ground, span(t, 0.1, 1.1, .glide), Cl.tangerine, 4)
                        ctx.traced(ticks[0], span(t, 0.6, 1.1, .glide), Cl.tangerine, 4)
                        ctx.traced(ticks[1], span(t, 0.7, 1.1, .glide), Cl.tangerine, 4)
                    }
                    tile(8, 0, 344, 210, UnevenRect(tl: 105, tr: 28, br: 28, bl: 28), Cl.aubergine, span(t, 0.15, 0.6, .spring)) {
                        Canvas { ctx, size in
                            let k = size.width / 436
                            ctx.translateBy(x: 0, y: size.height - 316 * k)
                            ctx.scaleBy(x: k, y: k)
                            ctx.plate(Cl.saffron, 295, 183)
                            for (hill, tone) in hills { ctx.fill(hill, with: .color(tone)) }
                        }
                        tag("Theo is playing a film").frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).padding(16)
                    }
                    tile(8, 222, 168, 150, RoundedRectangle(cornerRadius: 28), Cl.avocadoShade, span(t, 0.25, 0.6, .spring), ring: true) {
                        face(.cookie, Cl.tangerine, "Ada", 76).frame(maxHeight: .infinity, alignment: .top).padding(.top, 16)
                        tag("Ada is talking").frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).padding(12)
                    }
                    tile(184, 222, 168, 150, RoundedRectangle(cornerRadius: 28), Cl.avocadoShade, span(t, 0.35, 0.6, .spring)) {
                        face(.sunny, Cl.limoncello, "Mina", 76).frame(maxHeight: .infinity, alignment: .top).padding(.top, 16)
                        Image(systemName: "hand.raised.fill").font(.system(size: 18, weight: .semibold)).foregroundStyle(Cl.chocolate)
                            .frame(width: 36, height: 36).background(RoundedRectangle(cornerRadius: 12).fill(Cl.limoncello))
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing).padding(10)
                        tag("Mina has a question").frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).padding(12)
                    }
                    tile(8, 384, 168, 120, RoundedRectangle(cornerRadius: 28), Cl.avocadoShade, span(t, 0.3, 0.6, .spring)) {
                        face(.sunny, Cl.pistachio, "You", 60).frame(maxHeight: .infinity, alignment: .top).padding(.top, 12)
                        tag("You").frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading).padding(12)
                    }
                    tile(184, 384, 168, 120, UnevenRect(tl: 28, tr: 28, br: 8, bl: 28), Cl.pistachio, span(t, 0.4, 0.6, .spring)) {
                        VStack(alignment: .leading) {
                            Text("Save me the corner piece.").font(.clFixed(16)).foregroundStyle(Cl.chocolate)
                            Spacer()
                            Text("Mo, in chat").font(.clFixed(12, .semibold)).foregroundStyle(Cl.chocolate)
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                        .padding(16)
                    }
                }
            }
        }
    }

    private func tile<S: Shape, C: View>(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ shape: S, _ ground: Color, _ p: Double, ring: Bool = false, @ViewBuilder content: () -> C) -> some View {
        ZStack { content() }
            .frame(width: w, height: h)
            .background(shape.fill(ground))
            .clipShape(shape)
            .overlay(shape.stroke(ring ? Cl.tangerine : .clear, lineWidth: 4))
            .scaleEffect(0.7 + 0.3 * p)
            .opacity(min(max(p, 0), 1))
            .offset(x: x, y: y)
    }

    private func face(_ shape: PersonShape, _ tone: Color, _ name: String, _ size: CGFloat) -> some View {
        Text(name).font(.clFixed(size * 0.28)).foregroundStyle(Cl.chocolate)
            .frame(width: size, height: size)
            .background(shape.fill(tone).padding(size * 3 / 106))
    }

    private func tag(_ text: String) -> some View {
        Text(text).font(.clFixed(12)).foregroundStyle(Cl.chocolate).lineLimit(1).fixedSize()
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 15).fill(Cl.whippedCream))
    }
}

/// Part 6: the plate goes, the lid comes down over nothing, and the room is gone.
private struct GoneScene: View {
    private let line = SVGPath.parse("M640 612H1140")
    private let lid = lidPath(930, 522)

    var body: some View {
        Fitted(w: 600, h: 600) {
            SceneClock(length: 1.3) { t in
                Canvas { ctx, _ in
                    ctx.translateBy(x: -640, y: -40)
                    let sun = span(t, 0, 0.6, .spring)
                    ctx.blob(.clover, Cl.wine, 660, 60, 540, grow: popGrow(sun), turn: popTurn(sun), alpha: sun)
                    ctx.traced(line, span(t, 0.1, 1.1, .glide), Cl.tangerine, 6)
                    ctx.plate(Cl.tangerine, 930, 500, k: 1.052 * (1 - span(t, 0.2, 0.9, .fall)))
                    let q = span(t, 0.3, 1, .shut)
                    var lidCtx = ctx
                    lidCtx.concatenate(CGAffineTransform(translationX: 0, y: -30 * (1 - q)))
                    lidCtx.concatenate(about(CGPoint(x: 1101.6, y: 522), turn: 17 * (1 - q), scale: 1))
                    lidCtx.stroke(lid, with: .color(Cl.whippedCream), style: StrokeStyle(lineWidth: 10, lineCap: .round, lineJoin: .round))
                }
            }
        }
    }
}
