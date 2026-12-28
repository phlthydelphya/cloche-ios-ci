//! Cuts 16 kHz mono audio into utterances at pauses, for a recogniser that reads one utterance
//! at a time, and offers the utterance so far now and then for a line that updates live.

use crate::RATE;
use zeroize::Zeroizing;

const FRAME: usize = (RATE as usize) / 50; // 20 ms

/// Tuning for the segmenter.
#[derive(Debug, Clone, Copy)]
pub struct Tuning {
    /// Silence this long ends an utterance. Longer than the pauses people make inside a
    /// sentence, so its pieces aren't recognised and translated apart.
    pub hangover_ms: u32,
    /// Once an utterance is this long, a silence of `long_hangover_ms` ends it, so it ends at a
    /// pause and not mid-word at `max_ms`.
    pub long_ms: u32,
    pub long_hangover_ms: u32,
    /// An utterance this long is cut and a new one starts.
    pub max_ms: u32,
    /// Utterances with less voiced sound than this are dropped (a cough, a click).
    pub min_voiced_ms: u32,
    /// Sound kept from before the speech started, so first syllables aren't clipped.
    pub preroll_ms: u32,
    /// How often to offer the utterance so far; 0 turns live lines off. Past four times this,
    /// each wait is a quarter of the utterance, because the recogniser reads it all again.
    pub partial_every_ms: u32,
    /// The quietest RMS (0 to 1) that counts as speech, however quiet the room.
    pub min_level: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            hangover_ms: 900,
            long_ms: 10_000,
            long_hangover_ms: 450,
            max_ms: 12_000,
            min_voiced_ms: 250,
            preroll_ms: 200,
            partial_every_ms: 1_000,
            min_level: 0.006,
        }
    }
}

/// What the segmenter hands on.
#[derive(Debug)]
pub enum Cut {
    /// The utterance so far; the speaker is still talking.
    Partial(Zeroizing<Vec<f32>>),
    /// A whole utterance.
    Final(Zeroizing<Vec<f32>>),
}

pub struct Segmenter {
    tuning: Tuning,
    pending: Zeroizing<Vec<f32>>,
    preroll: Zeroizing<Vec<f32>>,
    speech: Zeroizing<Vec<f32>>,
    speaking: bool,
    voiced_frames: u32,
    silent_frames: u32,
    loud_run: u32,
    since_partial: usize,
    /// Recent frame levels (numbers only, never sound): the quietest of them is the room's
    /// noise floor. Speech always dips between syllables; a steady hum never does.
    levels: Vec<f32>,
    next_level: usize,
}

/// How far back the noise floor looks: 3 s of 20 ms frames.
const FLOOR_FRAMES: usize = 150;

impl Segmenter {
    pub fn new(tuning: Tuning) -> Self {
        Self {
            tuning,
            pending: Zeroizing::new(Vec::new()),
            preroll: Zeroizing::new(Vec::new()),
            speech: Zeroizing::new(Vec::new()),
            speaking: false,
            voiced_frames: 0,
            silent_frames: 0,
            loud_run: 0,
            since_partial: 0,
            levels: Vec::with_capacity(FLOOR_FRAMES),
            next_level: 0,
        }
    }

    /// Feeds 16 kHz mono audio; returns any cuts it completes.
    pub fn push(&mut self, audio: &[f32]) -> Vec<Cut> {
        let mut cuts = Vec::new();
        self.pending.extend_from_slice(audio);
        let whole = self.pending.len() / FRAME * FRAME;
        let frames: Zeroizing<Vec<f32>> = Zeroizing::new(self.pending.drain(..whole).collect());
        for frame in frames.as_chunks::<FRAME>().0 {
            self.frame(frame, &mut cuts);
        }
        cuts
    }

    /// Ends the current utterance now (the speaker's slot went away, or captions turned off).
    pub fn flush(&mut self) -> Option<Cut> {
        let cut = self.finish();
        self.pending.clear();
        self.preroll.clear();
        cut
    }

    fn ms_frames(ms: u32) -> u32 {
        ms / 20
    }

