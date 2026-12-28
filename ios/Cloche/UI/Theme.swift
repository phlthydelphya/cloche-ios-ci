import SwiftUI
import UIKit

/// The Linear Tangerine tokens (design/cloche-ds/colors.css), the same as the Android, Linux and
/// Windows apps use. The adaptive ones follow the color scheme in the environment.
enum Cl {
    static let whippedCream = Color(hex: 0xFBF6EE)
    static let cream = Color(hex: 0xEFE4D3)
    /// Hairlines only; never text.
    static let creme = Color(hex: 0xE3D6C3)
    static let cocoa = Color(hex: 0x745343)
    static let chocolate = Color(hex: 0x3E2A22)
    static let nightChocolate = Color(hex: 0x2A1E19)
    static let tangerine = Color(hex: 0xF28C38)
    static let ripeTangerine = Color(hex: 0xE0661E)
    static let burntTangerine = Color(hex: 0xB8471A)
    static let paprika = Color(hex: 0x9C3B17)
    static let limoncello = Color(hex: 0xF4DE7A)
    static let pistachio = Color(hex: 0xB5CC98)
    static let avocado = Color(hex: 0x475724)
    static let avocadoSkin = Color(hex: 0x212A16)
    static let avocadoShade = Color(hex: 0x33401F)
    static let avocadoRaised = Color(hex: 0x3D4B26)
    /// A seat with its camera off, in the dark: a face never rests on green.
    static let espresso = Color(hex: 0x3A2B24)
    static let biscuit = Color(hex: 0xC4AF9C)
    static let aubergine = Color(hex: 0x32202B)
    static let blueberry = Color(hex: 0x4A586E)
    static let wine = Color(hex: 0x7A2E3A)
    static let saffron = Color(hex: 0xD9A441)
    static let fig = Color(hex: 0xD19FA4)
    static let mintTea = Color(hex: 0x9CC9C1)
    /// Step out's own pill in the room, apart from tangerine.
    static let terracotta = Color(hex: 0xE07A38)
    /// The deeper cream of the host card on Home.
    static let oatmeal = Color(hex: 0xE8DBC7)
    static let fieldCream = Color(hex: 0xF6EEE2)
    static let hairlineDark = Color(hex: 0xFBF6EE, alpha: 0.14)

    // Adaptive, from the phone boards (Cloche phone app mockups): cream in the light; in the
    // dark, cocoa (the iPhone boards) or aubergine (the Android boards), as Settings says.
    static let ground = Color(board: 0xFBF6EE, cocoa: 0x1F1917, aubergine: 0x32202B)
    static let ink = Color(board: 0x3E2A22, cocoa: 0xFBF6EE, aubergine: 0xFBF6EE)
    static let inkSoft = Color(board: 0x745343, cocoa: 0xBDB8B2, aubergine: 0xC7BEBB)
    static let surface = Color(board: 0xEFE4D3, cocoa: 0x462C1E, aubergine: 0x4F2F3A)
    static let surfaceRaised = Color(board: 0xE8D8B8, cocoa: 0x5D3822, aubergine: 0x663C46)
    static let field = ground
    static let hairline = Color(board: 0xE3D6C3, cocoa: 0x553420, aubergine: 0x59353F)
    static let accent = Color(board: 0xB8471A, cocoa: 0xF28C38, aubergine: 0xD9A441)
    static let error = Color(board: 0x9C3B17, cocoa: 0xF28C38, aubergine: 0xF28C38)
    /// The knock button and your own chat bubbles: the page's ink as a fill.
    static let keyFill = Color(board: 0x32202B, cocoa: 0xFBF6EE, aubergine: 0xFBF6EE)
    static let keyInk = Color(board: 0xFBF6EE, cocoa: 0x3E2A22, aubergine: 0x3E2A22)
    /// Home's sunrise: the dome, its inner dome, the rays and the knob.
    static let dome = Color(board: 0xF3E2BF, cocoa: 0x462C1E, aubergine: 0x4F2F3A)
    static let domeInner = Color(board: 0xECD094, cocoa: 0x704225, aubergine: 0x693D47)
    static let rays = Color(board: 0xE8D8B8, cocoa: 0x5D3822, aubergine: 0x663C46)
    static let knob = Color(board: 0xE07A38, cocoa: 0xB5CC98, aubergine: 0xD9A441)
    /// The doorway when someone knocks: its two arches, its knob, and the one knocking.
    static let doorOuter = Color(board: 0xEFD9D6, cocoa: 0x8A3F1C, aubergine: 0x7A2E3A)
    static let doorInner = Color(board: 0xE5BDBE, cocoa: 0xE07A38, aubergine: 0xB5656E)
    static let doorKnob = Color(board: 0x7A2E3A, cocoa: 0xB5CC98, aubergine: 0xD9A441)
    /// A sheet's grabber.
    static let grabber = biscuit

