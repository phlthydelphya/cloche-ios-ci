import SwiftUI

/// The walkthrough the first time Cloche opens: an evening in a room, in six parts, as the
/// other apps tell it. Then Home, with the tour if the person asks for it.
struct WelcomeView: View {
    @EnvironmentObject private var model: MacModel
    @State private var part = 0

    private static let parts: [(symbol: String, title: String, line: String)] = [
        ("sparkles", "Come on in.", "Cloche is a small room for you and your people. Come and see how an evening in one goes."),
        ("plus.bubble", "You open a room.", "Call it what you like, then send the invite to the people you want there. No one needs an account."),
        ("door.left.hand.closed", "Ada knocks.", "You see who it is before they're in. Nobody comes in until you say so."),
        ("lock.shield", "Read it to each other.", "This is your room code. If yours match, it's only you and your people in here. Everything is encrypted before it leaves your Mac."),
        ("person.3", "Stay as long as you like.", "Talk, show your screen, raise a hand. The room is yours until you step out of it."),
        ("moon.stars", "Everyone steps out, and the room is gone.", "No recording, and no messages kept. Next time starts with a fresh room."),
    ]

    var body: some View {
        let p = Self.parts[part]
        VStack(spacing: 26) {
            HStack {
                Spacer()
                if part < Self.parts.count - 1 {
                    Button("Skip to the Tour") { model.finishWelcome(tour: true) }
                        .buttonStyle(.link)
                }
            }
            Spacer()
            ZStack {
                Circle().fill(Cl.surface).frame(width: 150, height: 150)
                if part == 0 {
                    ClocheMark(size: 84)
                } else {
                    Image(systemName: p.symbol).font(.system(size: 60, weight: .regular)).foregroundStyle(Cl.accent)
                }
            }
            if part == 3 {
                Text("4821 9370")
                    .font(.system(size: 30, weight: .semibold, design: .monospaced))
                    .padding(.horizontal, 18)
                    .padding(.vertical, 8)
                    .background(Cl.surface, in: Capsule())
            }
            VStack(spacing: 12) {
                Text(p.title)
                    .font(.system(size: 40, weight: .semibold, design: .rounded))
                Text(p.line)
                    .font(.title3)
                    .foregroundStyle(Cl.inkSoft)
                    .frame(maxWidth: 560)
            }
            .multilineTextAlignment(.center)
            Spacer()
            HStack(spacing: 8) {
                ForEach(0..<Self.parts.count, id: \.self) { i in
                    Circle().fill(i == part ? AnyShapeStyle(Cl.accent) : AnyShapeStyle(Cl.hairline)).frame(width: 8, height: 8)
                }
            }
            .accessibilityElement()
            .accessibilityLabel("Part \(part + 1) of \(Self.parts.count)")
            HStack {
                if part > 0 {
                    Button("Back") { part -= 1 }
                        .keyboardShortcut(.leftArrow, modifiers: [])
                }
                Spacer()
                if part < Self.parts.count - 1 {
                    Button(part == 0 ? "Start the Evening" : "Next") { part += 1 }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("Show Me Around") { model.finishWelcome(tour: true) }
                    Button("Open Your First Room") { model.finishWelcome(tour: false) }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                }
            }
            .controlSize(.large)
            .frame(maxWidth: 640)
        }
        .padding(40)
    }
}

/// The tour: five stops through Cloche, in a sheet over Home.
struct TourView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var stop = 0

    private static let stops: [(symbol: String, title: String, line: String)] = [
        ("arrow.triangle.branch", "Two ways in", "Host opens a room of your own. Knock takes you to someone else's, with the invite they sent."),
        ("video", "Look before you go in", "Only you can see this. Check your camera and mic, or rest either one. You can go in with both resting."),
        ("door.left.hand.open", "Who's at the door", "Knocks wait in the Door tab beside the room. Let them in, ask them to wait, or say not today. You can leave a note on the door, too."),
        ("sidebar.trailing", "The room's four tools", "People, Chat, Door and Room open beside the stage from the toolbar. The room code under the title shows it's only you and your people."),
        ("menubar.dock.rectangle", "Everything within reach", "The dock holds your mic, camera, effects, screen, hand, reactions and captions. The Room menu has the same with keys. Step out is always at the end."),
    ]

    var body: some View {
        let s = Self.stops[stop]
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Stop \(stop + 1) of \(Self.stops.count)").font(.caption).foregroundStyle(Cl.inkSoft)
                Spacer()
                Button("Done") { dismiss() }.buttonStyle(.link)
            }
            Image(systemName: s.symbol).font(.system(size: 36)).foregroundStyle(Cl.accent)
            Text(s.title).font(.system(size: 26, weight: .semibold, design: .rounded))
            Text(s.line).foregroundStyle(Cl.inkSoft).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            HStack {
                if stop > 0 { Button("Back") { stop -= 1 } }
                Spacer()
                Button(stop < Self.stops.count - 1 ? "Next" : "Got It") {
                    if stop < Self.stops.count - 1 { stop += 1 } else { dismiss() }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(28)
        .frame(width: 460, height: 320)
        .background(Cl.ground)
        .foregroundStyle(Cl.ink)
        .tint(Cl.accent)
    }
}
