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
        .environmentObject(model.pictures)
        .environmentObject(model.captions)
        .environmentObject(model.files)
        .environmentObject(model.meter)
        .sheet(isPresented: $model.showTour) { TourView() }
        .onAppear { model.applyProtection() }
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

