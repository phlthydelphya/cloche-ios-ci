//! The room's call (feature `media`): one SFrame authority on a serial the
//! MLS client issued, every committed epoch installed into it, and the
//! bridge's offers answered (app.js `startMedia`, `refreshMediaKey`,
//! `handleOffer`). The page-map names the member on each receive video mid
//! (app.js `onPageMap`), so the shell's sink sees members, never mids.
//! Without the feature there is no call, and no build of this crate needs
//! libwebrtc.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// The rate of the sound [`Heard`] keeps (`cloche_rtc::HEARD_RATE`).
const HEARD_RATE: u32 = 16_000;

/// Each heard member's decoded voice, and this member's own, mono, while live
/// captions are on: at most two seconds each, waiting for this device's own
/// recogniser. It keeps nothing while they are off, and turning them off wipes
/// what waits. This member's own voice waits only while the captions ask for it
/// and the mic is on, too: either one off wipes it at once.
#[derive(Debug, Default)]
pub struct Heard(Mutex<HeardState>);

#[derive(Debug, Default)]
struct HeardState {
    on: bool,
    /// The captions ask for this member's own voice.
    own_wanted: bool,
    /// The mic is on: the room hears this member.
    mic: bool,
    sound: HashMap<String, Waiting>,
    /// Apart from `sound`, so no member's id can stand for this member.
    own: Waiting,
}

impl HeardState {
    fn own(&self) -> bool {
        self.on && self.own_wanted && self.mic
    }

    fn wipe(&mut self) {
        self.sound.clear();
        self.own.wipe();
    }
}

/// One voice's waiting samples, zeroed as they go.
#[derive(Debug, Default)]
struct Waiting(VecDeque<i16>);

impl Waiting {
    /// Adds samples, dropping the oldest past two seconds.
    fn push(&mut self, samples: &[i16]) {
        self.0.extend(samples);
        let excess = self.0.len().saturating_sub(HEARD_RATE as usize * 2);
        self.0.iter_mut().take(excess).for_each(|s| *s = 0);
        self.0.drain(..excess);
    }

    /// Moves samples into `out`: how many.
    fn take(&mut self, out: &mut [i16]) -> usize {
        let n = out.len().min(self.0.len());
        for (o, s) in out.iter_mut().zip(self.0.iter_mut()) {
            *o = std::mem::take(s);
        }
        self.0.drain(..n);
        n
    }

    fn wipe(&mut self) {
        self.0.iter_mut().for_each(|s| *s = 0);
        self.0.clear();
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.wipe();
    }
}

// Without `media` no call pushes sound, so only the shell's side is used.
#[cfg_attr(not(feature = "media"), allow(dead_code))]
impl Heard {
    fn state(&self) -> std::sync::MutexGuard<'_, HeardState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Live captions are on.
    pub fn on(&self) -> bool {
        self.state().on
    }

    /// Captions on or off; off wipes every voice's waiting sound.
    pub fn set(&self, on: bool) {
        let mut state = self.state();
        state.on = on;
        if !on {
            state.wipe();
        }
    }

    /// Whether this member's own voice is kept now: captions are on and ask
    /// for it, and the mic is on.
    pub fn own(&self) -> bool {
        self.state().own()
    }

    /// The captions ask for this member's own voice, or stop; stopping wipes
    /// what waits of it.
    pub fn set_own(&self, on: bool) {
        let mut state = self.state();
        state.own_wanted = on;
        if !on {
            state.own.wipe();
        }
    }

    /// The mic went on or off; off wipes this member's waiting voice.
    pub fn set_mic(&self, on: bool) {
        let mut state = self.state();
        state.mic = on;
        if !on {
            state.own.wipe();
        }
    }

    /// Wipes what waits, keeping captions as they are: the call ended.
    pub fn clear(&self) {
        self.state().wipe();
    }

    /// Adds `member`'s mono samples, dropping the oldest past two seconds.
    pub fn push(&self, member: &str, samples: &[i16]) {
        let mut state = self.state();
        if !state.on {
            return;
        }
        state
            .sound
            .entry(member.to_owned())
            .or_default()
            .push(samples);
    }

    /// Adds this member's own mono samples, while [`Heard::own`].
    pub fn push_own(&self, samples: &[i16]) {
        let mut state = self.state();
        if state.own() {
            state.own.push(samples);
        }
    }

