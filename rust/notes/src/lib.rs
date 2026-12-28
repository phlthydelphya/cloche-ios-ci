//! Meeting notes, made on the device.
//!
//! What this crate promises, and the tests hold it to:
//! - **Only when the room allows it.** Notes are part of the paid pass. They are made only in a
//!   paid room, only after the host has turned them on for the room, never where an
//!   organisation has turned them off, and only if this person wants them ([`gate::Switch`]).
//!   Everyone in the room is shown that notes are on while the host has them on.
//! - **Words live in memory only.** The transcript is built from the captions' finished lines,
//!   held in memory, handed to the model and wiped. Nothing is written to disk or sent anywhere.
//! - **Shown once.** The summary is handed over once when the call ends ([`summary::Once`]) and
//!   wiped; the app shows it and keeps nothing.
//!
//! The model is a small local one (Qwen3.5-4B, Apache-2.0) in strict-JSON mode behind
//! [`summary::Generator`], so the notes logic is the same whichever model runs it.
#![forbid(unsafe_code)]

pub mod gate;
#[cfg(feature = "llama")]
pub mod qwen;
pub mod summary;
pub mod transcript;

pub use gate::Switch;
pub use summary::{Generator, Notes, Once, Summarizer, Task};
pub use transcript::Transcript;

/// Why notes couldn't be made. Carries no words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
