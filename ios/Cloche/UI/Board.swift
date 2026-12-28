import SwiftUI
import UIKit

// The pieces of the phone boards (Cloche phone app mockups, iPhone in cocoa, the light option in
// cream): big lowercase headings, tangerine pills, round buttons, sheets with a grabber, the
// sunrise on Home and the doorway when someone knocks. The symbols stay SF Symbols, drawn in two
// tones like the boards' marks: the ink, and the accent on the symbol's second layer.

/// A wavy circle: `lobes` bumps, `depth` deep. The cookie (nine, 0.09) is the mic's and your own
/// seat's shape, as on the boards.
struct Wavy: Shape {
    var lobes = 9
    var depth: CGFloat = 0.09
    var turn: CGFloat = 0

    static let cookie = Wavy()

    func path(in rect: CGRect) -> Path {
        var p = Path()
        let steps = 96
        for j in 0..<steps {
            let t = CGFloat(j) / CGFloat(steps) * 2 * .pi
            let r = 1 - depth * (1 - cos(CGFloat(lobes) * t)) / 2
            let pt = CGPoint(x: rect.midX + rect.width / 2 * r * cos(t + turn), y: rect.midY + rect.height / 2 * r * sin(t + turn))
            if j == 0 { p.move(to: pt) } else { p.addLine(to: pt) }
        }
        p.closeSubpath()
        return p
    }
}

/// A heavy rounded size, the boards' Nunito 800 drawn in SF Pro Rounded.
extension Font {
    static func board(_ size: CGFloat, _ weight: Font.Weight = .heavy) -> Font {
        .system(size: size, weight: weight, design: .rounded)
    }
}

/// An SF Symbol in the boards' two tones.
struct Glyph: View {
    let symbol: String
    var size: CGFloat = 22
    var ink: Color = Cl.ink
    var accent: Color = Cl.accent

    init(_ symbol: String, size: CGFloat = 22, ink: Color = Cl.ink, accent: Color = Cl.accent) {
        self.symbol = symbol
        self.size = size
        self.ink = ink
        self.accent = accent
    }

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: size * 0.86, weight: .bold))
            .symbolRenderingMode(.palette)
            .foregroundStyle(ink, accent)
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// The boards' press: a little smaller while held, with a spring back.
struct SquishStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.92 : 1)
            .animation(.spring(response: 0.32, dampingFraction: 0.5), value: configuration.isPressed)
    }
}

/// A round button, 48 points, on its fill.
struct RoundButton: View {
    let symbol: String
    let label: String
    var fill: Color = Cl.surface
    var ink: Color = Cl.ink
    var accent: Color = Cl.accent
    var size: CGFloat = 48
    var badge = 0
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Glyph(symbol, size: size * 0.46, ink: ink, accent: accent)
                .frame(width: size, height: size)
                .background(Circle().fill(fill))
                .overlay(alignment: .topTrailing) {
                    if badge > 0 { CountBadge(count: badge).offset(x: 4, y: -4) }
                }
        }
        .buttonStyle(SquishStyle())
        .accessibilityLabel(badge > 0 ? "\(label), \(badge) new" : label)
    }
}

/// The boards' wide pills: tangerine to go, the surface to stay, the page's ink to knock.
struct BoardPill: View {
    enum Kind { case go, soft, key }
    let title: String
    var symbol: String?
    var kind: Kind = .go
    var height: CGFloat = 64
    var enabled = true
    let action: () -> Void

    init(_ title: String, symbol: String? = nil, kind: Kind = .go, height: CGFloat = 64, enabled: Bool = true, action: @escaping () -> Void) {
        self.title = title
        self.symbol = symbol
        self.kind = kind
        self.height = height
        self.enabled = enabled
        self.action = action
    }

    var body: some View {
        let (fill, ink, accent): (Color, Color, Color) = {
            switch kind {
            case .go: return (Cl.tangerine, Cl.nightChocolate, Cl.whippedCream)
            case .soft: return (Cl.surface, Cl.ink, Cl.accent)
            case .key: return (Cl.keyFill, Cl.keyInk, Cl.accent)
            }
        }()
        Button(action: action) {
            HStack(spacing: 8) {
                if let symbol { Glyph(symbol, size: kind == .go ? 26 : 22, ink: ink, accent: accent) }
                Text(title).font(.board(kind == .go ? 19 : 17, kind == .soft ? .bold : .heavy)).lineLimit(1).minimumScaleFactor(0.7)
            }
            .foregroundStyle(ink)
            .padding(.horizontal, 20)
            .frame(maxWidth: .infinity, minHeight: height)
            .background(Capsule().fill(fill))
            .contentShape(Capsule())
        }
        .buttonStyle(SquishStyle())
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.45)
    }
}

/// A big lowercase heading, the second part in the accent.
struct BoardHeading: View {
    let text: String
    var lit: String = ""
    var size: CGFloat = 40
    var alignment: TextAlignment = .center