    /// Moves `member`'s waiting sound into `out` and wipes it here: (samples
    /// moved, their rate). `(0, 0)` for a member with none.
    pub fn take(&self, member: &str, out: &mut [i16]) -> (usize, u32) {
        let mut state = self.state();
        let Some(waiting) = state.sound.get_mut(member) else {
            return (0, 0);
        };
        let n = waiting.take(out);
        if waiting.0.is_empty() {
            state.sound.remove(member);
        }
        (n, HEARD_RATE)
    }

    /// Moves this member's own waiting sound into `out`, as [`Heard::take`].
    pub fn take_own(&self, out: &mut [i16]) -> (usize, u32) {
        match self.state().own.take(out) {
            0 => (0, 0),
            n => (n, HEARD_RATE),
        }
    }
}

#[cfg(feature = "media")]
mod imp {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use cloche_primitives::Primitives;
    use cloche_rtc::libwebrtc::{
        audio_frame::AudioFrame, video_frame::BoxVideoFrame,
        video_source::native::NativeVideoSource,
    };
    use cloche_rtc::{Audio, AudioSink, Call, ShareSound, Video};
    use rustwinui_engine::media::{Epoch, Media};
    use rustwinui_engine::protocol::PageSlot;

    use cloche_rtc::is_share_sound;

    use super::Heard;
    use crate::{member_id, video_label, voice_label};

    const _: () = assert!(super::HEARD_RATE as i32 == cloche_rtc::HEARD_RATE);

    /// Each decoded frame of a member's camera, named by their client id, or
    /// of their share, named `<id>.share`. Called on the call's video thread.
    pub type MemberSink = Box<dyn FnMut(&str, BoxVideoFrame) + Send>;

    /// The member's camera, and where the room's cameras go. The default
    /// sends no video and asks for none.
    #[derive(Default)]
    pub struct CallVideo {
        /// Frames the shell feeds (`cloche_rtc::video_source`).
        pub camera: Option<NativeVideoSource>,
        pub sink: Option<MemberSink>,
    }

    /// A visit's audio and video, for each time it joins the call: a guest
    /// sent back to the waiting room joins again with the same.
    pub struct Feeds {
        audio: Audio,
        camera: Option<NativeVideoSource>,
        sink: Option<Arc<Mutex<MemberSink>>>,
    }

    impl Feeds {
        pub fn new(audio: Audio, video: CallVideo) -> Self {
            Self {
                audio,
                camera: video.camera,
                sink: video.sink.map(|s| Arc::new(Mutex::new(s))),
            }
        }

        /// The audio and video for one join.
        pub fn take(&self) -> (Audio, CallVideo) {
            let sink = self.sink.clone().map(|shared| {
                Box::new(move |label: &str, frame: BoxVideoFrame| {
                    if let Ok(mut sink) = shared.lock() {
                        sink(label, frame);
                    }
                }) as MemberSink
            });
            let video = CallVideo {
                camera: self.camera.clone(),
                sink,
            };
            (self.audio.clone(), video)
        }
    }

    /// The live call. Dropping it without [`Joined::close`] still stops media.
    pub struct Joined {
        call: Call,
        media: Arc<Mutex<Media>>,
        p: &'static dyn Primitives,
        /// Each receive video mid's label, from the latest page-map.
        labels: Arc<Mutex<HashMap<String, String>>>,
        /// Each pooled receive audio mid's member, from the latest page-map.
        voices: Arc<Mutex<HashMap<String, String>>>,
        /// Where the members' voices go while live captions are on.
        listening: Option<Arc<Heard>>,
        /// This member's own voice goes to captions too.
        hearing_own: bool,
        /// Each audio mid's last energy reading: (energy, seconds).
        heard: HashMap<String, (f64, f64)>,
        /// The mic's last energy reading, as sent: (energy, seconds).
        mic_heard: Option<(f64, f64)>,
        /// Each pooled share sound mid's owner, from the latest page-map.
        share_sounds: HashMap<String, String>,
        /// The members holding a share slot now.
        sharers: Vec<String>,
        /// This member's own screen, while it is on the share sender.
        screen: Option<Screen>,
        /// The mic and camera last put on the call: (mic, camera).
        sent: Option<(bool, bool)>,
        /// The room's sound is silenced: this member's room is covered.
        deaf: bool,
        wants_video: bool,
    }

