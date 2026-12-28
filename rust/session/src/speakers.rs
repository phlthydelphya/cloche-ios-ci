//! Who is speaking, from each member's voice level (the PWA's
//! `speakerSmoothing.ts` `SpeakerSmoothingEngine` with `speakerFeed.ts`'s
//! settings). A level must hold for a while before its member counts as
//! speaking, and the active speaker keeps the stage through short pauses, so
//! a cough or a crossed word does not move it. Nothing here touches keys,
//! frames or the network: it only reads levels the call measured.

use std::collections::HashMap;

/// The averaging window for a member's level, in ms.
const WINDOW_MS: u64 = 300;
/// Speech must last this long to count (speakerFeed.ts sets 700).
const QUALIFY_MS: u64 = 700;
/// The active speaker keeps the stage this long after falling quiet
/// (speakerFeed.ts sets 2500).
const HOLD_MS: u64 = 2500;
/// The level speech reaches; speech sits near 0.05-0.3 RMS and the web
/// multiplies by 3. UNVERIFIED calibration, as on the web.
const THRESHOLD: f64 = 0.15;
/// Members who spoke within this long are recent (`RECENT_SPEECH_MS`).
const RECENT_MS: u64 = 12_000;

#[derive(Default)]
struct Voice {
    samples: Vec<(u64, f64)>,
    speech_start: Option<u64>,
    last_audible: u64,
    last_qualified: Option<u64>,
    smoothed: f64,
    qualified: bool,
}

/// The room's speakers as one member hears them.
#[derive(Default)]
pub struct Speakers {
    voices: HashMap<String, Voice>,
    active: Option<String>,
    active_last_spoke: u64,
    /// What the shell was last told.
    told: (Option<String>, Vec<String>),
}

impl Speakers {
    /// One reading of everyone heard, at `now` ms. A member not in `levels`
    /// is no longer heard and leaves the stage. Returns the active speaker
    /// and the recent ones, newest first, when either changed.
    pub fn tick(
        &mut self,
        levels: &[(String, f64)],
        now: u64,
    ) -> Option<(Option<String>, Vec<String>)> {
        self.voices
            .retain(|id, _| levels.iter().any(|(heard, _)| heard == id));
        if self
            .active
            .as_ref()
            .is_some_and(|id| !self.voices.contains_key(id))
        {
            self.active = None;
        }
        for (id, level) in levels {
            self.update(id, *level, now);
        }
        let active = self.resolve(now);
        let recent = self.recent(now);
        let next = (active, recent);
        if next == self.told {
            return None;
        }
        self.told = next.clone();
        Some(next)
    }

    fn update(&mut self, id: &str, level: f64, now: u64) {
        let voice = self.voices.entry(id.to_owned()).or_default();
        voice.samples.push((now, level));
        let cutoff = now.saturating_sub(WINDOW_MS);
        voice.samples.retain(|&(at, _)| at >= cutoff);
        voice.smoothed =
            voice.samples.iter().map(|&(_, l)| l).sum::<f64>() / voice.samples.len() as f64;
        let audible = voice.smoothed >= THRESHOLD;
        if audible {
            let start = *voice.speech_start.get_or_insert(now);
            voice.last_audible = now;
            voice.qualified = now - start >= QUALIFY_MS;
            if voice.qualified {
                voice.last_qualified = Some(now);
            }
        } else {
            voice.speech_start = None;
            voice.qualified = false;
        }
        if audible && self.active.as_deref() == Some(id) {
            self.active_last_spoke = now;
        }
    }

    fn confidence(voice: &Voice, now: u64) -> f64 {
        if !voice.qualified {
            return 0.0;
        }
        let duration = voice
            .speech_start
            .map_or(0.0, |s| (now - s).min(5000) as f64 / 5000.0);
        let recency = (1.0 - (now - voice.last_audible) as f64 / 2000.0).max(0.0);
        voice.smoothed * 0.5 + duration * 0.3 + recency * 0.2
    }

    fn resolve(&mut self, now: u64) -> Option<String> {
        let quiet = now.saturating_sub(self.active_last_spoke);
        if self.active.is_some() && quiet < HOLD_MS {
            return self.active.clone();
        }
        let mut best: Option<(&String, f64)> = None;
        for (id, voice) in &self.voices {
            let c = Self::confidence(voice, now);
            // Ties go to the lower id, so a reading never depends on map order.
            if voice.qualified
                && c > 0.0
                && best.is_none_or(|(b, bc)| c > bc || (c == bc && id < b))
            {
                best = Some((id, c));
            }
        }
        match best {
            Some((id, _)) if self.active.as_ref() != Some(id) => {
                self.active = Some(id.clone());
                self.active_last_spoke = now;
            }
            None if quiet >= HOLD_MS * 2 => self.active = None,
            _ => {}
        }
        self.active.clone()
    }

