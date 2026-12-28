//! Ties it together: decoded sound per speaker in, caption lines out, one recogniser shared by
//! every speaker. Runs on whatever thread calls it; [`crate::worker`] gives it a thread of its own.

use std::collections::HashMap;

use crate::audio::Downsampler;
use crate::keep::{Keep, Kept};
use crate::log::CaptionLog;
use crate::segment::{Cut, Segmenter, Tuning};
use crate::translate::Translator;
use crate::{Error, OWN_SLOT};

/// Something that turns one utterance of 16 kHz mono sound into text.
pub trait Recognizer: Send {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String, Error>;
}

impl<R: Recognizer + ?Sized> Recognizer for Box<R> {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String, Error> {
        (**self).transcribe(pcm)
    }
}

/// For a device with no recogniser for the room's sound: captions only your own words, from the
/// platform recogniser, and hears nothing else.
pub struct Silent;

impl Recognizer for Silent {
    fn transcribe(&mut self, _pcm: &[f32]) -> Result<String, Error> {
        Ok(String::new())
    }
}

struct Speaker {
    down: Downsampler,
    seg: Segmenter,
}

/// Captions for everyone this device hears. Holds one downsampler and segmenter per speaker
/// slot (a receive stream, never a name) and writes lines into its [`CaptionLog`].
pub struct Captioner<R: Recognizer> {
    recognizer: R,
    tuning: Tuning,
    speakers: HashMap<String, Speaker>,
    log: CaptionLog,
    /// Translates finished lines from the room, when the listener has picked a language.
    translator: Option<Box<dyn Translator>>,
    /// The longer copy of finished lines, while meeting notes are being made here.
    keep: Option<Keep>,
    /// Keeping is held: what was kept stays, and no new line is added.
    keep_paused: bool,
    /// Recognition failures since the last call to [`Captioner::take_failures`].
    failures: u32,
}

impl<R: Recognizer> Captioner<R> {
    pub fn new(recognizer: R) -> Self {
        Self::with_tuning(recognizer, Tuning::default())
    }

    pub fn with_tuning(recognizer: R, tuning: Tuning) -> Self {
        Self {
            recognizer,
            tuning,
            speakers: HashMap::new(),
            log: CaptionLog::new(),
            translator: None,
            keep: None,
            keep_paused: false,
            failures: 0,
        }
    }

    /// Feeds decoded sound for `slot`: interleaved i16 at `rate` Hz with `channels` channels.
    pub fn push(&mut self, slot: &str, pcm: &[i16], rate: u32, channels: usize) {
        let tuning = self.tuning;
        let speaker = self
            .speakers
            .entry(slot.to_owned())
            .or_insert_with(|| Speaker {
                down: Downsampler::new(rate),
                seg: Segmenter::new(tuning),
            });
        if speaker.down.rate() != rate.max(8_000) {
            speaker.down = Downsampler::new(rate);
        }
        let mut mono = zeroize::Zeroizing::new(Vec::new());
        speaker.down.push(pcm, channels, &mut mono);
        let cuts = speaker.seg.push(&mono);
        for cut in cuts {
            self.recognise(slot, cut);
        }
    }

    /// Ends `slot`'s current utterance now and forgets the slot (they left, or muted).
    pub fn end(&mut self, slot: &str) {
        if let Some(mut speaker) = self.speakers.remove(slot) {
            if let Some(cut) = speaker.seg.flush() {
                self.recognise(slot, cut);
            }
        }
        // A live line with nothing after it would hang there; settle or drop it.
        self.log.set_final(slot, "");
    }

    /// Starts, changes or (with `None`) stops translating finished lines from the room. Lines
    /// already shown lose their old translation; new ones get the new one.
    pub fn set_translator(&mut self, translator: Option<Box<dyn Translator>>) {
        self.translator = translator;
        self.log.clear_translations();
    }

    /// Starts or stops keeping the longer copy of finished lines (see [`crate::keep`]).
    /// Stopping wipes what was kept. Either way a pause ends.
    pub fn set_keep(&mut self, on: bool) {
        self.keep_paused = false;
        match (on, self.keep.is_some()) {
            (true, false) => self.keep = Some(Keep::default()),
            (false, true) => self.keep = None,
            _ => {}
        }
    }

    /// Holds keeping, or lets it go on: while held, what was kept stays and no new finished
    /// line is added. Nothing to hold when not keeping.
    pub fn pause_keep(&mut self, paused: bool) {
        self.keep_paused = paused && self.keep.is_some();
    }

    pub fn keeping(&self) -> bool {
        self.keep.is_some()
    }