    impl Joined {
        /// Takes a serial, installs the current epoch, and makes the peer
        /// connection. The caller then sends `media-join`.
        pub fn start(
            p: &'static dyn Primitives,
            mls: &mut cloche_mls::Client,
            group_id: &[u8],
            audio: Audio,
            video: CallVideo,
        ) -> Result<Self, ()> {
            let serial = mls.allocate_sender_serial(group_id).map_err(|_| ())?;
            let media = Arc::new(Mutex::new(Media::new(serial)));
            let labels: Arc<Mutex<HashMap<String, String>>> = Arc::default();
            let wants_video = video.sink.is_some();
            // A frame on a mid the page-map has not named yet is not shown.
            let sink = video.sink.map(|mut sink| {
                let labels = labels.clone();
                Box::new(move |mid: &str, frame: BoxVideoFrame| {
                    let label = labels.lock().ok().and_then(|l| l.get(mid).cloned());
                    if let Some(label) = label {
                        sink(&label, frame);
                    }
                }) as cloche_rtc::VideoSink
            });
            let video = Video {
                camera: video.camera,
                sink,
            };
            let call = Call::new(p, media.clone(), audio, video).map_err(|_| ())?;
            let mut joined = Self {
                call,
                media,
                p,
                labels,
                voices: Arc::default(),
                listening: None,
                hearing_own: false,
                heard: HashMap::new(),
                share_sounds: HashMap::new(),
                sharers: Vec::new(),
                screen: None,
                sent: None,
                mic_heard: None,
                deaf: false,
                wants_video,
            };
            joined.install(mls, group_id, false)?;
            Ok(joined)
        }

        /// Installs the group's current epoch. `removal` wipes every older key.
        /// A refused install has closed the authority: the session must end.
        pub fn install(
            &mut self,
            mls: &cloche_mls::Client,
            group_id: &[u8],
            removal: bool,
        ) -> Result<(), ()> {
            let e = mls.media_epoch(group_id).map_err(|_| ())?;
            let epoch = Epoch {
                epoch: e.epoch,
                context_hash: e.context_hash,
                self_leaf: e.self_leaf,
                roster: e.roster,
                base_key: e.base_key,
            };
            let mut media = self.media.lock().map_err(|_| ())?;
            media.install(self.p, epoch, removal).map_err(|_| ())
        }

        pub fn answer(&mut self, offer: &str) -> Result<String, ()> {
            let answer = self.call.answer(offer).map_err(|_| ())?;
            // New share sound mids start silent: hear the sharers' again. New
            // voices start on: silence them again under a cover.
            self.hear_shares();
            if self.deaf {
                self.call.hear_voices(false);
            }
            Ok(answer)
        }

        /// Puts `screen` (and its sound) on the share senders, or takes this
        /// member's share off them. Fails before the bridge's offer gave the share mids.
        pub fn share(&mut self, screen: Option<Screen>) -> Result<(), ()> {
            let video = screen.as_ref().map(|s| &s.video);
            let sound = screen.as_ref().and_then(|s| s.sound.as_ref());
            self.call.share(video, sound).map_err(|_| ())?;
            self.screen = screen;
            Ok(())
        }

        /// This member's screen is on the share sender.
        pub fn sharing_screen(&self) -> bool {
            self.screen.is_some()
        }

        /// Whether the mic and the camera send, as the door's devices say.
        pub fn send(&mut self, mic: bool, camera: bool) {
            if self.sent != Some((mic, camera)) {
                self.sent = Some((mic, camera));
                self.call.send(mic, camera);
            }
        }

        /// The members sharing now: only their share sound plays (app.js
        /// `syncShareAudio`).
        pub fn sharing(&mut self, sharers: &[String]) {
            sharers.clone_into(&mut self.sharers);
            self.hear_shares();
        }

        fn hear_shares(&self) {
            for (mid, owner) in &self.share_sounds {
                self.call
                    .hear(mid, !self.deaf && self.sharers.contains(owner));
            }
        }

        /// Plays the room's sound, voices and shares, or silences it all.
        pub fn hear_room(&mut self, on: bool) {
            if self.deaf != on {
                return;
            }
            self.deaf = !on;
            self.call.hear_voices(on);
            self.hear_shares();
        }

