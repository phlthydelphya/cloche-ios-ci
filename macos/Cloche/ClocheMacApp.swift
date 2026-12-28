import AppKit
import SwiftUI

@main
struct ClocheMacApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var model: MacModel
    @AppStorage("look") private var look: Look = .system

    init() {
        // CI: `Cloche -cloche-check` runs the engine's checks and quits;
        // `Cloche -cloche-render <folder>` draws each screen into PNGs once launched, and quits.
        if ProcessInfo.processInfo.arguments.contains("-cloche-check") { Launch.check() }
        let model = MacModel()
        _model = StateObject(wrappedValue: model)
        model.checkEngine()
    }

    var body: some Scene {
        Window("Cloche", id: "main") {
            RootView()
                .environmentObject(model)
                .environmentObject(model.pictures)
                .frame(minWidth: 900, minHeight: 580)
                .preferredColorScheme(look.scheme)
        }
        .defaultSize(width: 1180, height: 760)
        .commands { RoomCommands(model: model) }

        Settings {
            SettingsView()
                .environmentObject(model)
                .preferredColorScheme(look.scheme)
        }
    }
}

/// The Room menu: the dock's buttons with their keys, as a Mac app has them.
struct RoomCommands: Commands {
    @ObservedObject var model: MacModel

    var body: some Commands {
        CommandMenu("Room") {
            Button(model.micOn ? "Mute Microphone" : "Unmute Microphone") { model.toggleMic() }
                .keyboardShortcut("d", modifiers: [.command, .shift])
                .disabled(!model.inRoom)
            Button(model.cameraOn ? "Turn Camera Off" : "Turn Camera On") { model.toggleCamera() }
                .keyboardShortcut("e", modifiers: [.command, .shift])
                .disabled(!model.inRoom)
            Button(model.handUp ? "Lower Hand" : "Raise Hand") { model.raiseHand() }
                .keyboardShortcut("r", modifiers: [.command, .shift])
                .disabled(!model.inRoom)
            Button(model.sharingScreen ? "Stop Sharing Screen" : "Share Screen…") { model.toggleShare() }
                .keyboardShortcut("s", modifiers: [.command, .shift])
                .disabled(!model.inRoom)
            Button(model.captions.on ? "Turn Captions Off" : "Turn Captions On") { model.toggleCaptions() }
                .keyboardShortcut("c", modifiers: [.command, .option])
                .disabled(!model.inRoom)
            Button(model.floatingShown ? "Hide Floating Video" : "Float Video Over Other Apps") { model.toggleFloating() }
                .keyboardShortcut("f", modifiers: [.command, .option])
                .disabled(!model.inRoom)
            Button(model.away ? "Come Back to the Sound" : "Step Away From the Sound") { model.stepAway() }
                .disabled(!model.inRoom)
            Divider()
            Button("Who's Here") { model.show(.people) }
                .keyboardShortcut("1", modifiers: [.command, .option])
                .disabled(!model.inRoom)
            Button("Chat") { model.show(.chat) }
                .keyboardShortcut("2", modifiers: [.command, .option])
                .disabled(!model.inRoom)
            if model.amModerator {
                Button("At the Door") { model.show(.door) }
                    .keyboardShortcut("3", modifiers: [.command, .option])
                    .disabled(!model.inRoom)
                Button("Room Tools") { model.show(.room) }
                    .keyboardShortcut("4", modifiers: [.command, .option])
                    .disabled(!model.inRoom)
            }
            Button("Copy Invite Link") { model.copyInvite() }
                .disabled(model.inviteLink == nil)
            Divider()
            Button("Step Out") { model.leave() }
                .keyboardShortcut("l", modifiers: [.command, .shift])
                .disabled(!model.inRoom)
        }
        CommandGroup(replacing: .help) {
            Button("Cloche Tour") { model.showTour = true }
            Button("Show the Welcome Again") { model.showWelcomeAgain() }
        }
        CommandGroup(after: .pasteboard) {
            Divider()
            Button("Paste Invite Link") {
                model.pasteInvite()
                model.toKnock()
            }
            .keyboardShortcut("v", modifiers: [.command, .shift])
            .disabled(model.screen != .home)
        }
    }
}

