import ReplayKit
import SwiftUI

/// iOS's screen broadcast button, filling its frame, set to Cloche's broadcast.
struct BroadcastPicker: UIViewRepresentable {
    func makeUIView(context: Context) -> FillPicker {
        let v = FillPicker(frame: .zero)
        v.preferredExtension = (Bundle.main.bundleIdentifier ?? "app.getcloche.cloche") + ".broadcast"
        v.showsMicrophoneButton = false
        return v
    }

    func updateUIView(_ uiView: FillPicker, context: Context) {}
}

final class FillPicker: RPSystemBroadcastPickerView {
    override func layoutSubviews() {
        super.layoutSubviews()
        for v in subviews { v.frame = bounds }
    }
}
