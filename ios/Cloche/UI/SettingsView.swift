import SwiftUI

/// Preferences: how Cloche looks, what you go in with, your seat, and where rooms open.
struct SettingsView: View {
    @ObservedObject var model: CallModel
    let onBack: () -> Void
    let onReplay: () -> Void
    @State private var server = ""
    @State private var serverNote: String?

    var body: some View {
        NavigationStack {
            Form {
                Section("Look") {
                    Picker("Theme", selection: $model.look) {
                        ForEach(Look.allCases) { Text($0.label).tag($0) }
                    }
                    Text("Cream in the light; cocoa or aubergine in the dark. The faces in the room always sit on dark.").font(.cl(.footnote)).foregroundStyle(Cl.inkSoft)
                }
                Section {
                    Picker("Seat colour", selection: $model.seatTone) {
                        Text("Picked for you").tag(SeatTone?.none)
                        ForEach(SeatTone.allCases) { t in
                            Label { Text(t.label) } icon: { Circle().fill(t.colour).frame(width: 14, height: 14) }.tag(SeatTone?.some(t))
                        }
                    }
                    Toggle("Remember my name", isOn: $model.rememberName)
                } header: {
                    Text("You")
                } footer: {
                    Text(model.rememberName ? "Your name stays on this iPhone for the next room." : "Your name goes with the room. Nothing is kept.")
                }
                Section {
                    Toggle("Camera on", isOn: Binding(get: { model.joinDefaults.camera }, set: { model.joinDefaults.camera = $0; model.setup.camera = $0 }))
                    Toggle("Mic on", isOn: Binding(get: { model.joinDefaults.mic }, set: { model.joinDefaults.mic = $0; model.setup.mic = $0 }))
                    Toggle("Reduce background noise", isOn: Binding(get: { model.joinDefaults.quiet }, set: { model.joinDefaults.quiet = $0; model.setup.quiet = $0 }))
                } header: {
                    Text("Going in")
                } footer: {
                    Text("How getting ready starts. You can change both before you go in.")
                }
                Section {
                    TextField("https://getcloche.app", text: $server)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .onSubmit(save)
                    Button("Save", action: save).disabled(server.isEmpty || server == model.hostServer)
                    if model.hasPass(model.hostServer) {
                        Button("Forget the beta pass", role: .destructive) { model.forgetPass() }
                    }
                } header: {
                    Text("Server")
                } footer: {
                    Text(serverNote ?? (model.hasPass(model.hostServer) ? "Rooms open on \(model.hostServer), with your beta pass." : "Rooms open on \(model.hostServer). Paste a beta pass link here to keep its pass."))
                }
                Section {
                    Button("Replay the walkthrough", action: onReplay)
                }
                Section("About") {
                    LabeledContent("Version", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "")
                    Text("Cloche records nothing. Rooms, chats and names go when everyone steps out.").font(.cl(.footnote))
                    HStack(spacing: 8) {
                        ForEach([Cl.saffron, Cl.fig, Cl.mintTea], id: \.self) { Circle().fill($0).frame(width: 8, height: 8) }
                        CapsLabel("a PhlthyPhresh Production")
                    }
                }
            }
            .font(.cl(.body))
            .scrollContentBackground(.hidden)
            .background(Cl.ground.ignoresSafeArea())
            .navigationTitle("Preferences")
            .navigationBarTitleDisplayMode(.large)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done", action: onBack).fontWeight(.bold) }
            }
        }
        .tint(Cl.accent)
        .onAppear { server = model.hostServer }
    }

    private func save() {
        if let origin = model.saveServer(server) {
            server = origin
            serverNote = nil
        } else {
            serverNote = "That isn't a server's address or a beta pass link."
        }
    }
}
