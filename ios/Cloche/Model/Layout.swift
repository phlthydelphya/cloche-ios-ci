import CoreGraphics
import Foundation

/// The PWA's views (LayoutControls.tsx VIEWS), as Android's Layout.kt has them.
enum StageView: String, CaseIterable, Identifiable {
    case gallery, speaker, multiSpeaker, dynamic
    var id: String { rawValue }
    var text: String {
        switch self {
        case .gallery: return "Gallery"
        case .speaker: return "Speaker"
        case .multiSpeaker: return "Multi-speaker"
        case .dynamic: return "Dynamic"
        }
    }
}

/// The gallery's order (types.ts GalleryOrder).
enum GalleryOrder: String, CaseIterable, Identifiable {
    case activeSpeaker, alphabetical
    var id: String { rawValue }
    var text: String { self == .activeSpeaker ? "Active speaker" : "Alphabetical" }
}

/// How a share shares the screen with the people (LayoutControls.tsx PRESENTATIONS).
enum Presentation: String, CaseIterable, Identifiable {
    case sideBySide, overBelow, pip, screenOnly
    var id: String { rawValue }
    var text: String {
        switch self {
        case .sideBySide: return "Side by side"
        case .overBelow: return "Over and below"
        case .pip: return "Picture in picture"
        case .screenOnly: return "Screen only"
        }
    }
}

/// How this member lays out the room, on this iPhone only, for the visit.
struct RoomLayout: Equatable {
    /// Dynamic on a phone: full-width rows fill the stage.
    var view = StageView.dynamic
    var order = GalleryOrder.activeSpeaker
    /// This member's pins, in pin order.
    var pins: [String] = []
    /// People hidden on this screen ("Hide on my screen").
    var hidden: Set<String> = []
    var hideSelf = false
    var hideAudioOnly = false
    /// While someone shares, the share view shows unless another view was picked during the share.
    var shareView = true
    var presentation = Presentation.overBelow
    /// Swap stage: the people take the large place, the share the small one.
    var swap = false
    /// With two shares: the one on show, or nil for the first; `RoomLayout.both` for both.
    var shareChoice: String?

    static let both = "both"
}

/// One place in the layout: a person, with or without a picture.
struct Seat: Identifiable, Equatable {
    let id: String
    let name: String
    let you: Bool
    let video: Bool
    var tone: SeatTone?
}

/// A share's video member: its owner's id and this.
let shareSuffix = ".share"

/**
 The PWA's layout rules (layoutEngine.ts, gridOptimizer.ts, layoutStore.ts), ported from
 Android's Layout.kt. Pure, so they are tested without a screen.
 */
enum Layout {
    /// Pins a member may hold.
    static let multiPinMax = 9
    /// Tiles on one gallery page.
    static let pageTiles = 9
    /// Every camera placemat is upright 3:4.
    static let cameraAspect: CGFloat = 3.0 / 4.0
    /// A multi-speaker stage holds at most this many.
    static let multiStage = 4

    /// Everyone as a seat: the roster in order, and any camera the roster does not name yet.
    static func seats(_ people: [Person], tiles: [Tile], cameraOn: Bool) -> [Seat] {
        let withVideo = Set(tiles.map(\.member))
        let listed = Set(people.map(\.id))
        return people.map { p in
            Seat(id: p.id, name: p.you ? "You" : shownName(p), you: p.you, video: p.you ? cameraOn : withVideo.contains(p.id), tone: p.tone)
        } + tiles.filter { !listed.contains($0.member) && !$0.member.hasSuffix(shareSuffix) }
            .map { Seat(id: $0.member, name: guestWord, you: false, video: true) }
    }

    /// The shares on the stage: both when asked and there are two, else the one chosen, else the first.
    static func screens(_ sharing: [String], choice: String?) -> [String] {
        if sharing.isEmpty { return [] }
        if choice == RoomLayout.both, sharing.count > 1 { return Array(sharing.prefix(2)) }
        if let choice, sharing.contains(choice) { return [choice] }
        return [sharing[0]]
    }

