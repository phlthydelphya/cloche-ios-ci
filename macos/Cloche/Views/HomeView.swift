import SwiftUI

/// Home: join a room with an invite, or open one of your own.
struct HomeView: View {
    @EnvironmentObject private var model: MacModel

    var body: some View {
        VStack(alignment: .leading, spacing: 28) {
            Wordmark()
            VStack(alignment: .leading, spacing: 6) {
                Text("Your name in the room")
                    .font(.headline)
                TextField("Name", text: $model.name)
                    .textFieldStyle(.roundedBorder)
                    .frame(maxWidth: 320)
                Text("Cloche keeps no names, rooms or links on this Mac.")
                    .font(.callout)
                    .foregroundStyle(Cl.inkSoft)
            }
            HStack(alignment: .top, spacing: 20) {
                Panel {
                    Label("Join a room", systemImage: "door.left.hand.open")
                        .font(.title2.weight(.semibold))
                    Text("Paste the invite link the host sent you. You'll knock, and the host lets you in.")
                        .foregroundStyle(Cl.inkSoft)
                    HStack {
                        TextField("Invite link", text: $model.invite)
                            .textFieldStyle(.roundedBorder)
                            .onSubmit { model.toKnock() }
                        Button("Paste") { model.pasteInvite() }
                    }
                    Button("Knock") { model.toKnock() }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                        .disabled(model.invite.isEmpty)
                }
                Panel {
                    Label("Host a room", systemImage: "plus.bubble")
                        .font(.title2.weight(.semibold))
                    Text("Open a room and send its invite. Nobody gets in until you say so.")
                        .foregroundStyle(Cl.inkSoft)
                    TextField("Room name (optional)", text: $model.roomName)
                        .textFieldStyle(.roundedBorder)
                    LabeledContent("Server") {
                        Text(hostOrigin(model.server) ?? model.server)
                            .foregroundStyle(Cl.inkSoft)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    HStack {
                        Button("Open a Room") { model.toHost() }
                            .buttonStyle(.bordered)
                        SettingsLink { Text("Server and Beta Pass…") }
                            .buttonStyle(.link)
                    }
                }
            }
            if let problem = model.problem {
                Label(problem, systemImage: "exclamationmark.circle")
                    .foregroundStyle(Cl.error)
            }
            Spacer()
            Text("Privacy never costs extra.")
                .font(.callout)
                .foregroundStyle(Cl.inkSoft)
        }
        .padding(40)
        .frame(maxWidth: 980, alignment: .leading)
        .frame(maxWidth: .infinity)
    }
}