    // The room's own, the same in every look: faces read best on these.
    /// Behind a camera: slate.
    static let slate = Color(hex: 0x32353E)
    static let slateRaised = Color(hex: 0x454A57)
    static let slateLine = Color(hex: 0x576070)
    /// The dock, and the name chips over a full table.
    static let dock = Color(hex: 0x1F1917)
    /// A full table's ground and its buttons.
    static let table = Color(hex: 0x32202B)
    static let tableRaised = Color(hex: 0x4F2F3A)
    static let oat = Color(hex: 0xD6CFC2)
    static let honey = Color(hex: 0xECD094)

    /// Initial shapes' tones, one per person, picked by their id.
    static let seatTones: [Color] = [saffron, Color(hex: 0xA2B3CD), mintTea, fig, pistachio]
}

extension Color {
    init(hex: UInt32, alpha: Double = 1) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255,
            opacity: alpha
        )
    }

    /// A board colour: the cream one in the light, the cocoa or aubergine one in the dark.
    init(board light: UInt32, cocoa: UInt32, aubergine: UInt32) {
        func ui(_ hex: UInt32) -> UIColor {
            UIColor(red: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
        }
        self.init(UIColor { $0.userInterfaceStyle == .dark ? ui(Board.aubergine ? aubergine : cocoa) : ui(light) })
    }

    init(light: UInt32, dark: UInt32) {
        func ui(_ hex: UInt32) -> UIColor {
            UIColor(red: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
        }
        self.init(UIColor { $0.userInterfaceStyle == .dark ? ui(dark) : ui(light) })
    }
}

extension SeatTone {
    /// The pantry swatch each seat tone is drawn in.
    var colour: Color {
        switch self {
        case .saffron: return Cl.saffron
        case .terracotta: return Cl.terracotta
        case .fig: return Cl.fig
        case .blueberry: return Color(hex: 0xA2B3CD)
        case .mintTea: return Cl.mintTea
        case .pistachio: return Cl.pistachio
        case .oat: return Color(hex: 0xD6CFC2)
        }
    }
}

/// Which dark board the app is drawn in. Set from Settings; views rebuild when it changes.
enum Board {
    static var aubergine = UserDefaults.standard.string(forKey: "look") == "aubergine"
}

/// Java's `String.hashCode`, so a person keeps the same tone and shape here as on Android.
func javaHash(_ s: String) -> Int32 {
    var h: Int32 = 0
    for unit in s.utf16 { h = h &* 31 &+ Int32(unit) }
    return h
}

private func floorMod(_ a: Int32, _ n: Int) -> Int {
    let m = Int(a) % n
    return m < 0 ? m + n : m
}

/// A person's seat tone: the one they say, else one picked by their id, the same on every phone.
func seatTone(_ id: String, said: SeatTone? = nil) -> Color {
    said?.colour ?? Cl.seatTones[floorMod(javaHash(id), Cl.seatTones.count)]
}

/// The shape a person sits in, the same for an id on every phone.
func personShape(_ id: String) -> PersonShape {
    PersonShape.all[floorMod(javaHash(id), PersonShape.all.count)]
}

// MARK: Type

/// SF Pro Rounded, at the text styles: Cloche's soft letters, sized by Dynamic Type.
extension Font {
    static func cl(_ style: Font.TextStyle, _ weight: Font.Weight = .regular) -> Font {
        .system(style, design: .rounded, weight: weight)
    }

    /// A fixed size, for the walkthrough's drawn scenes, which scale as pictures.
    static func clFixed(_ size: CGFloat, _ weight: Font.Weight = .bold) -> Font {
        .system(size: size, weight: weight, design: .rounded)
    }
}

// MARK: Shapes

/// The boards' four Expressive shapes (cookie, sunny, clover, burst), as points in percent of
/// the box. Shapes mean people: buttons stay pills, so a shape never reads as a control.
struct PersonShape: Shape {
    let points: [CGPoint]

    init(_ text: String) {
        points = text.split(separator: ",").map { pair in
            let xy = pair.trimmingCharacters(in: .whitespaces).split(separator: " ").compactMap { Double($0) }
            return CGPoint(x: xy[0] / 100, y: xy[1] / 100)
        }
    }

    func path(in rect: CGRect) -> Path {
        var p = Path()
        for (i, pt) in points.enumerated() {
            let at = CGPoint(x: rect.minX + pt.x * rect.width, y: rect.minY + pt.y * rect.height)
            if i == 0 { p.move(to: at) } else { p.addLine(to: at) }
        }
        p.closeSubpath()
        return p
    }

    static let cookie = PersonShape("50.0 0.4,56.2 3.0,61.2 8.0,66.3 10.6,73.0 10.2,80.0 10.9,84.3 15.7,85.4 22.8,86.7 28.8,91.2 32.9,96.9 37.4,98.9 43.6,96.0 50.0,92.3 55.6,92.0 61.2,93.8 68.1,93.0 74.8,87.6 78.8,80.7 80.7,76.0 83.9,73.0 89.8,68.9 95.6,62.6 96.9,55.8 94.2,50.0 92.4,44.2 94.2,37.4 96.9,31.1 95.6,27.0 89.8,24.0 83.9,19.3 80.7,12.4 78.8,7.0 74.8,6.2 68.1,8.0 61.2,7.7 55.6,4.0 50.0,1.1 43.6,3.1 37.4,8.8 32.9,13.3 28.8,14.6 22.8,15.7 15.7,20.0 10.9,27.0 10.2,33.7 10.6,38.8 8.0,43.8 3.0")
    static let sunny = PersonShape("50.0 -0.2,56.3 2.3,61.4 7.6,66.0 11.4,71.9 12.0,79.3 11.8,85.5 14.5,88.2 20.7,88.0 28.0,88.6 34.0,92.4 38.6,97.7 43.7,100.2 50.0,97.7 56.3,92.4 61.4,88.6 66.0,88.0 71.9,88.2 79.3,85.5 85.5,79.3 88.2,71.9 88.0,66.0 88.6,61.4 92.4,56.3 97.7,50.0 100.2,43.7 97.7,38.6 92.4,34.0 88.6,28.1 88.0,20.7 88.2,14.5 85.5,11.8 79.3,12.0 72.0,11.4 66.0,7.6 61.4,2.3 56.3,-0.2 50.0,2.3 43.7,7.6 38.6,11.4 34.0,12.0 28.0,11.8 20.7,14.5 14.5,20.7 11.8,28.0 12.0,34.0 11.4,38.6 7.6,43.7 2.3")
    static let clover = PersonShape("50.0 -3.0,56.8 -1.6,62.8 2.2,67.6 7.5,71.2 13.2,74.3 18.3,77.6 22.4,81.7 25.7,86.8 28.8,92.5 32.4,97.8 37.2,101.6 43.2,103.0 50.0,101.6 56.8,97.8 62.8,92.5 67.6,86.8 71.2,81.7 74.3,77.6 77.6,74.3 81.7,71.2 86.8,67.6 92.5,62.8 97.8,56.8 101.6,50.0 103.0,43.2 101.6,37.2 97.8,32.4 92.5,28.8 86.8,25.7 81.7,22.4 77.6,18.3 74.3,13.2 71.2,7.5 67.6,2.2 62.8,-1.6 56.8,-3.0 50.0,-1.6 43.2,2.2 37.2,7.5 32.4,13.2 28.7,18.3 25.7,22.4 22.4,25.7 18.3,28.7 13.2,32.4 7.5,37.2 2.2,43.2 -1.6")
    static let burst = PersonShape("50.0 1.4,56.0 4.4,61.2 8.1,67.6 7.5,74.3 7.9,78.0 13.5,80.7 19.3,86.5 22.0,92.1 25.7,92.5 32.4,91.9 38.8,95.6 44.0,98.6 50.0,95.6 56.0,91.9 61.2,92.5 67.6,92.1 74.3,86.5 78.0,80.7 80.7,78.0 86.5,74.3 92.1,67.6 92.5,61.2 91.9,56.0 95.6,50.0 98.6,44.0 95.6,38.8 91.9,32.4 92.5,25.7 92.1,22.0 86.5,19.3 80.7,13.5 78.0,7.9 74.3,7.5 67.6,8.1 61.2,4.4 56.0,1.4 50.0,4.4 44.0,8.1 38.8,7.5 32.4,7.9 25.7,13.5 22.0,19.3 19.3,22.0 13.5,25.7 7.9,32.4 7.5,38.8 8.1,44.0 4.4")

    static let all = [cookie, sunny, clover, burst]
}

/// Two letters: the first of each of the first two words, or the first two of a single word.
func initials(_ name: String) -> String {
    let words = name.split(whereSeparator: \.isWhitespace)
    switch words.count {
    case 0: return "?"
    case 1: return String(words[0].prefix(2)).uppercased()
    default: return (String(words[0].prefix(1)) + String(words[1].prefix(1))).uppercased()
    }
}

// MARK: SVG paths

/// The boards' SVG path data as a SwiftUI path: M, L, H, V, Q, T, C, A and Z, absolute and relative.
enum SVGPath {
    static func parse(_ d: String) -> Path {
        var p = Path()
        let tokens = tokenize(d)
        var cmd: Character = "M"
        var current = CGPoint.zero
        var start = CGPoint.zero
        var lastControl: CGPoint?
        var i = 0
        func num() -> CGFloat {
            defer { i += 1 }
            if case .number(let v) = tokens[i] { return v }
            return 0
        }
        func hasNumber() -> Bool {
            if i < tokens.count, case .number = tokens[i] { return true }
            return false
        }
        while i < tokens.count {
            if case .command(let c) = tokens[i] {
                cmd = c
                i += 1
                if c == "Z" || c == "z" {
                    p.closeSubpath()
                    current = start
                    lastControl = nil
                    continue
                }
            }
            guard hasNumber() else { i += 1; continue }
            let rel = cmd.isLowercase
            let base = rel ? current : .zero
            switch cmd.uppercased().first! {
            case "M":
                let pt = CGPoint(x: base.x + num(), y: base.y + num())
                p.move(to: pt)
                current = pt
                start = pt
                cmd = rel ? "l" : "L"
                lastControl = nil
            case "L":
                let pt = CGPoint(x: base.x + num(), y: base.y + num())
                p.addLine(to: pt)
                current = pt
                lastControl = nil
            case "H":
                let pt = CGPoint(x: (rel ? current.x : 0) + num(), y: current.y)
                p.addLine(to: pt)
                current = pt
                lastControl = nil
            case "V":
                let pt = CGPoint(x: current.x, y: (rel ? current.y : 0) + num())
                p.addLine(to: pt)
                current = pt
                lastControl = nil
            case "Q":
                let c = CGPoint(x: base.x + num(), y: base.y + num())
                let pt = CGPoint(x: base.x + num(), y: base.y + num())
                p.addQuadCurve(to: pt, control: c)
                current = pt
                lastControl = c
            case "T":
                let c = lastControl.map { CGPoint(x: 2 * current.x - $0.x, y: 2 * current.y - $0.y) } ?? current
                let pt = CGPoint(x: base.x + num(), y: base.y + num())
                p.addQuadCurve(to: pt, control: c)
                current = pt
                lastControl = c
            case "C":
                let c1 = CGPoint(x: base.x + num(), y: base.y + num())
                let c2 = CGPoint(x: base.x + num(), y: base.y + num())
                let pt = CGPoint(x: base.x + num(), y: base.y + num())
                p.addCurve(to: pt, control1: c1, control2: c2)
                current = pt
                lastControl = nil
            case "A":
                let rx = num(), ry = num(), turn = num(), large = num() != 0, sweep = num() != 0
                let pt = CGPoint(x: base.x + num(), y: base.y + num())
                arc(&p, from: current, to: pt, rx: rx, ry: ry, degrees: turn, large: large, sweep: sweep)
                current = pt
                lastControl = nil
            default:
                i += 1
            }
        }
        return p
    }

    private enum Token { case command(Character), number(CGFloat) }

    private static func tokenize(_ d: String) -> [Token] {
        var out: [Token] = []
        var numberText = ""
        func flush() {
            if !numberText.isEmpty, let v = Double(numberText) { out.append(.number(CGFloat(v))) }
            numberText = ""
        }
        for ch in d {
            if ch.isLetter && ch != "e" && ch != "E" {
                flush()
                out.append(.command(ch))
            } else if ch == "-" && !numberText.isEmpty && !numberText.hasSuffix("e") {
                flush()
                numberText = "-"
            } else if ch == "." && numberText.contains(".") {
                flush()
                numberText = "."
            } else if ch.isNumber || ch == "." || ch == "-" || ch == "e" || ch == "E" {
                numberText.append(ch)
            } else {
                flush()
            }
        }
        flush()
        return out
    }

    /// An SVG elliptical arc, as cubic curves (the endpoint to centre conversion of SVG 1.1 F.6.5).
    private static func arc(_ p: inout Path, from a: CGPoint, to b: CGPoint, rx rx0: CGFloat, ry ry0: CGFloat, degrees: CGFloat, large: Bool, sweep: Bool) {
        if a == b { return }
        var rx = abs(rx0), ry = abs(ry0)
        if rx == 0 || ry == 0 { p.addLine(to: b); return }
        let phi = degrees * .pi / 180
        let cosP = cos(phi), sinP = sin(phi)
        let dx = (a.x - b.x) / 2, dy = (a.y - b.y) / 2
        let x1 = cosP * dx + sinP * dy
        let y1 = -sinP * dx + cosP * dy
        let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry)
        if lambda > 1 { rx *= sqrt(lambda); ry *= sqrt(lambda) }
        let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1
        let den = rx * rx * y1 * y1 + ry * ry * x1 * x1
        var k = sqrt(max(0, num / den))
        if large == sweep { k = -k }
        let cx1 = k * rx * y1 / ry
        let cy1 = -k * ry * x1 / rx
        let cx = cosP * cx1 - sinP * cy1 + (a.x + b.x) / 2
        let cy = sinP * cx1 + cosP * cy1 + (a.y + b.y) / 2
        func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
            let dot = ux * vx + uy * vy
            let len = sqrt(ux * ux + uy * uy) * sqrt(vx * vx + vy * vy)
            var ang = acos(max(-1, min(1, dot / len)))
            if ux * vy - uy * vx < 0 { ang = -ang }
            return ang
        }
        let theta1 = angle(1, 0, (x1 - cx1) / rx, (y1 - cy1) / ry)
        var delta = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry)
        if !sweep && delta > 0 { delta -= 2 * .pi }
        if sweep && delta < 0 { delta += 2 * .pi }
        let segments = Int(ceil(abs(delta) / (.pi / 2)))
        let step = delta / CGFloat(segments)
        let t = 4 / 3 * tan(step / 4)
        var theta = theta1
        func point(_ ang: CGFloat) -> CGPoint {
            let x = rx * cos(ang), y = ry * sin(ang)
            return CGPoint(x: cx + cosP * x - sinP * y, y: cy + sinP * x + cosP * y)
        }
        func derivative(_ ang: CGFloat) -> CGPoint {
            let x = -rx * sin(ang), y = ry * cos(ang)
            return CGPoint(x: cosP * x - sinP * y, y: sinP * x + cosP * y)
        }
        for _ in 0..<segments {
            let next = theta + step
            let p0 = point(theta), p3 = point(next)
            let d0 = derivative(theta), d3 = derivative(next)
            p.addCurve(
                to: p3,
                control1: CGPoint(x: p0.x + t * d0.x, y: p0.y + t * d0.y),
                control2: CGPoint(x: p3.x - t * d3.x, y: p3.y - t * d3.y)
            )
            theta = next
        }
    }
}