        /// The shell asked for the room's video.
        pub fn wants_video(&self) -> bool {
            self.wants_video
        }

        /// Replaces the labels with a page-map's (a page-map is whole state).
        pub fn page_map(&mut self, slots: &[PageSlot], self_id: &str) {
            let labels = slots
                .iter()
                .filter_map(|s| Some((s.mid.clone(), video_label(&s.mid, &s.client_id, self_id)?)))
                .collect();
            if let Ok(mut l) = self.labels.lock() {
                *l = labels;
            }
            let voices = slots
                .iter()
                .filter_map(|s| Some((s.mid.clone(), voice_label(&s.mid, &s.client_id, self_id)?)))
                .collect();
            if let Ok(mut v) = self.voices.lock() {
                *v = voices;
            }
            // A slot moved to someone else, or emptied, is silenced first.
            for mid in self.share_sounds.keys() {
                self.call.hear(mid, false);
            }
            self.share_sounds = slots
                .iter()
                .filter(|s| {
                    is_share_sound(&s.mid) && s.client_id != self_id && member_id(&s.client_id)
                })
                .map(|s| (s.mid.clone(), s.client_id.clone()))
                .collect();
            self.hear_shares();
        }

        /// Each heard member's voice level since the last reading, 0 to 1:
        /// the root of the mean squared level. A member on no mid is not
        /// heard; a mid's first reading counts as silence.
        pub fn levels(&mut self) -> Vec<(String, f64)> {
            let mut levels: HashMap<String, f64> = HashMap::new();
            let mut heard = HashMap::new();
            let voices = self.voices.lock().map(|v| v.clone()).unwrap_or_default();
            for v in self.call.voices() {
                let Some(member) = voices.get(&v.mid) else {
                    continue;
                };
                let level = match self.heard.get(&v.mid) {
                    Some(&(energy, seconds)) if v.seconds > seconds => {
                        ((v.energy - energy).max(0.0) / (v.seconds - seconds))
                            .sqrt()
                            .min(1.0)
                    }
                    _ => 0.0,
                };
                let best = levels.entry(member.clone()).or_default();
                *best = best.max(level);
                heard.insert(v.mid, (v.energy, v.seconds));
            }
            self.heard = heard;
            levels.into_iter().collect()
        }

        /// This member's own voice level since the last reading, 0 to 1, as
        /// [`Joined::levels`] reads the others': what the call sends, after
        /// gain control and noise suppression. `None` until two readings, or
        /// while the stats are not to be had.
        pub fn mic_level(&mut self) -> Option<f64> {
            let (energy, seconds) = self.call.mic_energy()?;
            let level = match self.mic_heard {
                Some((e, s)) if seconds > s => {
                    Some(((energy - e).max(0.0) / (seconds - s)).sqrt().min(1.0))
                }
                _ => None,
            };
            self.mic_heard = Some((energy, seconds));
            level
        }

        /// Moves the device's mic and speaker to the shell's device ids
        /// (`cloche_rtc::Call::use_devices`); empty is the system's default.
        pub fn use_devices(&mut self, mic: &str, speaker: &str) {
            self.call.use_devices(mic, speaker);
        }

        /// The mic's noise suppression on or off
        /// (`cloche_rtc::Call::reduce_noise`).
        pub fn reduce_noise(&mut self, on: bool) {
            self.call.reduce_noise(on);
        }

        /// No sound device or audio service answered: the call goes on
        /// without sound.
        pub fn no_sound(&self) -> bool {
            self.call.no_sound()
        }

        /// The bridge connection failed, or the authority spent its key.
        pub fn failed(&self) -> bool {
            self.call.failed() || self.media.lock().map_or(true, |m| m.exhausted())
        }

        /// Frames opened so far, for the shell's "hearing the room" check.
        pub fn opened(&self) -> u64 {
            self.media.lock().map_or(0, |m| m.stats().decoded)
        }