    /// Hands over what was kept so far and keeps going, empty. Nothing if not keeping.
    pub fn take_kept(&mut self) -> Kept {
        self.keep.as_mut().map(Keep::take).unwrap_or_default()
    }

    pub fn translating(&self) -> bool {
        self.translator.is_some()
    }

    /// Puts text from another recogniser (the platform's, for your own words) in the same log.
    pub fn platform_text(&mut self, slot: &str, text: &str, is_final: bool) {
        if is_final {
            self.finish(slot, text);
        } else {
            self.log.set_partial(slot, text);
        }
    }

    /// Settles a line and, when it is someone else's, translates it.
    fn finish(&mut self, slot: &str, text: &str) {
        let Some(seq) = self.log.set_final(slot, text) else {
            return;
        };
        if let Some(keep) = self.keep.as_mut().filter(|_| !self.keep_paused) {
            keep.push(seq, slot, text);
        }
        if slot == OWN_SLOT {
            return;
        }
        if let Some(t) = self.translator.as_mut() {
            match t.translate(text) {
                Ok(out) => {
                    let out = zeroize::Zeroizing::new(out);
                    self.log.set_translation(seq, &out);
                }
                // Counted like a missed line; the reason carries no words and isn't kept.
                Err(_) => self.failures += 1,
            }
        }
    }

    pub fn log(&self) -> &CaptionLog {
        &self.log
    }

    /// Wipes every caption and every speaker's buffered sound.
    pub fn clear(&mut self) {
        self.speakers.clear();
        self.log.clear();
    }

    /// Wipes every caption and stops translating (the call ended).
    pub fn reset(&mut self) {
        self.clear();
        self.translator = None;
        self.keep = None;
        self.keep_paused = false;
    }

    pub fn take_failures(&mut self) -> u32 {
        std::mem::take(&mut self.failures)
    }

    fn recognise(&mut self, slot: &str, cut: Cut) {
        let (pcm, is_final) = match &cut {
            Cut::Partial(p) => (p, false),
            Cut::Final(p) => (p, true),
        };
        match self.recognizer.transcribe(pcm) {
            Ok(text) => {
                let text = zeroize::Zeroizing::new(text);
                if is_final {
                    self.finish(slot, &text);
                } else {
                    self.log.set_partial(slot, &text);
                }
            }
            Err(_) => {
                // The reason carries no words and isn't kept; the app only shows a count.
                self.failures += 1;
                if is_final {
                    self.log.set_final(slot, "");
                }
            }
        }
        drop(cut); // zeroized
    }
}

impl<R: Recognizer> Drop for Captioner<R> {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Says how long each utterance was, so tests can see what reached the recogniser.
    pub(crate) struct Fake {
        pub calls: usize,
        pub fail: bool,
    }

    impl Recognizer for Fake {
        fn transcribe(&mut self, pcm: &[f32]) -> Result<String, Error> {
            self.calls += 1;
            if self.fail {
                return Err(Error("model failed".into()));
            }
            Ok(format!("heard {} ms", pcm.len() / 16))
        }
    }

