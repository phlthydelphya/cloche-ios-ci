import SwiftUI

/// The cloche: knob, dome and plate, as in the app icon.
struct ClocheMark: View {
    var size: CGFloat = 64

    var body: some View {
        VStack(spacing: size * 0.04) {
            Circle()
                .fill(Cl.ink)
                .frame(width: size * 0.16, height: size * 0.16)
            UnevenRoundedRectangle(topLeadingRadius: size * 0.36, bottomLeadingRadius: size * 0.04,
                                   bottomTrailingRadius: size * 0.04, topTrailingRadius: size * 0.36)
                .fill(Cl.ink)
                .frame(width: size * 0.72, height: size * 0.5)
            Capsule()
                .fill(Cl.tangerine)
                .frame(width: size * 0.9, height: size * 0.11)
        }
        .accessibilityHidden(true)
    }
}

/// The wordmark beside the mark, for the welcome and Home.
struct Wordmark: View {
    var body: some View {
        HStack(spacing: 12) {
            ClocheMark(size: 40)
            Text("Cloche")
                .font(.system(size: 34, weight: .semibold, design: .rounded))
                .foregroundStyle(Cl.ink)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Cloche")
    }
}

/// A panel on the cream or cocoa ground.
struct Panel<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 14) { content }
            .padding(22)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Cl.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Cl.hairline))
    }
}

/// The dock's round buttons: an SF Symbol on the dark dock, lit while `on`.
struct DockButton: View {
    let symbol: String
    let label: String
    var on = true
    var tint: Color? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 17, weight: .medium))
                .frame(width: 44, height: 44)
                .foregroundStyle(on ? Color.white : Color.white.opacity(0.85))
                .background(tint ?? (on ? Color.white.opacity(0.14) : Cl.wine), in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
    }
}

/// One person's seat on the stage: their camera when it sends, else their initial on slate.
struct SeatView: View {
    let person: Person
    let frame: Pictures.Frame?
    let speaking: Bool
    /// This member's own seat shows the camera's preview, not the engine's copy.
    var preview: AnyView? = nil

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            Rectangle().fill(Cl.slate)
            if let preview, person.camera != false {
                preview
            } else if let frame, person.camera != false {
                Image(decorative: frame.image, scale: 1)
                    .resizable()
                    .scaledToFill()
                    .rotationEffect(.degrees(Double(frame.degrees)))
            } else {
                GeometryReader { geo in
                    let side = min(84, geo.size.height * 0.45)
                    Circle()
                        .fill(toneColour(person))
                        .frame(width: side, height: side)
                        .overlay(Text(initial).font(.system(size: side * 0.4, weight: .semibold, design: .rounded)).foregroundStyle(Cl.chocolate))
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            HStack(spacing: 6) {
                if person.mic == false {
                    Image(systemName: "mic.slash.fill").foregroundStyle(Cl.tangerine)
                }
                if person.hand {
                    Image(systemName: "hand.raised.fill").foregroundStyle(Cl.saffron)
                }
                Text(person.you ? "\(displayName) (you)" : displayName)
                    .lineLimit(1)
            }
            .font(.callout.weight(.medium))
            .foregroundStyle(.white)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Cl.dock.opacity(0.78), in: Capsule())
            .padding(10)
        }
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(speaking ? Cl.tangerine : Color.clear, lineWidth: 3)
        )
        .accessibilityElement(children: .combine)
    }

    private var displayName: String { person.name ?? "Guest" }

    private var initial: String { String(displayName.prefix(1)).uppercased() }
}