        /// Hands the members' voices to `heard` while its captions are on, and
        /// takes none from the call while they are off. This member's own
        /// voice goes there only while [`Heard::own`] says so.
        pub fn listen(&mut self, heard: &Arc<Heard>) {
            let own = heard.own();
            if own != self.hearing_own {
                let sink = own.then(|| {
                    let to = heard.clone();
                    Box::new(move |_: &str, frame: AudioFrame<'static>| to.push_own(&frame.data))
                        as AudioSink
                });
                // Asked again next time when the call has no mic yet.
                self.hearing_own = self.call.listen_own(sink).is_ok() && own;
            }
            let on = heard.on();
            if on == self.listening.is_some() {
                return;
            }
            if !on {
                self.listening = None;
                let _ = self.call.listen(None);
                return;
            }
            let voices = self.voices.clone();
            let to = heard.clone();
            let sink = Box::new(move |mid: &str, frame: AudioFrame<'static>| {
                let member = voices.lock().ok().and_then(|v| v.get(mid).cloned());
                if let Some(member) = member {
                    to.push(&member, &frame.data);
                }
            }) as AudioSink;
            if self.call.listen(Some(sink)).is_ok() {
                self.listening = Some(heard.clone());
            }
        }

        pub fn close(self) {
            if let Some(heard) = &self.listening {
                heard.clear();
            }
            self.call.close();
        }
    }

    pub type CallAudio = Audio;

    /// This member's own screen share: its frames
    /// (`cloche_rtc::screen_source`) and, when the shell captures it, its
    /// sound.
    #[derive(Debug)]
    pub struct Screen {
        pub video: NativeVideoSource,
        pub sound: Option<ShareSound>,
    }
}

#[cfg(not(feature = "media"))]
mod imp {
    use rustwinui_engine::protocol::PageSlot;

    /// No call without the feature: this type has no values.
    pub enum Joined {}
    pub enum CallAudio {}
    pub enum CallVideo {}
    pub enum Feeds {}
    #[derive(Debug)]
    pub enum Screen {}

    impl Feeds {
        pub fn new(audio: CallAudio, _: CallVideo) -> Self {
            match audio {}
        }

        pub fn take(&self) -> (CallAudio, CallVideo) {
            match *self {}
        }
    }

    impl Joined {
        pub fn start(
            _: &'static dyn cloche_primitives::Primitives,
            _: &mut cloche_mls::Client,
            _: &[u8],
            audio: CallAudio,
            _: CallVideo,
        ) -> Result<Self, ()> {
            match audio {}
        }
        pub fn wants_video(&self) -> bool {
            match *self {}
        }
        pub fn page_map(&mut self, _: &[PageSlot], _: &str) {
            match *self {}
        }
        pub fn levels(&mut self) -> Vec<(String, f64)> {
            match *self {}
        }
        pub fn mic_level(&mut self) -> Option<f64> {
            match *self {}
        }
        pub fn use_devices(&mut self, _: &str, _: &str) {
            match *self {}
        }
        pub fn reduce_noise(&mut self, _: bool) {
            match *self {}
        }
        pub fn sharing(&mut self, _: &[String]) {
            match *self {}
        }
        pub fn share(&mut self, _: Option<Screen>) -> Result<(), ()> {
            match *self {}
        }
        pub fn sharing_screen(&self) -> bool {
            match *self {}
        }
        pub fn send(&mut self, _: bool, _: bool) {
            match *self {}
        }
        pub fn hear_room(&mut self, _: bool) {
            match *self {}
        }
        pub fn listen(&mut self, _: &std::sync::Arc<super::Heard>) {
            match *self {}
        }
        pub fn install(&mut self, _: &cloche_mls::Client, _: &[u8], _: bool) -> Result<(), ()> {
            match *self {}
        }
        pub fn answer(&mut self, _: &str) -> Result<String, ()> {
            match *self {}
        }
        pub fn no_sound(&self) -> bool {
            match *self {}
        }
        pub fn failed(&self) -> bool {
            match *self {}
        }
        pub fn opened(&self) -> u64 {
            match *self {}
        }
        pub fn close(self) {
            match self {}
        }
    }
}

#[cfg(feature = "media")]
pub use imp::MemberSink;
pub use imp::{CallAudio, CallVideo, Feeds, Joined, Screen};

#[cfg(test)]
mod tests {
    use super::{Heard, HEARD_RATE};

    #[test]
    fn heard_keeps_nothing_while_captions_are_off() {
        let heard = Heard::default();
        heard.push("ana", &[1, 2, 3]);
        let mut out = [0; 8];
        assert_eq!(heard.take("ana", &mut out), (0, 0));
    }

