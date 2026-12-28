import AppKit
import SwiftUI

/// The main window: one screen at a time, on the cream or cocoa ground.
struct RootView: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        Group {
            switch model.screen {
            case .failedCheck: FailedCheckView()
            case .welcome: WelcomeView()
            case .home: HomeView()
            case let .ready(link, host): ReadyView(link: link, host: host)
            case .walking(let step): WalkingView(step: step)
            case .room: RoomView()
            case .ended(let end): EndedView(end: end)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Cl.ground)
        .foregroundStyle(Cl.ink)
        .tint(Cl.accent)
    }
}

/// Cloche stops at start-up when the engine fails its own check.
struct FailedCheckView: View {
    var body: some View {
        ContentUnavailableView {
            Label("Cloche can't start", systemImage: "exclamationmark.lock")
        } description: {
            Text("The encryption on this Mac didn't pass Cloche's start-up check, so Cloche won't open a room. Quit and open Cloche again; if this keeps happening, reinstall it.")
        } actions: {
            Button("Quit Cloche") { NSApp.terminate(nil) }
                .keyboardShortcut(.defaultAction)
        }
    }
}

/// The first time Cloche opens: what it is, then Home.
struct WelcomeView: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        VStack(spacing: 28) {
            Spacer()
            ClocheMark(size: 96)
            VStack(spacing: 10) {
                Text("Come on in.")
                    .font(.system(size: 40, weight: .semibold, design: .rounded))
                Text("Small video rooms for the people you talk to most.")
                    .font(.title3)
                    .foregroundStyle(Cl.inkSoft)
            }
            .multilineTextAlignment(.center)
            HStack(alignment: .top, spacing: 18) {
                point("lock.shield", "Private by default", "Faces, voices and chat are encrypted on this Mac. The server never sees them.")
                point("door.left.hand.closed", "A knock at the door", "Guests knock. The host sees who's there and lets each one in.")
                point("person.3", "Small on purpose", "Rooms are made for a handful of people, not an audience.")
            }
            .frame(maxWidth: 820)
            Button("Get Started") { model.finishWelcome() }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .keyboardShortcut(.defaultAction)
            Spacer()
        }
        .padding(40)
    }

    private func point(_ symbol: String, _ title: String, _ body: String) -> some View {
        Panel {
            Image(systemName: symbol)
                .font(.system(size: 24))
                .foregroundStyle(Cl.accent)
            Text(title).font(.headline)
            Text(body).foregroundStyle(Cl.inkSoft).fixedSize(horizontal: false, vertical: true)
        }
    }
}