/// Cloche's Settings window: General, Camera and Sound, Privacy, Hosting and About.
struct SettingsView: View {
    @EnvironmentObject private var model: MacModel
    @AppStorage("look") private var look: Look = .system
    @State private var alerts = Alerts.on

    var body: some View {
        TabView {
            Form {
                Picker("Look", selection: $look) {
                    ForEach(Look.allCases) { Text($0.label).tag($0) }
                }
                .pickerStyle(.radioGroup)
                Text("The room's stage stays dark in every look, so faces read well.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Toggle("Meeting notes for me", isOn: $model.notesWanted)
                Text(NoteMaker.available
                     ? "When a host of a paid room turns notes on, yours are made on this Mac when the call ends and shown once."
                     : NoteMaker.unavailable)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Toggle("Tell me about knocks and messages while Cloche is in the background", isOn: $alerts)
                    .onChange(of: alerts) {
                        Alerts.on = alerts
                        if alerts { Alerts.ask() }
                    }
                HStack {
                    Button("Show the Welcome Again") { model.showWelcomeAgain() }
                    Button("Take the Tour") { model.showTour = true }
                }
            }
            .formStyle(.grouped)
            .tabItem { Label("General", systemImage: "gearshape") }

            Form {
                Section("Camera") {
                    Picker("Camera", selection: $model.cameraID) {
                        Text("The Mac's own").tag("")
                        ForEach(MacCamera.devices, id: \.uniqueID) { Text($0.localizedName).tag($0.uniqueID) }
                    }
                    EffectsPanel()
                }
                Section("Sound") {
                    Picker("Microphone", selection: $model.micUID) {
                        Text("The Mac's own choice").tag("")
                        ForEach(AudioDevices.inputs()) { Text($0.name).tag($0.uid) }
                    }
                    Picker("Speakers", selection: $model.speakerUID) {
                        Text("The Mac's own choice").tag("")
                        ForEach(AudioDevices.outputs()) { Text($0.name).tag($0.uid) }
                    }
                    Text("Calls use echo cancelling and noise reduction. A device you unplug falls back to the Mac's own choice in System Settings.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                    HStack {
                        Button("Play a Test Sound") { model.testSound() }
                        Button("Open Sound Settings…") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.Sound-Settings.extension") { NSWorkspace.shared.open(url) }
                        }
                    }
                }
            }
            .formStyle(.grouped)
            .tabItem { Label("Camera and Sound", systemImage: "video") }

            Form {
                Toggle("Keep Cloche out of screenshots and screen recordings", isOn: $model.protectScreen)
                Text("A host can ask the whole room for this too. A camera pointed at a screen still can't be stopped.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Toggle("Show the host a small picture while I knock", isOn: $model.peekWhileKnocking)
                Text("Names, rooms, links and chat never touch this Mac's disk.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .formStyle(.grouped)
            .tabItem { Label("Privacy", systemImage: "hand.raised") }

            Form {
                TextField("Server", text: $model.server, prompt: Text(defaultHostOrigin))
                Text("Paste a beta pass link here to keep its pass for that server. Starting a room needs one during the beta; joining one never does.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                LabeledContent("Beta pass") {
                    if model.hasPass {
                        HStack {
                            Text("Kept on this Mac")
                            Button("Forget") { model.forgetPass() }
                        }
                    } else {
                        Text("None")
                    }
                }
                Toggle("Ask every room I open to keep off screenshots", isOn: $model.askNoCapture)
            }
            .formStyle(.grouped)
            .tabItem { Label("Hosting", systemImage: "server.rack") }

            Form {
                LabeledContent("Version", value: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
                LabeledContent("Engine", value: "The same as Cloche for iPhone, Android, Windows and Linux")
                Text("Privacy never costs extra.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .formStyle(.grouped)
            .tabItem { Label("About", systemImage: "info.circle") }
        }
        .frame(width: 560, height: 520)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "-cloche-render"), i + 1 < args.count {
            Launch.render(to: args[i + 1])
        }
    }
}

/// What CI runs instead of the window.
@MainActor
enum Launch {
    /// Prints `CLOCHE_CHECK engine=… media=…` and quits: 0 when both pass.
    static func check() -> Never {
        let engine = Engine.selfCheck()
        let media = Engine.mediaCheck()
        print("CLOCHE_CHECK engine=\(engine) media=\(media)")
        fflush(stdout)
        exit(engine && media ? 0 : 1)
    }

    /// Each screen, light and dark, drawn at 1280 by 800 into `folder` as PNGs.
    static func render(to folder: String) -> Never {
        let dir = URL(fileURLWithPath: folder, isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let shots: [(String, MacScreen, (MacModel) -> Void)] = [
            ("10-welcome", .welcome, { _ in }),
            ("20-home", .home, { $0.invite = "" }),
            ("21-home-problem", .home, { $0.problem = End.badInvite.message }),
            ("30-get-ready-knock", .ready(link: "https://getcloche.app/r/book-club#abc", host: false), { _ in }),
            ("31-get-ready-host", .ready(link: defaultHostOrigin, host: true), { _ in }),
            ("40-knocking", .walking(.knocking), { $0.hostingForShots(false); $0.demoHostNote() }),
            ("50-room", .room, { $0.demoReaction() }),
            ("51-room-people", .room, { $0.pane = .people; $0.showInspector = true }),
            ("52-room-chat", .room, { $0.pane = .chat; $0.showInspector = true }),
            ("53-room-door", .room, { $0.pane = .door; $0.showInspector = true }),
            ("54-room-tools", .room, { $0.pane = .room; $0.showInspector = true }),
            ("55-room-speaker", .room, { $0.layout.view = .speaker; $0.demoToast("Invite link copied.") }),
            ("56-room-share", .room, { $0.demoSharing(); $0.pictures.demoTiles([Tile(member: "ada.share", frames: 1, width: 1920, height: 1080)]) }),
            ("58-room-notes-on", .room, { $0.demoNotesRoom(); $0.pane = .room; $0.showInspector = true }),
            ("62-ended-notes", .ended(.left), { $0.demoNotes() }),
            ("57-room-captions", .room, { model in
                #if DEBUG
                model.captions.demo([("Ada", "Chapter six changed my mind."), ("You", "Same here.")])
                #endif
            }),
            ("60-ended-left", .ended(.left), { _ in }),
            ("61-ended-not-now", .ended(.notNow), { $0.hostingForShots(false) }),
            ("90-failed-check", .failedCheck, { _ in }),
        ]
        // A key window in an active app draws its default buttons in the accent, as people see them.
        NSApp.activate(ignoringOtherApps: true)
        var written = 0
        for (name, screen, setUp) in shots {
            for (scheme, suffix) in [(ColorScheme.light, "cream"), (.dark, "cocoa")] {
                let model = MacModel.demo(screen)
                setUp(model)
                let view = RootView()
                    .environmentObject(model)
                    .environmentObject(model.pictures)
                    .environment(\.rendering, true)
                    .environment(\.colorScheme, scheme)
                    .frame(width: 1280, height: 800)
                // A real window, so lists, forms and the inspector draw as they do on screen.
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1280, height: 800),
                                      styleMask: [.titled], backing: .buffered, defer: false)
                window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
                let host = NSHostingView(rootView: view)
                host.frame = NSRect(x: 0, y: 0, width: 1280, height: 800)
                window.contentView = host
                window.makeKeyAndOrderFront(nil)
                window.orderFrontRegardless()
                RunLoop.main.run(until: Date().addingTimeInterval(1.0))
                host.layoutSubtreeIfNeeded()
                defer { window.orderOut(nil) }
                guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else {
                    print("CLOCHE_RENDER failed \(name)-\(suffix)")
                    continue
                }
                host.cacheDisplay(in: host.bounds, to: rep)
                guard let png = rep.representation(using: .png, properties: [:]) else {
                    print("CLOCHE_RENDER failed \(name)-\(suffix)")
                    continue
                }
                do {
                    try png.write(to: dir.appendingPathComponent("\(name)-\(suffix).png"))
                    written += 1
                } catch {
                    print("CLOCHE_RENDER failed \(name)-\(suffix): \(error.localizedDescription)")
                }
            }
        }
        print("CLOCHE_RENDER wrote=\(written) of=\(shots.count * 2)")
        fflush(stdout)
        exit(written == shots.count * 2 ? 0 : 1)
    }
}
