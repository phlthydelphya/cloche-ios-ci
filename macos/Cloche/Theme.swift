import SwiftUI

/// The Linear Tangerine tokens (design/cloche-ds/colors.css in cloche-windows), the same the
/// iOS, Android, Linux and Windows apps draw with. Light is the cream board; dark is the
/// iPhone boards' cocoa. Each adaptive token resolves against the view's own color scheme,
/// so a window, a preview and a rendered screenshot all pick the same one.
enum Cl {
    static let whippedCream = Color(hex: 0xFBF6EE)
    static let cream = Color(hex: 0xEFE4D3)
    static let cocoa = Color(hex: 0x745343)
    static let chocolate = Color(hex: 0x3E2A22)
    static let tangerine = Color(hex: 0xF28C38)
    static let burntTangerine = Color(hex: 0xB8471A)
    static let paprika = Color(hex: 0x9C3B17)
    static let pistachio = Color(hex: 0xB5CC98)
    static let saffron = Color(hex: 0xD9A441)
    static let fig = Color(hex: 0xD19FA4)
    static let mintTea = Color(hex: 0x9CC9C1)
    static let terracotta = Color(hex: 0xE07A38)
    static let wine = Color(hex: 0x7A2E3A)

    static let ground = Duo(light: 0xFBF6EE, dark: 0x1F1917)
    static let ink = Duo(light: 0x3E2A22, dark: 0xFBF6EE)
    static let inkSoft = Duo(light: 0x745343, dark: 0xBDB8B2)
    static let surface = Duo(light: 0xEFE4D3, dark: 0x462C1E)
    static let surfaceRaised = Duo(light: 0xE8D8B8, dark: 0x5D3822)
    static let hairline = Duo(light: 0xE3D6C3, dark: 0x553420)
    static let accent = Duo(light: 0xB8471A, dark: 0xF28C38)
    static let error = Duo(light: 0x9C3B17, dark: 0xF28C38)
    /// Home's dome, its inner dome and its knob.
    static let dome = Duo(light: 0xF3E2BF, dark: 0x462C1E)
    static let domeInner = Duo(light: 0xECD094, dark: 0x704225)
    static let knob = Duo(light: 0xE07A38, dark: 0xB5CC98)

    // The room's own, the same in every look: faces read best on these.
    static let slate = Color(hex: 0x32353E)
    static let slateRaised = Color(hex: 0x454A57)
    static let dock = Color(hex: 0x1F1917)
    static let table = Color(hex: 0x32202B)
    static let tableRaised = Color(hex: 0x4F2F3A)
}

/// A token with a light and a dark value, chosen by the color scheme where it is drawn.
struct Duo: ShapeStyle {
    let light: Color
    let dark: Color

    init(light: UInt32, dark: UInt32) {
        self.light = Color(hex: light)
        self.dark = Color(hex: dark)
    }

    func resolve(in environment: EnvironmentValues) -> Color {
        environment.colorScheme == .dark ? dark : light
    }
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
}

extension SeatTone {
    /// The pantry swatch each seat tone is drawn in, as on iOS.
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

/// Java's `String.hashCode`, so a person keeps the same tone here as on Android and iOS.
func javaHash(_ s: String) -> Int32 {
    var h: Int32 = 0
    for unit in s.utf16 { h = h &* 31 &+ Int32(unit) }
    return h
}

/// The tone a person is drawn in: the one they chose, else one picked by their id.
func toneColour(_ person: Person) -> Color {
    if let tone = person.tone { return tone.colour }
    let tones: [Color] = [Cl.saffron, Color(hex: 0xA2B3CD), Cl.mintTea, Cl.fig, Cl.pistachio]
    let m = Int(javaHash(person.id)) % tones.count
    return tones[m < 0 ? m + tones.count : m]
}

/// How Cloche looks on this Mac, from Settings.
enum Look: String, CaseIterable, Identifiable {
    case system, cream, cocoa

    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: return "Match the Mac"
        case .cream: return "Cream"
        case .cocoa: return "Cocoa"
        }
    }

    var scheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .cream: return .light
        case .cocoa: return .dark
        }
    }
}