    pub(crate) fn speech_48k_stereo(secs_quiet: f64, secs_voice: f64) -> Vec<i16> {
        let mut v = Vec::new();
        let total = ((secs_quiet * 2.0 + secs_voice) * 48_000.0) as usize;
        let start = (secs_quiet * 48_000.0) as usize;
        let end = start + (secs_voice * 48_000.0) as usize;
        for i in 0..total {
            let s = if (start..end).contains(&i) {
                (9_000.0 * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48_000.0).sin()) as i16
            } else {
                (i % 7) as i16 - 3
            };
            v.push(s);
            v.push(s);
        }
        v
    }

    #[test]
    fn two_speakers_get_their_own_lines() {
        let mut c = Captioner::new(Fake {
            calls: 0,
            fail: false,
        });
        let a = speech_48k_stereo(1.0, 1.5);
        let b = speech_48k_stereo(1.0, 2.0);
        let (mut ia, mut ib) = (a.chunks(960), b.chunks(960));
        loop {
            let (ca, cb) = (ia.next(), ib.next());
            if ca.is_none() && cb.is_none() {
                break;
            }
            if let Some(ca) = ca {
                c.push("audio-1", ca, 48_000, 2);
            }
            if let Some(cb) = cb {
                c.push("audio-2", cb, 48_000, 2);
            }
        }
        let finals: Vec<_> = c.log().lines().iter().filter(|l| l.is_final).collect();
        assert_eq!(finals.len(), 2, "{:?}", c.log().lines().len());
        assert!(finals.iter().any(|l| l.slot == "audio-1"));
        assert!(finals.iter().any(|l| l.slot == "audio-2"));
        assert!(finals.iter().all(|l| l.text.starts_with("heard ")));
    }

    #[test]
    fn leaving_mid_sentence_settles_the_line() {
        let mut c = Captioner::new(Fake {
            calls: 0,
            fail: false,
        });
        let a = speech_48k_stereo(1.0, 3.0);
        // Stop partway through the speech.
        let cut = a.len() * 2 / 3;
        for chunk in a[..cut].chunks(960) {
            c.push("audio-1", chunk, 48_000, 2);
        }
        assert!(c.log().lines().iter().any(|l| !l.is_final));
        c.end("audio-1");
        assert!(c.log().lines().iter().all(|l| l.is_final));
        assert_eq!(c.log().lines().len(), 1);
    }

    #[test]
    fn failures_are_counted_not_shown() {
        let mut c = Captioner::new(Fake {
            calls: 0,
            fail: true,
        });
        for chunk in speech_48k_stereo(1.0, 1.5).chunks(960) {
            c.push("audio-1", chunk, 48_000, 2);
        }
        assert!(c.log().lines().is_empty());
        assert!(c.take_failures() >= 1);
        assert_eq!(c.take_failures(), 0);
    }

    #[test]
    fn platform_words_share_the_log_and_clear_wipes_all() {
        let mut c = Captioner::new(Fake {
            calls: 0,
            fail: false,
        });
        c.platform_text("me", "hi every", false);
        c.platform_text("me", "hi everyone", true);
        assert_eq!(c.log().lines().len(), 1);
        assert_eq!(&*c.log().lines()[0].text, "hi everyone");
        c.clear();
        assert!(c.log().lines().is_empty());
    }

    #[test]
    fn room_lines_are_translated_and_your_own_are_not() {
        use crate::translate::tests::Tag;
        let mut c = Captioner::new(Silent);
        c.set_translator(Some(Box::new(Tag("en-es"))));
        assert!(c.translating());
        c.platform_text(OWN_SLOT, "my words", true);
        c.platform_text("r0a", "their wo", false);
        assert!(c.log().lines()[1].translated.is_none());
        c.platform_text("r0a", "their words", true);
        c.platform_text("r1a", "boom", true);
        let lines = c.log().lines();
        assert!(lines[0].translated.is_none());
        assert_eq!(
            lines[1].translated.as_deref().map(String::as_str),
            Some("[en-es] their words")
        );
        assert!(lines[2].translated.is_none());
        assert_eq!(c.take_failures(), 1);
        c.set_translator(None);
        assert!(c.log().lines().iter().all(|l| l.translated.is_none()));
        c.set_translator(Some(Box::new(Tag("en-de"))));
        c.reset();
        assert!(!c.translating());
        assert!(c.log().lines().is_empty());
    }

    #[test]
    fn keeps_finished_lines_only_while_asked() {
        let mut c = Captioner::new(Silent);
        c.platform_text("r0a", "before", true);
        c.set_keep(true);
        c.platform_text("r0a", "parti", false);
        c.platform_text("r0a", "partial done", true);
        c.platform_text(OWN_SLOT, "mine too", true);
        // The screen's log can be wiped (the call ended) without losing what was kept.
        c.clear();
        let kept = c.take_kept();
        let texts: Vec<&str> = kept.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["partial done", "mine too"]);
        assert!(c.keeping());
        c.platform_text("r0a", "later", true);
        c.set_keep(false);
        assert!(c.take_kept().lines.is_empty());
        c.set_keep(true);
        c.reset();
        assert!(!c.keeping());
    }

    #[test]
    fn a_held_keep_keeps_what_it_has_and_adds_nothing() {
        let mut c = Captioner::new(Silent);
        c.pause_keep(true);
        c.set_keep(true);
        c.platform_text("r0a", "first", true);
        c.pause_keep(true);
        c.platform_text("r0a", "while held", true);
        assert!(c.keeping());
        c.pause_keep(false);
        c.platform_text("r0a", "after", true);
        let texts: Vec<String> = c
            .take_kept()
            .lines
            .iter()
            .map(|l| l.text.to_string())
            .collect();
        assert_eq!(texts, ["first", "after"]);
        c.pause_keep(true);
        c.set_keep(true);
        c.platform_text("r0a", "set_keep ends a pause", true);
        assert_eq!(c.take_kept().lines.len(), 1);
        c.pause_keep(true);
        c.set_keep(false);
        c.set_keep(true);
        c.platform_text("r0a", "fresh", true);
        assert_eq!(c.take_kept().lines.len(), 1);
    }
}
