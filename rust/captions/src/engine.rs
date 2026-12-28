//! Which recogniser captions which sound.
//!
//! The platform recogniser on Windows (`Microsoft.Windows.AI.Speech`) listens to a microphone
//! device, so it can caption your own words but not the decoded sound of other people. The
//! sound of the room is always captioned by Moonshine on the listener's own device.

/// Whose words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The person using this device, from their microphone.
    OwnMic,
    /// Someone else in the call, from the sound this device received and decoded.
    Room,
}

/// The platform recogniser's state, as the app reads it from the OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Ready to use now.
    Ready,
    /// Supported here, but its model is still to be fetched by the OS.
    NotReady,
    /// Not on this OS or hardware, or turned off by policy.
    Unavailable,
}

/// The recogniser to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Platform,
    Moonshine,
    /// No recogniser can run here; captions for this sound are off.
    None,
}

/// Picks the recogniser for `source`. `moonshine` says whether the Moonshine model files and
/// the ONNX Runtime library are present and loaded.
pub fn choose(source: Source, platform: Platform, moonshine: bool) -> Engine {
    match (source, platform, moonshine) {
        (Source::OwnMic, Platform::Ready, _) => Engine::Platform,
        (_, _, true) => Engine::Moonshine,
        _ => Engine::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_sound_is_always_moonshine() {
        for p in [Platform::Ready, Platform::NotReady, Platform::Unavailable] {
            assert_eq!(choose(Source::Room, p, true), Engine::Moonshine);
            assert_eq!(choose(Source::Room, p, false), Engine::None);
        }
    }

    #[test]
    fn own_words_prefer_the_platform_then_fall_back() {
        assert_eq!(
            choose(Source::OwnMic, Platform::Ready, true),
            Engine::Platform
        );
        assert_eq!(
            choose(Source::OwnMic, Platform::Ready, false),
            Engine::Platform
        );
        assert_eq!(
            choose(Source::OwnMic, Platform::NotReady, true),
            Engine::Moonshine
        );
        assert_eq!(
            choose(Source::OwnMic, Platform::Unavailable, false),
            Engine::None
        );
    }
}
