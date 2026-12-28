import SwiftUI
import UIKit

/**
 Keeps what it holds off screenshots and screen recordings while `on`, as Android's secure window
 does: iOS draws a secure text field's own layer blank in any capture, so the content is put on
 that layer. A screenshot or recording then shows the room as blank. Where this iOS doesn't give
 the layer, the content shows as usual.
 */
struct KeptOffCaptures<Content: View>: UIViewRepresentable {
    let on: Bool
    @ViewBuilder let content: () -> Content

    final class Holder {
        let field = UITextField()
        let host: UIHostingController<AnyView>
        init(_ root: AnyView) {
            host = UIHostingController(rootView: root)
            host.view.backgroundColor = .clear
        }
    }

    func makeCoordinator() -> Holder { Holder(AnyView(content())) }

    func makeUIView(context: Context) -> UIView {
        let holder = context.coordinator
        holder.field.isSecureTextEntry = on
        let canvas = (holder.field.layer.sublayers?.first?.delegate as? UIView) ?? UIView()
        canvas.subviews.forEach { $0.removeFromSuperview() }
        canvas.isUserInteractionEnabled = true
        canvas.backgroundColor = .clear
        let view = holder.host.view!
        view.translatesAutoresizingMaskIntoConstraints = false
        canvas.addSubview(view)
        NSLayoutConstraint.activate([
            view.leadingAnchor.constraint(equalTo: canvas.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: canvas.trailingAnchor),
            view.topAnchor.constraint(equalTo: canvas.topAnchor),
            view.bottomAnchor.constraint(equalTo: canvas.bottomAnchor),
        ])
        return canvas
    }

    func updateUIView(_ uiView: UIView, context: Context) {
        context.coordinator.field.isSecureTextEntry = on
        context.coordinator.host.rootView = AnyView(content())
    }
}

extension View {
    /// Keeps this view off screenshots and recordings while `on`.
    func keptOffCaptures(_ on: Bool) -> some View {
        KeptOffCaptures(on: on) { self }
    }
}