    fn frame(&mut self, frame: &[f32], cuts: &mut Vec<Cut>) {
        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        if self.levels.len() < FLOOR_FRAMES {
            self.levels.push(rms);
        } else {
            self.levels[self.next_level] = rms;
            self.next_level = (self.next_level + 1) % FLOOR_FRAMES;
        }
        let floor = self.levels.iter().copied().fold(f32::INFINITY, f32::min);
        let threshold = (floor * 3.0).max(self.tuning.min_level);
        let loud = rms > threshold;
        self.loud_run = if loud { self.loud_run + 1 } else { 0 };

        if !self.speaking {
            self.preroll.extend_from_slice(frame);
            let keep = (self.tuning.preroll_ms as usize * RATE as usize / 1000).max(FRAME);
            if self.preroll.len() > keep {
                let extra = self.preroll.len() - keep;
                self.preroll.drain(..extra);
            }
            if self.loud_run >= 2 {
                self.speaking = true;
                self.speech.extend_from_slice(&self.preroll);
                self.preroll.clear();
                self.voiced_frames = self.loud_run;
                self.silent_frames = 0;
                self.since_partial = self.speech.len();
            }
            return;
        }

        self.speech.extend_from_slice(frame);
        self.since_partial += frame.len();
        if loud {
            self.voiced_frames += 1;
            self.silent_frames = 0;
        } else {
            self.silent_frames += 1;
        }

        let spoken_ms = self.speech.len() * 1000 / RATE as usize;
        let hangover = if spoken_ms >= self.tuning.long_ms as usize {
            self.tuning.long_hangover_ms
        } else {
            self.tuning.hangover_ms
        };
        if self.silent_frames >= Self::ms_frames(hangover)
            || spoken_ms >= self.tuning.max_ms as usize
        {
            if let Some(cut) = self.finish() {
                cuts.push(cut);
            }
            return;
        }
        let every = self.tuning.partial_every_ms as usize * RATE as usize / 1000;
        if every > 0
            && self.since_partial >= every.max(self.speech.len() / 4)
            && self.voiced_frames >= Self::ms_frames(self.tuning.min_voiced_ms)
        {
            self.since_partial = 0;
            cuts.push(Cut::Partial(Zeroizing::new(self.speech.to_vec())));
        }
    }

