import SwiftUI
#if canImport(Translation)
import Translation
#endif

/// Translates the captions' finished lines on this device with Apple's Translation (iOS 18),
/// which asks first if the language has to be downloaded. Before iOS 18, lines stay as heard.
struct TranslationHost: View {
    @ObservedObject var captions: Captions

    var body: some View {
        #if canImport(Translation)
        if #available(iOS 18.0, macOS 15.0, *) {
            Translator(captions: captions)
        } else {
            Color.clear.frame(width: 0, height: 0)
        }
        #else
        Color.clear.frame(width: 0, height: 0)
        #endif
    }
}

#if canImport(Translation)
@available(iOS 18.0, macOS 15.0, *)
private struct Translator: View {
    @ObservedObject var captions: Captions
    @State private var config: TranslationSession.Configuration?

    var body: some View {
        Color.clear.frame(width: 0, height: 0)
            .translationTask(config) { session in
                let lines = await captions.toTranslate()
                for await line in lines {
                    guard let r = try? await session.translate(line.text) else { continue }
                    await MainActor.run { captions.translated(line.id, r.targetText) }
                }
            }
            .onAppear(perform: update)
            .onChange(of: captions.translateTo) { _ in update() }
    }

    private func update() {
        config = captions.translateTo.map {
            TranslationSession.Configuration(source: Locale.Language(identifier: captions.heardIn), target: Locale.Language(identifier: $0))
        }
    }
}
#endif
