import SwiftUI

/// The Cloche mark: the dome over the plate, with its knob (the marks' Cloche, on a 24 grid).
struct ClocheMark: View {
    var ink: Color = Cl.ink
    var accent: Color = Cl.accent
    var lineWidth: CGFloat = 2

    private static let box = CGRect(x: 0, y: 0, width: 24, height: 24)
    private static let dome = "M4.85 18.63 A7.5 7.5 0 1 1 19.15 18.63 M10.25 3.37 A1.75 1.75 0 1 0 13.75 3.37 A1.75 1.75 0 1 0 10.25 3.37 Z"
    private static let plate = "M2.75 22.38 H21.25"

    var body: some View {
        GeometryReader { g in
            let w = lineWidth * g.size.width / 24
            ZStack {
                DrawnPath(Self.dome, box: Self.box).stroke(ink, style: StrokeStyle(lineWidth: w, lineCap: .round, lineJoin: .round))
                DrawnPath(Self.plate, box: Self.box).stroke(accent, style: StrokeStyle(lineWidth: w, lineCap: .round))
            }
        }
        .aspectRatio(1, contentMode: .fit)
        .accessibilityHidden(true)
    }
}

/// The press of M3 Expressive, kept for Cloche's pills: a little smaller and squarer while held.
struct PillStyle: ButtonStyle {
    enum Kind { case primary, outline, soft, danger }
    var kind: Kind = .primary
    var height: CGFloat = 56
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed
        let shape = RoundedRectangle(cornerRadius: pressed ? 16 : height / 2, style: .continuous)
        configuration.label
            .font(.cl(.headline, kind == .primary ? .heavy : .bold))
            .multilineTextAlignment(.center)
            .padding(.horizontal, 20)
            .frame(maxWidth: .infinity, minHeight: height)
            .foregroundStyle(foreground)
            .background(shape.fill(fill))
            .overlay(shape.strokeBorder(border, lineWidth: kind == .outline || kind == .danger ? 2 : 0))
            .contentShape(shape)
            .scaleEffect(pressed ? 0.97 : 1)
            .opacity(enabled ? 1 : 0.4)
            .animation(.spring(response: 0.32, dampingFraction: 0.55), value: pressed)
    }

    private var fill: Color {
        switch kind {
        case .primary: return Cl.tangerine
        case .soft: return Cl.surface
        case .outline, .danger: return .clear
        }
    }

    private var foreground: Color {
        switch kind {
        case .primary: return Cl.nightChocolate
        case .danger: return Cl.tangerine
        default: return Cl.ink
        }
    }

    private var border: Color {
        switch kind {
        case .danger: return Cl.tangerine
        default: return Cl.ink
        }
    }
}

struct PrimaryPill: View {
    let title: String
    var enabled = true
    let action: () -> Void

    init(_ title: String, enabled: Bool = true, action: @escaping () -> Void) {
        self.title = title
        self.enabled = enabled
        self.action = action
    }

    var body: some View {
        Button(title, action: action).buttonStyle(PillStyle(kind: .primary)).disabled(!enabled)
    }
}

struct OutlinePill: View {
    let title: String
    var kind: PillStyle.Kind = .outline
    var enabled = true
    let action: () -> Void

    init(_ title: String, kind: PillStyle.Kind = .outline, enabled: Bool = true, action: @escaping () -> Void) {
        self.title = title
        self.kind = kind
        self.enabled = enabled
        self.action = action
    }

    var body: some View {
        Button(title, action: action).buttonStyle(PillStyle(kind: kind, height: 50)).disabled(!enabled)
    }
}

/**
 A round call button (the boards' dock): 52 points, no word under it, its name said to
 VoiceOver. On, it is raised avocado with a cream symbol; resting, it turns whipped cream with
 the resting symbol, so a resting mic reads at a glance. `on` nil: an action, not a switch.
 `lit`: an action that is on, such as a raised hand, in limoncello.
 */
struct CallButton: View {
    let symbol: String
    let label: String
    var on: Bool?
    var lit = false
    var badge = 0
    var size: CGFloat = 52
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let resting = on == false
        let fill: Color = lit ? Cl.limoncello : resting ? Cl.whippedCream : on == true ? Cl.avocadoRaised : .clear
        let ink: Color = lit || resting ? Cl.chocolate : Cl.whippedCream
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: size * 0.38, weight: .semibold))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(ink)
                .frame(width: size, height: size)
                .background(Circle().fill(fill))
                .overlay(alignment: .topTrailing) {
                    if badge > 0 { CountBadge(count: badge).offset(x: 4, y: -4) }
                }
        }
        .buttonStyle(PressStyle())
        .opacity(enabled ? 1 : 0.4)
        .accessibilityLabel(badge > 0 ? "\(label), \(badge) waiting for you" : label)
        .accessibilityValue(on.map { $0 ? "On" : "Off" } ?? "")
    }
}

/// A small press: shrink a little and spring back.
struct PressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.94 : 1)
            .animation(.spring(response: 0.32, dampingFraction: 0.55), value: configuration.isPressed)
    }
}

/// A count on a tangerine pill.
struct CountBadge: View {
    let count: Int
    var body: some View {
        Text(count > 9 ? "9+" : "\(count)")
            .font(.cl(.caption, .heavy))
            .foregroundStyle(Cl.nightChocolate)
            .padding(.horizontal, 5)
            .frame(minWidth: 22, minHeight: 22)
            .background(Capsule().fill(Cl.tangerine))
            .accessibilityHidden(true)
    }
}