    fn recent(&self, now: u64) -> Vec<String> {
        let mut recent: Vec<(&String, u64)> = self
            .voices
            .iter()
            .filter_map(|(id, v)| Some((id, v.last_qualified?)))
            .filter(|&(_, at)| now - at < RECENT_MS)
            .collect();
        recent.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        recent.into_iter().map(|(id, _)| id.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `levels` every 150 ms (the web's tick) from `from` to `to`, and
    /// returns the last change seen.
    fn run(
        s: &mut Speakers,
        levels: &[(&str, f64)],
        from: u64,
        to: u64,
    ) -> Option<(Option<String>, Vec<String>)> {
        let levels: Vec<(String, f64)> = levels.iter().map(|&(i, l)| (i.into(), l)).collect();
        let mut last = None;
        let mut t = from;
        while t <= to {
            if let Some(change) = s.tick(&levels, t) {
                last = Some(change);
            }
            t += 150;
        }
        last
    }

    fn active(s: &Speakers) -> Option<&str> {
        s.told.0.as_deref()
    }

    #[test]
    fn speech_counts_only_once_it_has_lasted() {
        let mut s = Speakers::default();
        run(&mut s, &[("ada", 0.5), ("bo", 0.0)], 0, 600);
        assert_eq!(active(&s), None, "600 ms of speech is not yet speaking");
        run(&mut s, &[("ada", 0.5), ("bo", 0.0)], 750, 900);
        assert_eq!(active(&s), Some("ada"));
        assert_eq!(s.told.1, vec!["ada".to_string()]);
    }

    #[test]
    fn a_short_sound_never_takes_the_stage() {
        let mut s = Speakers::default();
        // A 300 ms cough, then quiet, over and over.
        for round in 0..5 {
            let t = round * 2000;
            run(&mut s, &[("ada", 0.9)], t, t + 300);
            run(&mut s, &[("ada", 0.0)], t + 450, t + 1950);
        }
        assert_eq!(active(&s), None);
    }

    #[test]
    fn the_speaker_keeps_the_stage_through_a_pause_then_hands_it_on() {
        let mut s = Speakers::default();
        run(&mut s, &[("ada", 0.5), ("bo", 0.0)], 0, 1500);
        assert_eq!(active(&s), Some("ada"));
        // Ada pauses while Bo speaks: Ada holds the stage for 2.5 s.
        run(&mut s, &[("ada", 0.0), ("bo", 0.5)], 1650, 3900);
        assert_eq!(active(&s), Some("ada"));
        run(&mut s, &[("ada", 0.0), ("bo", 0.5)], 4050, 4500);
        assert_eq!(active(&s), Some("bo"));
        assert_eq!(s.told.1, vec!["bo".to_string(), "ada".to_string()]);
    }

    #[test]
    fn the_stage_empties_after_a_long_quiet_and_recent_speech_fades() {
        let mut s = Speakers::default();
        run(&mut s, &[("ada", 0.5)], 0, 1500);
        // Her last audible reading is at 1800 ms, as the window drains.
        run(&mut s, &[("ada", 0.0)], 1650, 6750);
        assert_eq!(active(&s), Some("ada"), "not yet quiet for twice the hold");
        run(&mut s, &[("ada", 0.0)], 6900, 6900);
        assert_eq!(active(&s), None, "quiet for twice the hold");
        assert_eq!(s.told.1, vec!["ada".to_string()]);
        run(&mut s, &[("ada", 0.0)], 7050, 13_950);
        assert!(s.told.1.is_empty(), "12 s after the last speech");
    }

    #[test]
    fn someone_no_longer_heard_leaves_the_stage_at_once() {
        let mut s = Speakers::default();
        run(&mut s, &[("ada", 0.5), ("bo", 0.0)], 0, 1500);
        assert_eq!(active(&s), Some("ada"));
        let change = s.tick(&[("bo".into(), 0.0)], 1650);
        assert_eq!(change, Some((None, vec![])));
    }

    #[test]
    fn nothing_is_said_while_nothing_changes() {
        let mut s = Speakers::default();
        assert_eq!(s.tick(&[("ada".into(), 0.0)], 0), None);
        run(&mut s, &[("ada", 0.5)], 150, 1500);
        assert_eq!(s.tick(&[("ada".into(), 0.5)], 1650), None);
    }
}
