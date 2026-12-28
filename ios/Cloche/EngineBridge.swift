import ClocheEngine

/// The app's only door to the engine (rust/ios).
enum EngineBridge {
    static func selfCheck() -> Bool {
        cloche_self_check()
    }

    /// Runs off the main thread: the check's call lasts a few seconds.
    static func mediaCheck() async -> Bool {
        await Task.detached { cloche_media_check() }.value
    }
}