/// Step out: leaving the room, its own terracotta pill apart from tangerine.
struct StepOutButton: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: "door.left.hand.open")
                .font(.system(size: 20, weight: .semibold))
                .foregroundStyle(Cl.nightChocolate)
                .frame(width: 60, height: 52)
                .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(Cl.terracotta))
        }
        .buttonStyle(PressStyle())
        .accessibilityLabel("Step out")
    }
}

/// A person's initials on their seat tone, in one of the four shapes, picked by their id.
struct Initial: View {
    let id: String
    let name: String
    let size: CGFloat
    var tone: SeatTone?

    var body: some View {
        Text(initials(name))
            .font(.clFixed(size * 0.3))
            .foregroundStyle(Cl.nightChocolate)
            .frame(width: size, height: size)
            .background(personShape(id).fill(seatTone(id, said: tone)))
            .accessibilityHidden(true)
    }
}

/// The caps label (cl-type-label): the only capitals, never smaller than 12.
struct CapsLabel: View {
    let text: String
    var color: Color = Cl.inkSoft
    init(_ text: String, color: Color = Cl.inkSoft) {
        self.text = text
        self.color = color
    }
    var body: some View {
        Text(text.uppercased()).font(.cl(.caption, .bold)).tracking(0.96).foregroundStyle(color)
    }
}

/// A page's one heading: large, bold, drawn a little tight.
struct Heading: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View {
        Text(text).font(.board(34)).tracking(-1.2).foregroundStyle(Cl.ink).fixedSize(horizontal: false, vertical: true).accessibilityAddTraits(.isHeader)
    }
}

struct BodyText: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View {
        Text(text).font(.cl(.body)).foregroundStyle(Cl.inkSoft).fixedSize(horizontal: false, vertical: true)
    }
}

/// A back chevron and the screen's label, as a navigation bar would put it.
struct BackLabel: View {
    let text: String
    let onBack: () -> Void
    init(_ text: String, onBack: @escaping () -> Void) {
        self.text = text
        self.onBack = onBack
    }
    var body: some View {
        HStack(spacing: 8) {
            Button(action: onBack) {
                Image(systemName: "chevron.backward")
                    .font(.system(size: 17, weight: .semibold))
                    .frame(width: 44, height: 44)
                    .background(Circle().fill(Cl.surface))
            }
            .buttonStyle(PressStyle())
            .accessibilityLabel("Back")
            CapsLabel(text)
            Spacer()
        }
        .foregroundStyle(Cl.ink)
    }
}

/// A field with its label above and its help under it (the boards' fields).
struct LabeledField: View {
    let label: String
    @Binding var text: String
    var help: String?
    var placeholder = ""
    var error: String?
    var keyboard: UIKeyboardType = .default
    var capitalization: TextInputAutocapitalization = .sentences
    var submit: SubmitLabel = .done
    var onSubmit: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.cl(.subheadline, .bold)).foregroundStyle(Cl.ink)
            TextField(placeholder, text: $text)
                .font(.cl(.body))
                .keyboardType(keyboard)
                .textInputAutocapitalization(capitalization)
                .autocorrectionDisabled(keyboard == .URL)
                .submitLabel(submit)
                .onSubmit(onSubmit)
                .padding(.horizontal, 16)
                .frame(minHeight: 52)
                .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Cl.field))
                .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(error == nil ? Cl.hairline : Cl.error, lineWidth: error == nil ? 1 : 2))
                .accessibilityLabel(label)
            if let error {
                Text(error).font(.cl(.subheadline, .semibold)).foregroundStyle(Cl.error)
            } else if let help {
                Text(help).font(.cl(.caption)).foregroundStyle(Cl.inkSoft)
            }
        }
    }
}

/// A screen's column outside the room: centred, scrolling, clear of the keyboard and the bars.
struct HomePage<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        GeometryReader { g in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) { content() }
                    .padding(24)
                    .frame(maxWidth: 480)
                    .frame(minHeight: g.size.height, alignment: .top)
                    .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .background(Cl.ground.ignoresSafeArea())
        .foregroundStyle(Cl.ink)
        .tint(Cl.tangerine)
    }
}

/// The mark on what is part of Together, the paid tier.
struct TogetherBadge: View {
    var body: some View {
        CapsLabel("Together", color: Cl.chocolate)
            .padding(.horizontal, 8)
            .padding(.vertical, 2)
            .background(Capsule().fill(Cl.tangerine))
    }
}

/// A row in a sheet's card: a title, a line under it, and what sits at its end.
struct SheetRow<End: View>: View {
    let title: String
    var detail: String?
    @ViewBuilder var end: () -> End

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.cl(.body, .bold))
                if let detail { Text(detail).font(.cl(.subheadline)).foregroundStyle(Cl.inkSoft) }
            }
            Spacer(minLength: 8)
            end()
        }
        .frame(minHeight: 44)
    }
}

/// A section's card: a caps label over a rounded card of rows.
struct Card<Content: View>: View {
    var title: String?
    var ground: Color = Cl.surface
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title { CapsLabel(title).padding(.leading, 4) }
            VStack(alignment: .leading, spacing: 12) { content() }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 24, style: .continuous).fill(ground))
        }
    }
}
