import SwiftUI

private let gap: CGFloat = 10
/// The speaker views' strip of everyone off the stage: its height, and each tile's width.
private let stripHeight: CGFloat = 112
private let stripWidth: CGFloat = 84

/**
 The room's faces in this member's view, as Android's RoomStage lays them out: the share view
 while someone shares, else Dynamic (the boards' two of you and full table), Gallery in pages of
 nine, or Speaker and Multi-speaker over a strip of everyone else. A tap on the faces hides and
 shows the controls.
 */
struct RoomStage: View {
    @ObservedObject var model: CallModel
    @Binding var chrome: Bool
    let onChat: (String) -> Void

    private struct Plan {
        let screens: [String]
        let shown: [Seat]
        let ordered: [Seat]
        let lead: [String]
        let others: [String]
    }

    private var plan: Plan {
        let layout = model.layout
        let all = Layout.seats(model.people, tiles: model.tiles, cameraOn: model.setup.camera && model.camera.running)
        let shown = Layout.shown(all, hideSelf: layout.hideSelf, hideAudioOnly: layout.hideAudioOnly)
        let lead = Layout.featured(spotlight: model.room.spotlight, pins: layout.pins, ids: shown.map(\.id))
        let ordered = Layout.ordered(shown, pins: lead, active: model.speakers.active, order: layout.order)
        return Plan(
            screens: Layout.screens(model.sharing, choice: layout.shareChoice),
            shown: shown, ordered: ordered, lead: lead,
            others: shown.filter { !$0.you }.map(\.id)
        )
    }