    fn finish(&mut self) -> Option<Cut> {
        let was_speaking = std::mem::replace(&mut self.speaking, false);
        let voiced = std::mem::take(&mut self.voiced_frames);
        self.silent_frames = 0;
        self.since_partial = 0;
        let speech = Zeroizing::new(std::mem::take(&mut *self.speech));
        if !was_speaking || voiced < Self::ms_frames(self.tuning.min_voiced_ms) {
            return None;
        }
        Some(Cut::Final(speech))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, level: f32, seed: &mut u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * level
            })
            .collect()
    }

    fn voice(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| 0.3 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 16_000.0).sin())
            .collect()
    }

    fn run(seg: &mut Segmenter, audio: &[f32]) -> Vec<Cut> {
        audio.chunks(160).flat_map(|c| seg.push(c)).collect()
    }

    #[test]
    fn one_utterance_between_pauses() {
        let mut seed = 7;
        let mut audio = noise(16_000, 0.001, &mut seed);
        audio.extend(voice(24_000)); // 1.5 s
        audio.extend(noise(16_000, 0.001, &mut seed));
        let mut seg = Segmenter::new(Tuning {
            partial_every_ms: 0,
            ..Tuning::default()
        });
        let cuts = run(&mut seg, &audio);
        let finals: Vec<_> = cuts
            .iter()
            .filter_map(|c| match c {
                Cut::Final(a) => Some(a.len()),
                _ => None,
            })
            .collect();
        assert_eq!(finals.len(), 1, "{finals:?}");
        // The speech, plus preroll and hangover.
        assert!(
            finals[0] >= 24_000 && finals[0] < 24_000 + 20_000,
            "{}",
            finals[0]
        );
    }

    #[test]
    fn partials_while_talking() {
        let mut seed = 1;
        let mut audio = noise(8_000, 0.001, &mut seed);
        audio.extend(voice(16_000 * 3));
        audio.extend(noise(16_000, 0.001, &mut seed));
        let mut seg = Segmenter::new(Tuning::default());
        let cuts = run(&mut seg, &audio);
        let partials = cuts.iter().filter(|c| matches!(c, Cut::Partial(_))).count();
        let finals = cuts.iter().filter(|c| matches!(c, Cut::Final(_))).count();
        assert!((2..=4).contains(&partials), "{partials}");
        assert_eq!(finals, 1);
    }

    /// Speech-like: a tone whose loudness rises and falls four times a second, dipping low
    /// between syllables but never pausing.
    fn syllables(n: usize) -> Vec<f32> {
        voice(n)
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let env =
                    0.55 + 0.45 * (2.0 * std::f32::consts::PI * 4.0 * i as f32 / 16_000.0).sin();
                s * env.max(0.08)
            })
            .collect()
    }

    #[test]
    fn long_speech_is_cut_at_max() {
        let mut seed = 5;
        let mut audio = noise(8_000, 0.001, &mut seed);
        audio.extend(syllables(16_000 * 30));
        let mut seg = Segmenter::new(Tuning {
            partial_every_ms: 0,
            ..Tuning::default()
        });
        let cuts = run(&mut seg, &audio);
        let finals = cuts.iter().filter(|c| matches!(c, Cut::Final(_))).count();
        assert!(finals >= 2, "{finals}");
        for c in &cuts {
            if let Cut::Final(a) = c {
                assert!(a.len() <= 12 * 16_000 + 320);
            }
        }
    }

    /// How many whole utterances `audio` makes with the default tuning.
    fn finals(audio: &[f32]) -> usize {
        let mut seg = Segmenter::new(Tuning::default());
        let cuts = run(&mut seg, audio);
        cuts.iter().filter(|c| matches!(c, Cut::Final(_))).count()
    }

    #[test]
    fn a_short_pause_does_not_split_a_sentence() {
        let mut seed = 11;
        let mut audio = noise(16_000, 0.001, &mut seed);
        audio.extend(voice(16_000));
        audio.extend(noise(9_600, 0.001, &mut seed)); // 600 ms
        audio.extend(voice(16_000));
        audio.extend(noise(24_000, 0.001, &mut seed));
        assert_eq!(finals(&audio), 1);
    }

    #[test]
    fn live_lines_come_less_often_as_they_grow() {
        let mut seg = Segmenter::new(Tuning::default());
        let cuts = run(&mut seg, &syllables(16_000 * 11));
        let sizes: Vec<_> = cuts
            .iter()
            .map(|c| match c {
                Cut::Partial(a) | Cut::Final(a) => a.len(),
            })
            .collect();
        assert!((5..=8).contains(&sizes.len()), "{sizes:?}");
        assert!(sizes.windows(2).all(|w| w[1] - w[0] >= w[1] / 4));
    }

    #[test]
    fn a_long_utterance_ends_at_a_short_pause() {
        let mut seed = 13;
        let mut audio = noise(16_000, 0.001, &mut seed);
        audio.extend(syllables(16_000 * 10));
        audio.extend(noise(9_600, 0.001, &mut seed)); // 600 ms
        audio.extend(syllables(16_000 * 2));
        audio.extend(noise(24_000, 0.001, &mut seed));
        assert_eq!(finals(&audio), 2);
    }

    #[test]
    fn clicks_and_silence_make_nothing() {
        let mut seed = 3;
        let mut audio = noise(16_000, 0.001, &mut seed);
        audio.extend(voice(1_600)); // 100 ms
        audio.extend(noise(16_000, 0.001, &mut seed));
        let mut seg = Segmenter::new(Tuning::default());
        assert!(run(&mut seg, &audio).is_empty());
        assert!(seg.flush().is_none());
    }

    #[test]
    fn steady_room_noise_is_not_speech() {
        let mut seed = 9;
        let audio = noise(16_000 * 5, 0.02, &mut seed);
        let mut seg = Segmenter::new(Tuning::default());
        assert!(run(&mut seg, &audio).is_empty());
        assert!(seg.flush().is_none());
    }
}
