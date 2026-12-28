import SwiftUI
import UIKit

/**
 Home, as the phone boards draw it: the sunrise over the cloche, "nobody's listening.", then the
 two doors. Open your room goes to getting ready as the host; the link field and Knock take an
 invite, pasted, shared in or copied.
 */
struct HomeView: View {
    @ObservedObject var model: CallModel
    var initial = ""
    let onSettings: () -> Void

    @State private var link = ""
    @State private var problem: String?
    @FocusState private var typing: Bool

    var body: some View {
        GeometryReader { g in
            let sky = min(352, max(220, g.size.height * 0.40))
            ScrollView(showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    ZStack(alignment: .top) {
                        Sunrise().frame(height: sky)
                        header.padding(.top, 8)
                    }
                    .frame(height: sky)
                    Horizon().padding(.horizontal, -24)
                    VStack(alignment: .leading, spacing: 16) {
                        BoardHeading(text: "nobody’s\n", lit: "listening.", size: min(62, g.size.width * 0.159), alignment: .leading)
                            .padding(.top, 32)
                        Text("Not even us. Video rooms for people you actually invited.")
                            .font(.board(17, .semibold))
                            .foregroundStyle(Cl.inkSoft)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 12)
                        BoardPill("open your room", symbol: "door.left.hand.open") { model.toHostRoom(model.hostServer) }
                            .accessibilityIdentifier("host")
                            .tourMark("Host")
                        knockField.tourMark("Knock")
                        if let problem {
                            Text(problem).font(.board(14, .bold)).foregroundStyle(Cl.error).frame(maxWidth: .infinity)
                        }
                        HStack(spacing: 7) {
                            Glyph("lock.fill", size: 15, ink: Cl.inkSoft, accent: Cl.accent)
                            Text("privacy: $0.00 extra").font(.board(14, .bold)).foregroundStyle(Cl.inkSoft)
                        }
                        .frame(maxWidth: .infinity)
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel("Privacy never costs extra")
                    }
                    .padding(.bottom, 16)
                }
                .padding(.horizontal, 24)
                .frame(maxWidth: 520)
                .frame(minHeight: g.size.height, alignment: .top)
                .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .background(Cl.ground.ignoresSafeArea())
        .foregroundStyle(Cl.ink)
        .tint(Cl.tangerine)
        .onAppear { if !initial.isEmpty { link = initial } }
    }

    private var header: some View {
        HStack(spacing: 8) {
            ClocheMark(ink: Cl.ink, accent: Cl.accent, lineWidth: 2.4).frame(width: 28, height: 28)
            Text("cloche").font(.board(23)).tracking(-0.7)
            Spacer()
            RoundButton(symbol: "gearshape.fill", label: "Preferences", action: onSettings)
        }
        .frame(minHeight: 48)
        .accessibilityElement(children: .contain)
    }

    /// The link field with Knock inside it, the boards' second door.
    private var knockField: some View {
        HStack(spacing: 0) {
            TextField("", text: $link, prompt: Text("got a link?").foregroundColor(Cl.inkSoft))
                .font(.board(17, .bold))
                .foregroundStyle(Cl.ink)
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.go)
                .focused($typing)
                .onSubmit(knock)
                .onChange(of: link) { _ in problem = nil }
                .padding(.leading, 20)
                .accessibilityLabel("Invite link")
            Button(action: knock) {
                Text("knock").font(.board(17)).foregroundStyle(Cl.keyInk)
                    .padding(.horizontal, 24)
                    .frame(minHeight: 52)
                    .background(Capsule().fill(Cl.keyFill))
            }
            .buttonStyle(SquishStyle())
            .accessibilityHint(link.isEmpty ? "Knocks with the invite link you copied" : "")
        }
        .padding(6)
        .frame(minHeight: 64)
        .background(Capsule().fill(Cl.surface))
    }

    /// Knock: the typed or shared link, else the copied one; else ask for one.
    private func knock() {
        var candidate = link.trimmingCharacters(in: .whitespacesAndNewlines)
        if candidate.isEmpty {
            let pb = UIPasteboard.general
            candidate = (pb.url?.absoluteString ?? pb.string ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if model.isInvite(candidate) || model.isRoomLink(candidate) {
            typing = false
            model.toGreenRoom(candidate)
        } else if link.isEmpty {
            problem = "Paste the invite link you were sent."
            typing = true
        } else {
            problem = "That isn't a Cloche invite link."
        }
    }
}