    #[test]
    fn heard_hands_over_each_member_s_sound_once() {
        let heard = Heard::default();
        heard.set(true);
        heard.push("ana", &[1, 2, 3]);
        heard.push("ben", &[9]);
        let mut out = [0; 2];
        assert_eq!(heard.take("ana", &mut out), (2, HEARD_RATE));
        assert_eq!(out, [1, 2]);
        assert_eq!(heard.take("ana", &mut out), (1, HEARD_RATE));
        assert_eq!(out[0], 3);
        assert_eq!(heard.take("ana", &mut out), (0, 0));
        assert_eq!(heard.take("ben", &mut out), (1, HEARD_RATE));
    }

    #[test]
    fn heard_keeps_two_seconds_and_off_wipes_them() {
        let heard = Heard::default();
        heard.set(true);
        let two = HEARD_RATE as usize * 2;
        heard.push("ana", &[7]);
        heard.push("ana", &vec![1; two]);
        let mut out = vec![0; two + 1];
        assert_eq!(heard.take("ana", &mut out).0, two);
        assert!(out[..two].iter().all(|&s| s == 1), "the oldest went first");

        heard.push("ana", &[5]);
        heard.set(false);
        heard.set(true);
        assert_eq!(heard.take("ana", &mut out), (0, 0));
        heard.push("ana", &[5]);
        heard.clear();
        assert!(heard.on());
        assert_eq!(heard.take("ana", &mut out), (0, 0));
    }

    /// Captions on, your own voice asked for and the mic on.
    fn hearing_you() -> Heard {
        let heard = Heard::default();
        heard.set(true);
        heard.set_own(true);
        heard.set_mic(true);
        heard
    }

    #[test]
    fn your_own_voice_waits_apart_from_the_members() {
        let heard = hearing_you();
        assert!(heard.own());
        heard.push_own(&[1, 2, 3]);
        heard.push("me", &[9]);
        let mut out = [0; 8];
        assert_eq!(heard.take_own(&mut out), (3, HEARD_RATE));
        assert_eq!(out[..3], [1, 2, 3]);
        assert_eq!(heard.take_own(&mut out), (0, 0));
        assert_eq!(heard.take("me", &mut out), (1, HEARD_RATE));
    }

    /// Muting, closing the panel and turning captions off each stop your voice at once: what
    /// waited is gone, and nothing more is kept, even from a call that has not caught up yet.
    #[test]
    fn your_own_voice_stops_at_once() {
        type Switch = fn(&Heard, bool);
        let stops = [
            ("the mic", Heard::set_mic as Switch),
            ("your own voice", Heard::set_own),
            ("captions", Heard::set),
        ];
        for (what, set) in stops {
            let heard = hearing_you();
            heard.push_own(&[1, 2, 3]);
            set(&heard, false);
            assert!(!heard.own(), "{what} off");
            heard.push_own(&[4]);
            set(&heard, true);
            let mut out = [0; 8];
            assert_eq!(heard.take_own(&mut out), (0, 0), "{what} off");
            heard.push_own(&[5]);
            assert_eq!(heard.take_own(&mut out), (1, HEARD_RATE), "{what} back on");
        }
    }

    #[test]
    fn muting_leaves_the_members_voices_alone() {
        let heard = hearing_you();
        heard.push("ana", &[1]);
        heard.set_mic(false);
        heard.push("ana", &[2]);
        let mut out = [0; 8];
        assert_eq!(heard.take("ana", &mut out), (2, HEARD_RATE));
    }

    #[test]
    fn the_call_ending_wipes_your_own_voice() {
        let heard = hearing_you();
        heard.push_own(&[1]);
        heard.clear();
        assert_eq!(heard.take_own(&mut [0; 8]), (0, 0));
    }

    #[test]
    fn your_own_voice_keeps_two_seconds() {
        let heard = hearing_you();
        let two = HEARD_RATE as usize * 2;
        heard.push_own(&[7]);
        heard.push_own(&vec![1; two]);
        let mut out = vec![0; two + 1];
        assert_eq!(heard.take_own(&mut out).0, two);
        assert!(out[..two].iter().all(|&s| s == 1), "the oldest went first");
    }
}