    var body: some View {
        (Text(text) + Text(lit).foregroundColor(Cl.accent))
            .font(.board(size))
            .tracking(-size * 0.04)
            .lineSpacing(0)
            .multilineTextAlignment(alignment)
            .foregroundStyle(Cl.ink)
            .minimumScaleFactor(0.6)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: alignment == .leading ? .leading : alignment == .trailing ? .trailing : .center)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The boards' field: the page's ground, a two-point soft border, bold type.
struct BoardField: View {
    let label: String
    @Binding var text: String
    var placeholder = ""
    var keyboard: UIKeyboardType = .default
    var capitalization: TextInputAutocapitalization = .sentences
    var submit: SubmitLabel = .done
    var onSubmit: () -> Void = {}

    var body: some View {
        TextField("", text: $text, prompt: Text(placeholder).foregroundColor(Cl.inkSoft))
            .font(.board(18, .bold))
            .foregroundStyle(Cl.ink)
            .keyboardType(keyboard)
            .textInputAutocapitalization(capitalization)
            .autocorrectionDisabled(keyboard == .URL)
            .submitLabel(submit)
            .onSubmit(onSubmit)
            .padding(.horizontal, 18)
            .frame(minHeight: 56)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.ground))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Cl.inkSoft, lineWidth: 2))
            .accessibilityLabel(label)
    }
}

/// A sheet's grabber.
struct Grabber: View {
    var body: some View {
        Capsule().fill(Cl.grabber).frame(width: 44, height: 5).accessibilityHidden(true)
    }
}

/// The top of a board sheet: the grabber, the heading, and a close button when it has one.
struct SheetTop: View {
    let title: String
    var lit = ""
    var line: String?
    var onClose: (() -> Void)?

    var body: some View {
        VStack(spacing: 10) {
            Grabber().padding(.top, 12)
            ZStack(alignment: .trailing) {
                BoardHeading(text: title, lit: lit, size: 40).padding(.horizontal, onClose == nil ? 0 : 52)
                if let onClose {
                    RoundButton(symbol: "xmark", label: "Close", action: onClose)
                }
            }
            if let line {
                Text(line).font(.board(14, .semibold)).foregroundStyle(Cl.inkSoft).multilineTextAlignment(.center)
            }
        }
        .padding(.horizontal, 24)
    }
}

/// The ground of a board sheet: the page's colour, its top corners rounded 40.
struct SheetGround: View {
    var body: some View {
        UnevenRect(tl: 40, tr: 40, br: 0, bl: 0).fill(Cl.ground).ignoresSafeArea(edges: .bottom)
    }
}

/// The tangerine line the boards draw in, left to right.
struct Horizon: View {
    var color: Color = Cl.accent
    var width: CGFloat = 5
    @State private var drawn: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        GeometryReader { g in
            Path { p in
                p.move(to: CGPoint(x: -10, y: g.size.height / 2))
                p.addLine(to: CGPoint(x: g.size.width + 10, y: g.size.height / 2))
            }
            .trim(from: 0, to: drawn)
            .stroke(color, style: StrokeStyle(lineWidth: width, lineCap: .round))
        }
        .frame(height: width)
        .onAppear {
            if still { drawn = 1 } else { withAnimation(.timingCurve(0.22, 1, 0.36, 1, duration: 1.1)) { drawn = 1 } }
        }
        .accessibilityHidden(true)
    }
}

/// The wavy limoncello line under who's talking, as on the boards.
struct Squiggle: View {
    var color: Color = Cl.limoncello
    @State private var drawn: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        GeometryReader { g in
            Path { p in
                let y = g.size.height / 2
                p.move(to: CGPoint(x: 0, y: y))
                var x: CGFloat = 0
                var up = true
                for _ in 0..<4 {
                    p.addQuadCurve(to: CGPoint(x: x + 30, y: y), control: CGPoint(x: x + 15, y: up ? y - 14 : y + 14))
                    x += 30
                    up.toggle()
                }
                p.addLine(to: CGPoint(x: g.size.width, y: y))
            }
            .trim(from: 0, to: drawn)
            .stroke(color, style: StrokeStyle(lineWidth: 5, lineCap: .round, lineJoin: .round))
        }
        .frame(height: 20)
        .onAppear {
            if still { drawn = 1 } else { withAnimation(.timingCurve(0.22, 1, 0.36, 1, duration: 1.1)) { drawn = 1 } }
        }
        .accessibilityHidden(true)
    }
}

