import AppKit
import SwiftUI

/// Picture in picture on a Mac: a small panel above every window with whoever is speaking,
/// for working in another app during a call. It joins every Space and full-screen app, and
/// keeps the room off screenshots while capture protection is on.
@MainActor
final class FloatingVideo {
    private var panel: NSPanel?

    var shown: Bool { panel?.isVisible ?? false }

    func show(_ model: MacModel) {
        if let panel {
            panel.orderFrontRegardless()
            return
        }
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 200),
            styleMask: [.titled, .closable, .resizable, .nonactivatingPanel, .utilityWindow, .fullSizeContentView],
            backing: .buffered, defer: false
        )
        panel.title = "Cloche"
        panel.titlebarAppearsTransparent = true
        panel.titleVisibility = .hidden
        panel.isFloatingPanel = true
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.isReleasedWhenClosed = false
        panel.isMovableByWindowBackground = true
        panel.aspectRatio = NSSize(width: 16, height: 10)
        panel.contentView = NSHostingView(rootView: FloatingView().environmentObject(model).environmentObject(model.pictures))
        panel.sharingType = model.protecting ? .none : .readOnly
        if let screen = NSScreen.main?.visibleFrame {
            panel.setFrameOrigin(NSPoint(x: screen.maxX - 340, y: screen.minY + 20))
        }
        panel.orderFrontRegardless()
        self.panel = panel
    }

    func hide() {
        panel?.close()
        panel = nil
    }

    func protect(_ on: Bool) {
        panel?.sharingType = on ? .none : .readOnly
    }
}

/// What the floating panel shows: the person speaking, or the first other person, with the
/// two buttons people reach for most.
struct FloatingView: View {
    @EnvironmentObject private var model: MacModel
    @EnvironmentObject private var pictures: Pictures

    var body: some View {
        ZStack(alignment: .bottom) {
            if let person = model.floatingPerson {
                SeatView(person: person, frame: pictures.frames[person.id], speaking: false)
            } else {
                Rectangle().fill(Cl.slate)
                Text("Nobody else is here yet").foregroundStyle(.white.opacity(0.8))
            }
            HStack(spacing: 8) {
                DockButton(symbol: model.micOn ? "mic.fill" : "mic.slash.fill", label: model.micOn ? "Mute" : "Unmute", on: model.micOn) { model.toggleMic() }
                DockButton(symbol: "arrow.up.left.and.arrow.down.right", label: "Back to the room") { model.backToRoom() }
            }
            .padding(8)
        }
        .frame(minWidth: 240, minHeight: 150)
    }
}