    var body: some View {
        let p = plan
        let me = model.people.first { $0.you }
        Group {
            if !p.screens.isEmpty && model.layout.shareView {
                let speaker = Layout.stage(ids: p.ordered.map(\.id), others: p.others, pins: p.lead, active: model.speakers.active, recent: model.speakers.recent, multi: false)
                    .first.flatMap { id in p.ordered.first { $0.id == id } }
                ShareStage(model: model, screens: p.screens, people: p.ordered, speaker: speaker, onChat: onChat)
                    .padding(.horizontal, 14).padding(.top, 64).padding(.bottom, chrome ? 100 : 24)
            } else if p.ordered.isEmpty {
                Text("No one to show here. Turn off Hide self or Hide audio-only in Layout.")
                    .font(.board(16, .bold)).foregroundStyle(Cl.oat).multilineTextAlignment(.center).padding(32)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                switch model.layout.view {
                case .dynamic:
                    dynamic(p, me: me)
                case .gallery:
                    GalleryStage(model: model, ordered: p.ordered, onChat: onChat)
                        .padding(.horizontal, 14).padding(.top, 64).padding(.bottom, chrome ? 100 : 24)
                case .speaker, .multiSpeaker:
                    let staged = Layout.stage(ids: p.ordered.map(\.id), others: p.others, pins: p.lead, active: model.speakers.active,
                                              recent: model.speakers.recent, multi: model.layout.view == .multiSpeaker)
                    SpeakerStage(model: model, ordered: p.ordered, staged: staged.isEmpty ? [p.ordered[0].id] : staged, onChat: onChat)
                        .padding(.horizontal, 14).padding(.top, 64).padding(.bottom, chrome ? 100 : 24)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .contentShape(Rectangle())
        .onTapGesture { chrome.toggle() }
        .accessibilityHint(chrome ? "Tap to hide the controls" : "Tap to show the controls")
    }

    /// Dynamic: one other person fills the screen with you in a cookie in the corner (the boards'
    /// two of you); more sit in full-width rows (the boards' full table).
    @ViewBuilder private func dynamic(_ p: Plan, me: Person?) -> some View {
        let others = p.ordered.filter { !$0.you }
        let mine = p.ordered.first { $0.you }
        if others.count <= 1 {
            ZStack(alignment: .topTrailing) {
                Group {
                    if let other = others.first, let person = model.people.first(where: { $0.id == other.id }) {
                        if model.layout.hidden.contains(other.id) {
                            TableTile(model: model, seat: other, onChat: { onChat(other.id) }).padding(.top, 64).padding(.bottom, 120).padding(.horizontal, 14)
                        } else {
                            BigSeat(model: model, person: person)
                        }
                    } else if let me {
                        BigSeat(model: model, person: me)
                    } else {
                        Cl.slate
                    }
                }
                .ignoresSafeArea()
                if let other = others.first {
                    if mine != nil, let me { SelfCookie(model: model, me: me, size: 112).padding(.top, 70).padding(.trailing, 20) }
                    VStack(alignment: .leading, spacing: 6) {
                        Spacer()
                        NameChip(text: other.name.lowercased() + (model.layout.pins.contains(other.id) ? " · pinned" : ""), light: true)
                        if model.speakers.active == other.id { Squiggle().frame(width: 200) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 24)
                    .padding(.bottom, chrome ? 118 : 40)
                    .allowsHitTesting(false)
                }
            }
        } else {
            GeometryReader { g in
                let counts = Layout.rows(others.count, width: g.size.width, height: g.size.height)
                let starts = counts.indices.map { i in counts[..<i].reduce(0, +) }
                VStack(spacing: gap) {
                    ForEach(counts.indices, id: \.self) { r in
                        HStack(spacing: gap) {
                            ForEach(others[starts[r]..<(starts[r] + counts[r])]) { seat in
                                TableTile(model: model, seat: seat) { onChat(seat.id) }
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 14)
            .padding(.top, 64)
            .padding(.bottom, chrome ? 100 : 24)
            .overlay(alignment: .bottomTrailing) {
                if mine != nil, let me { SelfCookie(model: model, me: me, size: 100).padding(.trailing, 18).padding(.bottom, chrome ? 120 : 40) }
            }
        }
    }
}

/// Gallery: everyone on upright 3:4 tiles, nine to a page, a swipe or the dots between pages.
private struct GalleryStage: View {
    @ObservedObject var model: CallModel
    let ordered: [Seat]
    let onChat: (String) -> Void
    @State private var page = 0

    var body: some View {
        let pages = stride(from: 0, to: ordered.count, by: Layout.pageTiles).map { Array(ordered[$0..<min($0 + Layout.pageTiles, ordered.count)]) }
        VStack(spacing: 8) {
            TabView(selection: $page) {
                ForEach(pages.indices, id: \.self) { i in
                    GeometryReader { g in
                        let onPage = pages[i]
                        let cols = Layout.columns(onPage.count, width: g.size.width, height: g.size.height, gap: gap)
                        let rows = Int(ceil(Double(onPage.count) / Double(cols)))
                        let cellW = (g.size.width - gap * CGFloat(cols - 1)) / CGFloat(cols)
                        let cellH = (g.size.height - gap * CGFloat(rows - 1)) / CGFloat(rows)
                        let w = min(cellW, cellH * Layout.cameraAspect)
                        VStack(spacing: gap) {
                            ForEach(0..<rows, id: \.self) { r in
                                HStack(spacing: gap) {
                                    ForEach(onPage[(r * cols)..<min((r + 1) * cols, onPage.count)]) { seat in
                                        TableTile(model: model, seat: seat, small: w < 120) { onChat(seat.id) }
                                            .frame(width: w, height: w / Layout.cameraAspect)
                                    }
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .tag(i)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            if pages.count > 1 { PageDots(count: pages.count, at: min(page, pages.count - 1)) }
        }
    }
}

/// Speaker and Multi-speaker: the stage, one to four, over a strip of everyone else.
private struct SpeakerStage: View {
    @ObservedObject var model: CallModel
    let ordered: [Seat]
    let staged: [String]
    let onChat: (String) -> Void

    var body: some View {
        let stage = staged.compactMap { id in ordered.first { $0.id == id } }
        let strip = ordered.filter { !staged.contains($0.id) }
        let cols = stage.count <= 1 ? 1 : 2
        VStack(spacing: gap) {
            VStack(spacing: gap) {
                ForEach(Array(stride(from: 0, to: stage.count, by: cols)), id: \.self) { i in
                    HStack(spacing: gap) {
                        ForEach(stage[i..<min(i + cols, stage.count)]) { seat in
                            TableTile(model: model, seat: seat) { onChat(seat.id) }
                        }
                    }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Active speaker stage")
            if !strip.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: gap) {
                        ForEach(strip) { seat in
                            TableTile(model: model, seat: seat, small: true) { onChat(seat.id) }.frame(width: stripWidth, height: stripHeight)
                        }
                    }
                }
                .frame(height: stripHeight)
            }
        }
    }
}

/// The share view: the shares, and the people beside, below or over them as the presentation
/// says. Swap stage gives the people the large place.
private struct ShareStage: View {
    @ObservedObject var model: CallModel
    let screens: [String]
    let people: [Seat]
    let speaker: Seat?
    let onChat: (String) -> Void

    private var shares: some View {
        VStack(spacing: gap) {
            ForEach(screens, id: \.self) { ShareTile(model: model, owner: $0) }
        }
    }

    var body: some View {
        let presentation = model.layout.presentation
        if presentation == .screenOnly || people.isEmpty {
            shares
        } else if presentation == .pip {
            shares.overlay(alignment: .bottomTrailing) {
                if let speaker {
                    TableTile(model: model, seat: speaker, small: true) { onChat(speaker.id) }
                        .frame(width: stripWidth, height: stripHeight).padding(gap)
                }
            }
        } else if presentation == .sideBySide {
            HStack(spacing: gap) {
                if model.layout.swap {
                    GalleryStage(model: model, ordered: people, onChat: onChat)
                    VStack(spacing: gap) {
                        ForEach(screens, id: \.self) { ShareTile(model: model, owner: $0).frame(height: stripHeight) }
                        Spacer(minLength: 0)
                    }
                    .frame(width: stripWidth)
                } else {
                    shares
                    ScrollView(showsIndicators: false) {
                        VStack(spacing: gap) {
                            ForEach(people) { seat in
                                TableTile(model: model, seat: seat, small: true) { onChat(seat.id) }.frame(height: stripHeight)
                            }
                        }
                    }
                    .frame(width: stripWidth)
                }
            }
        } else {
            VStack(spacing: gap) {
                if model.layout.swap {
                    GalleryStage(model: model, ordered: people, onChat: onChat)
                    HStack(spacing: gap) {
                        ForEach(screens, id: \.self) { ShareTile(model: model, owner: $0).frame(width: stripHeight * 16 / 9) }
                        Spacer(minLength: 0)
                    }
                    .frame(height: stripHeight)
                } else {
                    shares
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: gap) {
                            ForEach(people) { seat in
                                TableTile(model: model, seat: seat, small: true) { onChat(seat.id) }.frame(width: stripWidth)
                            }
                        }
                    }
                    .frame(height: stripHeight)
                }
            }
        }
    }
}
