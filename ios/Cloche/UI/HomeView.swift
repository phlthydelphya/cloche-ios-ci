import SwiftUI
import UIKit

/**
 Home (the boards' two doors): a greeting, then Host and Knock as two cards. Host opens getting
 ready; Knock takes an invite link from the clipboard, or asks for one in its card.
 */
struct HomeView: View {
    @ObservedObject var model: CallModel
    var initial = ""
    let onSettings: () -> Void

    @State private var knocking = false
    @State private var link = ""
    @State private var sharedIn = false
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HomePage {
            HStack(spacing: 8) {
                ClocheMark().frame(width: 28, height: 28)
                Text("Cloche").font(.cl(.title3, .bold))
                Spacer()
                Button(action: onSettings) {
                    Image(systemName: "gearshape")
                        .font(.system(size: 19, weight: .semibold))
                        .frame(width: 44, height: 44)
                        .background(Circle().fill(Cl.surface))
                }
                .buttonStyle(PressStyle())
                .accessibilityLabel("Preferences")
            }
            .frame(minHeight: 48)

            VStack(alignment: .leading, spacing: 6) {
                Heading(String(greeting(model.name).dropLast()))
                Text("Keep your friends cloche.").font(.cl(.title3)).foregroundStyle(Cl.inkSoft)
            }
            .padding(.top, 8)

            DoorCard(word: "Host", symbol: "plus.bubble", line: "Start a room and choose who comes in.", ground: Cl.surfaceRaised) {
                PrimaryPill("Pull up a chair") { model.toHostRoom(model.hostServer) }
                    .accessibilityIdentifier("host")
            }
            .tourMark("Host")

            DoorCard(word: "Knock", symbol: "door.left.hand.closed", line: "With your invite link.", ground: Cl.surface) {
                if knocking {
                    KnockPanel(link: $link, sharedIn: sharedIn, model: model) {
                        knocking = false
                        link = ""
                    }
                } else {
                    Button("Knock", action: knock)
                        .buttonStyle(KnockStyle())
                }
            }
            .tourMark("Knock")

            Spacer(minLength: 24)
            HStack(spacing: 8) {
                Image(systemName: "lock.fill").font(.caption)
                Text("Privacy never costs extra.").font(.cl(.caption))
            }
            .foregroundStyle(Cl.inkSoft)
            .frame(maxWidth: .infinity)
        }
        .onAppear {
            if !initial.isEmpty {
                link = initial
                sharedIn = true
                knocking = true
            }
        }
    }

    /// Knock: the copied invite goes straight to getting ready; else the card asks for the link.
    private func knock() {
        let copied = UIPasteboard.general.hasURLs || UIPasteboard.general.hasStrings
            ? (UIPasteboard.general.url?.absoluteString ?? UIPasteboard.general.string ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            : ""
        if model.isInvite(copied) || model.isRoomLink(copied) {
            model.toGreenRoom(copied)
        } else {
            link = ""
            sharedIn = false
            knocking = true
        }
    }
}

/// The Knock card's own button: whipped cream with a hairline, apart from Host's tangerine.
private struct KnockStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: configuration.isPressed ? 16 : 28, style: .continuous)
        configuration.label
            .font(.cl(.headline, .bold))
            .frame(maxWidth: .infinity, minHeight: 56)
            .foregroundStyle(Cl.ink)
            .background(shape.fill(Cl.ground))
            .overlay(shape.strokeBorder(Cl.hairline, lineWidth: 1))
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.spring(response: 0.32, dampingFraction: 0.55), value: configuration.isPressed)
    }
}

/// One of Home's two doors: its word with its symbol on a tile, a line under it, then what it does.
private struct DoorCard<Action: View>: View {
    let word: String
    let symbol: String
    let line: String
    let ground: Color
    @ViewBuilder let action: () -> Action

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text(word).font(.cl(.title, .bold))
                Spacer()
                Image(systemName: symbol)
                    .font(.system(size: 24, weight: .semibold))
                    .foregroundStyle(Cl.accent)
                    .frame(width: 56, height: 56)
                    .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(Cl.ground))
                    .accessibilityHidden(true)
            }
            Text(line).font(.cl(.body)).foregroundStyle(Cl.inkSoft)
            action()
        }
        .padding(22)
        .background(RoundedRectangle(cornerRadius: 32, style: .continuous).fill(ground))
    }
}

/// Knock, asking for the link, inside the Knock card: the field, then Cancel and Knock as a pair.
private struct KnockPanel: View {
    @Binding var link: String
    let sharedIn: Bool
    @ObservedObject var model: CallModel
    let onCancel: () -> Void

    var body: some View {
        let valid = model.isInvite(link) || model.isRoomLink(link)
        VStack(spacing: 10) {
            LabeledField(
                label: "Invite link",
                text: $link,
                help: sharedIn ? "The invite you were sent. Knock when you're ready." : "No link was copied. Paste the one you were sent.",
                placeholder: "getcloche.app/r/…",
                error: !link.isEmpty && !valid ? "That isn't a Cloche invite link." : nil,
                keyboard: .URL,
                capitalization: .never,
                submit: .go
            ) { if valid { model.toGreenRoom(link) } }
            HStack(spacing: 4) {
                Button("Cancel", action: onCancel).buttonStyle(PillStyle(kind: .outline))
                Button("Knock") { model.toGreenRoom(link) }.buttonStyle(PillStyle(kind: .primary)).disabled(!valid)
            }
        }
    }
}
