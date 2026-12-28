import SwiftUI

struct ContentView: View {
    @State private var engine: Bool?
    @State private var media: Bool?

    var body: some View {
        List {
            row("Engine", passed: engine)
            row("Encrypted call", passed: media)
        }
        .task {
            let engineOk = EngineBridge.selfCheck()
            engine = engineOk
            let mediaOk = await EngineBridge.mediaCheck()
            media = mediaOk
            // Read by the simulator check in .github/workflows/ios-build.yml.
            print("CLOCHE_CHECK engine=\(engineOk) media=\(mediaOk)")
            fflush(stdout)
        }
    }

    private func row(_ name: String, passed: Bool?) -> some View {
        HStack {
            Text(name)
            Spacer()
            Text(passed.map { $0 ? "Passed" : "Failed" } ?? "Checking")
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
    }
}
