//! A second, longer copy of finished lines, kept only while something asks for it (meeting
//! notes, when the host has turned them on and this device may make them).
//!
//! The caption log holds the last few hundred lines for the screen. Notes need the whole call,
//! so finished lines are copied here as they settle. Still memory only: capped, zeroized when
//! taken, cleared or dropped, and never written anywhere.

use serde::Serialize;
use zeroize::Zeroizing;

/// About a long meeting's worth of words. Past this the oldest lines go first.
pub const MAX_BYTES: usize = 1024 * 1024;

/// One finished line: who (a slot, never a name) and what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeptLine {
    pub seq: u64,
    pub slot: String,
    #[serde(serialize_with = "ser_text")]
    pub text: Zeroizing<String>,
}

fn ser_text<S: serde::Serializer>(t: &Zeroizing<String>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(t)
}

impl Drop for KeptLine {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.slot);
    }
}

/// Finished lines in the order they settled.
#[derive(Debug, Default)]
pub struct Keep {
    lines: Vec<KeptLine>,
    bytes: usize,
    /// Lines went because the copy grew past [`MAX_BYTES`].
    trimmed: bool,
}

/// What [`Keep::take`] hands over: the lines, and whether the start of the call is missing.
#[derive(Debug, Default)]
pub struct Kept {
    pub lines: Vec<KeptLine>,
    pub trimmed: bool,
}

impl Keep {
    pub fn push(&mut self, seq: u64, slot: &str, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.bytes += text.len();
        self.lines.push(KeptLine {
            seq,
            slot: slot.to_owned(),
            text: Zeroizing::new(text.to_owned()),
        });
        while self.bytes > MAX_BYTES && !self.lines.is_empty() {
            let gone = self.lines.remove(0);
            self.bytes -= gone.text.len();
            self.trimmed = true;
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Hands every line over and starts empty.
    pub fn take(&mut self) -> Kept {
        self.bytes = 0;
        Kept {
            lines: std::mem::take(&mut self.lines),
            trimmed: std::mem::take(&mut self.trimmed),
        }
    }

    pub fn clear(&mut self) {
        drop(self.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_finished_lines_in_order_and_hands_them_over_once() {
        let mut k = Keep::default();
        k.push(3, "r0a", " Hello. ");
        k.push(4, "me", "");
        k.push(2, "r1a", "Hi.");
        assert_eq!(k.len(), 2);
        assert_eq!(k.bytes(), "Hello.".len() + "Hi.".len());
        let kept = k.take();
        assert_eq!(kept.lines[0].text.as_str(), "Hello.");
        assert_eq!(kept.lines[1].slot, "r1a");
        assert!(!kept.trimmed);
        assert!(k.is_empty());
        assert_eq!(k.bytes(), 0);
    }

    #[test]
    fn a_very_long_call_drops_its_oldest_lines() {
        let mut k = Keep::default();
        let line = "x".repeat(100_000);
        for i in 0..12 {
            k.push(i, "r0a", &line);
        }
        assert!(k.bytes() <= MAX_BYTES);
        let kept = k.take();
        assert!(kept.trimmed);
        assert_eq!(kept.lines.first().map(|l| l.seq), Some(2));
    }
}