/// An SVG path in its own units, scaled into the rect from `box` (its view box).
struct DrawnPath: Shape {
    let path: Path
    let box: CGRect

    init(_ d: String, box: CGRect) {
        path = SVGPath.parse(d)
        self.box = box
    }

    func path(in rect: CGRect) -> Path {
        let k = min(rect.width / box.width, rect.height / box.height)
        let t = CGAffineTransform(translationX: rect.midX - box.midX * k, y: rect.midY - box.midY * k).scaledBy(x: k, y: k)
        return path.applying(t)
    }
}

// MARK: Motion

/// The boards' easings, as CSS cubic-bezier curves.
struct Bezier {
    let x1, y1, x2, y2: Double

    /// Pop, go, lift and knock.
    static let spring = Bezier(x1: 0.3, y1: 1.5, x2: 0.5, y2: 1)
    /// Rise, draw and the sun.
    static let glide = Bezier(x1: 0.22, y1: 1, x2: 0.36, y2: 1)
    /// The lid shutting.
    static let shut = Bezier(x1: 0.3, y1: 1.3, x2: 0.5, y2: 1)
    static let fall = Bezier(x1: 0.42, y1: 0, x2: 1, y2: 1)

    func callAsFunction(_ t: Double) -> Double {
        if t <= 0 { return 0 }
        if t >= 1 { return 1 }
        // Solve x(s) = t by Newton's method, then read y(s).
        var s = t
        for _ in 0..<8 {
            let x = curve(s, x1, x2) - t
            let dx = slope(s, x1, x2)
            if abs(x) < 1e-5 || dx == 0 { break }
            s -= x / dx
        }
        return curve(s, y1, y2)
    }

    private func curve(_ s: Double, _ a: Double, _ b: Double) -> Double {
        3 * (1 - s) * (1 - s) * s * a + 3 * (1 - s) * s * s * b + s * s * s
    }

    private func slope(_ s: Double, _ a: Double, _ b: Double) -> Double {
        3 * (1 - s) * (1 - s) * a + 6 * (1 - s) * s * (b - a) + 3 * s * s * (1 - b)
    }
}

/// How far into a movement that starts at `start` and lasts `length` seconds the clock `t` is.
func span(_ t: Double, _ start: Double, _ length: Double, _ ease: Bezier) -> Double {
    ease(min(max((t - start) / length, 0), 1))
}

/// The boards' pop: from a third the size, turned back 40 degrees, past full size, then home.
func popGrow(_ p: Double) -> Double { 0.3 + 0.7 * p }
func popTurn(_ p: Double) -> Double { -40 * (1 - p) }
