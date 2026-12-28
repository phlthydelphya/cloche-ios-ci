import SwiftUI

@main
struct ClocheApp: App {
    @StateObject private var model = CallModel()

    init() {
        // Read by the simulator check in .github/workflows/ios-build.yml.
        if Launch.check {
            Task.detached {
                let engine = Engine.selfCheck()
                let media = Engine.mediaCheck()
                print("CLOCHE_CHECK engine=\(engine) media=\(media)")
                fflush(stdout)
            }
        }
    }

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
                .onOpenURL { model.openTapped($0.absoluteString) }
                .onContinueUserActivity(NSUserActivityTypeBrowsingWeb) { activity in
                    if let url = activity.webpageURL { model.openTapped(url.absoluteString) }
                }
        }
    }
}

/// What the launch arguments ask for: the engine checks, or a screen to open on (CI's screenshots).
enum Launch {
    static let arguments = ProcessInfo.processInfo.arguments

    static var check: Bool { arguments.contains("-cloche-check") }

    /// `-cloche-screen name[:n]`, e.g. `evening:3` or `tour:2`.
    static var screen: (name: String, at: Int)? {
        guard let i = arguments.firstIndex(of: "-cloche-screen"), i + 1 < arguments.count else { return nil }
        let parts = arguments[i + 1].split(separator: ":")
        return (String(parts[0]), parts.count > 1 ? Int(parts[1]) ?? 0 : 0)
    }
}

/// What plays before Home: the splash, then the first time the walkthrough, and the tour when asked.
enum Intro { case splash, evening, tour, none }

/// The whole app.
struct RootView: View {
    @ObservedObject var model: CallModel
    @State private var intro: Intro
    @State private var evening = 0
    @State private var settings = false
    @State private var tourAt = 0

    init(model: CallModel) {
        self.model = model
        var intro = Intro.splash
        if let s = Launch.screen {
            switch s.name {
            case "evening": intro = .evening
            case "tour": intro = .tour
            case "splash": intro = .splash
            default: intro = .none
            }
        }
        _intro = State(initialValue: intro)
        _evening = State(initialValue: Launch.screen?.name == "evening" ? Launch.screen!.at : 0)
        _settings = State(initialValue: Launch.screen?.name == "settings")
    }

    var body: some View {
        Group {
            if intro != .none, case .start = model.screen {
                introView
            } else {
                screen
            }
        }
        .id(model.look)
        .preferredColorScheme(model.look.scheme)
        .animation(.easeInOut(duration: 0.25), value: model.screen)
        .onAppear { Launch.screen.map { DemoState.apply($0, to: model) } }
    }

    private func walked() {
        model.walkedThrough()
        intro = .none
    }

    @ViewBuilder private var introView: some View {
        switch intro {
        case .splash:
            SplashView(server: model.hostServer) { _ in
                evening = 0
                intro = model.walked || Launch.screen?.name == "splash" ? .none : .evening
            }
        case .evening:
            EveningView(at: $evening, onTour: { intro = .tour }) {
                walked()
                model.toHostRoom(model.hostServer)
            }
        case .tour:
            TourView(model: model, startAt: Launch.screen?.name == "tour" ? Launch.screen!.at : 0) {
                HomeView(model: model) {}
            } ready: {
                GreenRoomView(model: model, link: model.hostServer, host: true, tour: true)
            } onBack: {
                evening = Part.allCases.count - 1
                intro = .evening
            } onDone: {
                walked()
            }
        case .none:
            EmptyView()
        }
    }

    @ViewBuilder private var screen: some View {
        switch model.screen {
        case .start(let link):
            if settings {
                SettingsView(model: model, onBack: { settings = false }) {
                    settings = false
                    model.replayWalkthrough()
                    evening = 0
                    intro = .evening
                }
            } else {
                HomeView(model: model, initial: link) { settings = true }
                    .id(link)
            }
        case .broken:
            BrokenView()
        case .password(let roomLink):
            PasswordDoorView(model: model, roomLink: roomLink)
        case .greenRoom(let link, let host):
            GreenRoomView(model: model, link: link, host: host)
        case .walking(let step, let returned):
            WalkingView(model: model, step: step, returned: returned)
        case .inRoom(let sound, let camera):
            RoomView(model: model, sound: sound, camera: camera)
        case .ended(let end, let link, let host):
            EndedView(model: model, end: end, link: link, host: host)
        }
    }
}

/// The screens CI photographs, opened straight from a launch argument.
enum DemoState {
    @MainActor static func apply(_ s: (name: String, at: Int), to model: CallModel) {
        switch s.name {
        case "ready": model.toHostRoom(model.hostServer)
        case "knock": model.screen = .greenRoom(link: "https://getcloche.app/r/demo#demo", host: false)
        case "ended": model.screen = .ended(.left, link: model.hostServer, host: true)
        case "room", "room-sheet", "room-duo", "room-knock", "room-more", "room-chat", "room-gallery", "room-speaker", "room-layout", "room-files", "room-captions":
            #if DEBUG
            let kinds = ["room": "table", "room-sheet": "table knock", "room-duo": "duo", "room-knock": "duo knock", "room-more": "duo", "room-chat": "duo chat",
                         "room-gallery": "table gallery", "room-speaker": "table speaker", "room-layout": "table", "room-files": "duo chat files", "room-captions": "duo captions"]
            model.demoRoom(kinds[s.name] ?? "table")
            #endif
        default: break
        }
    }
}
