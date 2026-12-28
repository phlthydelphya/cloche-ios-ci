//! Live captions made on the device.
//!
//! What this crate promises, and the tests hold it to:
//! - **Words live in memory only.** Caption text sits in a capped, in-memory log. Nothing here
//!   writes to disk, logs a word, or opens a socket. The log is wiped (zeroized) when it is
//!   cleared or dropped, so leaving the call leaves nothing behind.
//! - **Audio is not kept.** Decoded sound is downsampled into one utterance at a time and that
//!   buffer is zeroized as soon as the recogniser has read it.
//! - **Free for everyone.** Nothing here checks a pass or a plan. Captions are an accessibility
//!   feature and stay free in every edition.
//!
//! Where the words come from:
//! - The sound of the room (what other people say) is captioned on each listener's own device,
//!   by Moonshine over ONNX Runtime ([`moonshine`], feature `moonshine`).
//! - Your own words come from your mic, as the call sends it, through the same recogniser, while
//!   the mic is on and the app asks for them. They can come from the platform's speech
//!   recogniser instead where it is ready (on Windows, `Microsoft.Windows.AI.Speech`), which
//!   listens to a microphone device; see [`engine::choose`].
//! - Finished lines from the room can be translated into the listener's own language, also on
//!   the device, with Firefox Translations models ([`translate`], feature `bergamot`).
#![forbid(unsafe_code)]

pub mod audio;
pub mod captioner;
pub mod engine;
pub mod keep;
pub mod log;
pub mod segment;
pub mod translate;
pub mod vocab;
pub mod worker;

#[cfg(feature = "moonshine")]
pub mod moonshine;

pub use captioner::{Captioner, Recognizer, Silent};
pub use keep::{Keep, Kept, KeptLine};
pub use log::{CaptionLine, CaptionLog};
pub use translate::Translator;
pub use worker::Worker;

/// The slot for your own words. Everything else is someone in the room.
pub const OWN_SLOT: &str = "me";

/// The sample rate every recogniser here takes: 16 kHz mono, f32 in -1..1.
pub const RATE: u32 = 16_000;

/// Why recognition failed. Carries no words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