/// Home's sunrise: thirteen rays round the dome, the inner dome, and the knob, drawn on the
/// boards' 390-point grid and scaled to the width. The horizon sits on the bottom edge.
struct Sunrise: View {
    var body: some View {
        Canvas { ctx, size in
            let k = size.width / 390
            let c = CGPoint(x: size.width / 2, y: size.height)
            var rays = Path()
            for j in 0..<13 {
                let a = (Double(j) + 0.5) * .pi / 13
                let dx = cos(a), dy = -sin(a)
                rays.move(to: CGPoint(x: c.x + dx * 178 * k, y: c.y + dy * 178 * k))
                rays.addLine(to: CGPoint(x: c.x + dx * 238 * k, y: c.y + dy * 238 * k))
            }
            ctx.stroke(rays, with: .color(Cl.rays), style: StrokeStyle(lineWidth: 2, lineCap: .round))
            // Whole circles centred on the bottom edge: the canvas keeps only their tops.
            func dome(_ r: CGFloat) -> Path {
                Path(ellipseIn: CGRect(x: c.x - r * k, y: c.y - r * k, width: 2 * r * k, height: 2 * r * k))
            }
            ctx.fill(dome(160), with: .color(Cl.dome))
            ctx.fill(dome(90), with: .color(Cl.domeInner))
            let knob = CGRect(x: c.x - 11 * k, y: c.y - 182 * k - 11 * k, width: 22 * k, height: 22 * k)
            ctx.fill(Path(ellipseIn: knob), with: .color(Cl.knob))
        }
        .clipped()
        .accessibilityHidden(true)
    }
}

/// The doorway when someone knocks: two arches and a knob, and the one knocking standing in it,
/// through the peephole when they let it be seen.
struct Doorway: View {
    var peek: UIImage?
    var tone: Color = Cl.knob

    var body: some View {
        GeometryReader { g in
            let k = min(g.size.width / 390, g.size.height / 234)
            let base = CGPoint(x: g.size.width / 2, y: g.size.height)
            ZStack {
                Canvas { ctx, _ in
                    var rays = Path()
                    for j in 0..<13 {
                        let a = (Double(j) + 0.5) * .pi / 13
                        rays.move(to: CGPoint(x: base.x + cos(a) * 146 * k, y: base.y - sin(a) * 146 * k))
                        rays.addLine(to: CGPoint(x: base.x + cos(a) * 190 * k, y: base.y - sin(a) * 190 * k))
                    }
                    ctx.stroke(rays, with: .color(Cl.doorInner), style: StrokeStyle(lineWidth: 2, lineCap: .round))
                    func arch(_ r: CGFloat) -> Path {
                        Path(ellipseIn: CGRect(x: base.x - r * k, y: base.y - r * k, width: 2 * r * k, height: 2 * r * k))
                    }
                    ctx.fill(arch(136), with: .color(Cl.doorOuter))
                    ctx.fill(arch(104), with: .color(Cl.doorInner))
                    ctx.fill(Path(ellipseIn: CGRect(x: base.x - 9 * k, y: base.y - 150 * k - 9 * k, width: 18 * k, height: 18 * k)), with: .color(Cl.doorKnob))
                    if peek == nil {
                        ctx.fill(Path(ellipseIn: CGRect(x: base.x - 27 * k, y: base.y - 68 * k - 27 * k, width: 54 * k, height: 54 * k)), with: .color(Color(hex: 0xE8B48A)))
                        let shoulders = CGRect(x: base.x - 50 * k, y: base.y - 38 * k, width: 100 * k, height: 76 * k)
                        ctx.fill(Path(ellipseIn: shoulders), with: .color(tone))
                    }
                }
                if let peek {
                    Image(uiImage: peek).resizable().scaledToFill()
                        .frame(width: 150 * k, height: 150 * k)
                        .clipShape(Circle())
                        .position(x: base.x, y: base.y - 80 * k)
                        .accessibilityLabel("Through the peephole")
                }
            }
        }
        .clipped()
    }
}

/// A board tile's quiet drawing in its corner: a quarter, a half, a fan, stripes, a disc or a hill.
enum TileArt {
    case quarter, half, fan, stripes, disc, hill

    func path(in r: CGRect) -> (fill: Path?, stroke: Path?) {
        let w = r.width, h = r.height
        switch self {
        // Whole circles, kept to the tile by its clip.
        case .quarter:
            let r = w * 0.93
            return (Path(ellipseIn: CGRect(x: w - r, y: h - r, width: 2 * r, height: 2 * r)), nil)
        case .half:
            let r = h * 0.41
            return (Path(ellipseIn: CGRect(x: w - r, y: h / 2 - r, width: 2 * r, height: 2 * r)), nil)
        case .disc:
            return (Path(ellipseIn: CGRect(x: w - w * 0.3, y: h * 0.05, width: w * 0.6, height: w * 0.6)), nil)
        case .hill:
            return (Path(ellipseIn: CGRect(x: 0, y: h - w / 2, width: w, height: w)), nil)
        case .fan:
            var p = Path()
            for j in 0..<9 {
                let t = Double.pi * (Double(j) + 0.5) / 9
                p.move(to: CGPoint(x: w, y: 0))
                p.addLine(to: CGPoint(x: w - sin(t) * 150, y: -cos(t) * 150))
            }
            return (nil, p)
        case .stripes:
            var p = Path()
            let tops: [CGFloat] = [40, 24, 14, 8, 6, 6, 9]
            for (i, top) in tops.enumerated() {
                let x = w * (44 + CGFloat(i) * 10) / 112
                p.move(to: CGPoint(x: x, y: h * top / 128))
                p.addLine(to: CGPoint(x: x, y: h))
            }
            return (nil, p)
        }
    }
}