    /// Pins and their removal: a second tap unpins; past the cap nothing changes.
    static func pin(_ pins: [String], _ id: String) -> [String] {
        if pins.contains(id) { return pins.filter { $0 != id } }
        return pins.count < multiPinMax ? pins + [id] : pins
    }

    /// Drops what hides this member, or people without a picture.
    static func shown(_ seats: [Seat], hideSelf: Bool, hideAudioOnly: Bool) -> [Seat] {
        seats.filter { (!hideSelf || !$0.you) && (!hideAudioOnly || $0.video) }
    }

    /**
     The whole room in order before paging: the pins, then by name, or else the active speaker,
     then everyone with a picture, then the rest, each keeping roster order.
     */
    static func ordered(_ seats: [Seat], pins: [String], active: String?, order: GalleryOrder) -> [Seat] {
        var remaining = seats
        var out: [Seat] = []
        func take(_ id: String) {
            if let i = remaining.firstIndex(where: { $0.id == id }) { out.append(remaining.remove(at: i)) }
        }
        pins.forEach(take)
        if order == .alphabetical {
            return out + remaining.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        }
        if let active { take(active) }
        remaining.filter(\.video).map(\.id).forEach(take)
        return out + remaining
    }

    /// Who leads the stage and the gallery: the host's spotlight while anyone in it is shown, else the pins.
    static func featured(spotlight: [String], pins: [String], ids: [String]) -> [String] {
        let lit = spotlight.filter(ids.contains)
        return lit.isEmpty ? pins : lit
    }

    /**
     Who is on the speaker stage: the pins, else the speaker, or with `multi` the recent speakers
     filled to two from the room, else the first other person. `ids` is everyone shown, in order.
     */
    static func stage(ids: [String], others: [String], pins: [String], active: String?, recent: [String], multi: Bool) -> [String] {
        let visible = Set(ids)
        let pinned = pins.filter(visible.contains)
        if !pinned.isEmpty { return pinned }
        let speaking = active.flatMap { visible.contains($0) ? [$0] : nil } ?? []
        if multi {
            var stage: [String] = []
            for id in speaking + recent.filter(visible.contains) where !stage.contains(id) { stage.append(id) }
            for id in others where stage.count < 2 && visible.contains(id) && !stage.contains(id) { stage.append(id) }
            return Array(stage.prefix(multiStage))
        }
        if !speaking.isEmpty { return speaking }
        return others.first(where: visible.contains).map { [$0] } ?? []
    }

    /// The columns that make the largest upright 3:4 tiles for `count` in `width` by `height`.
    static func columns(_ count: Int, width: CGFloat, height: CGFloat, gap: CGFloat) -> Int {
        guard count > 0 else { return 1 }
        var best = 1
        var bestArea: CGFloat = 0
        for cols in 1...count {
            let rows = CGFloat(Int(ceil(Double(count) / Double(cols))))
            let w = (width - CGFloat(cols - 1) * gap) / CGFloat(cols)
            let h = (height - (rows - 1) * gap) / rows
            if w <= 0 || h <= 0 { continue }
            let tileW = min(w, h * cameraAspect)
            let area = tileW * (tileW / cameraAspect)
            if area > bestArea {
                bestArea = area
                best = cols
            }
        }
        return best
    }

    /// Full-width rows closest to the camera's shape: seats per row.
    static func rows(_ count: Int, width: CGFloat, height: CGFloat) -> [Int] {
        guard count > 0 else { return [] }
        guard width > 0, height > 0 else { return [count] }
        var best = [count]
        var bestError = Double.greatestFiniteMagnitude
        for rows in 1...count {
            let perRow = count / rows
            let counts = (0..<rows).map { perRow + ($0 < count % rows ? 1 : 0) }
            let error = counts.reduce(0.0) { sum, size in
                let aspect = Double((width / CGFloat(size)) / (height / CGFloat(rows)))
                let e = log(aspect / Double(cameraAspect))
                return sum + Double(size) * e * e
            }
            if error < bestError {
                best = counts
                bestError = error
            }
        }
        return best
    }
}
