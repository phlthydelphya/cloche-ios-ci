//! One member's call through the SFU, as the web's `startMedia` and
//! `handleOffer` (`client/app.js`). meet-signal relays JVB's offers (focus,
//! Colibri2); the member answers each one on a single peer connection.
//!
//! Every receiver gets the SFrame open transform, and each sender (the
//! microphone, and the camera when there is one) gets the seal transform,
//! before the answer leaves. So no frame ever crosses
//! the bridge or reaches a decoder unprotected. ICE does not trickle: the
//! answer carries every candidate, because the server reads them from it.

use std::collections::HashMap;
use std::future::Future;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::Duration;

use cloche_primitives::Primitives;
use libwebrtc::{
    audio_frame::AudioFrame,
    audio_source::{native::NativeAudioSource, AudioSourceOptions},
    audio_stream::native::NativeAudioStream,
    media_stream_track::MediaStreamTrack,
    native::{frame_transformer::FrameTransform, mic_stream::MicStream},
    peer_connection::{AnswerOptions, IceGatheringState, PeerConnection, PeerConnectionState},
    peer_connection_factory::{
        native::PeerConnectionFactoryExt, ContinualGatheringPolicy, PeerConnectionFactory,
        RtcConfiguration,
    },
    rtp_receiver::RtpReceiver,
    rtp_transceiver::RtpTransceiverDirection,
    session_description::{SdpType, SessionDescription},
    stats::RtcStats,
    video_frame::{BoxVideoFrame, NV12Buffer, VideoBuffer},
    video_source::{native::NativeVideoSource, VideoResolution},
    video_stream::native::NativeVideoStream,
};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio_stream::{Stream, StreamExt, StreamMap};

use crate::ssrcs::ReceiveSsrcs;
use crate::{protect_receiver, protect_sender, SharedMedia};

/// The web's `iceGatheringComplete` limit.
const GATHERING_TIMEOUT: Duration = Duration::from_secs(10);
/// A stats reading that takes longer than this is skipped.
const STATS_TIMEOUT: Duration = Duration::from_millis(500);

/// One receive mid's decoded sound so far, from its `inbound-rtp` stats:
/// the sum of each sample's squared level and the seconds summed.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceEnergy {
    pub mid: String,
    pub energy: f64,
    pub seconds: f64,
}

/// What the member sends, and whether the room is heard.
#[derive(Clone)]
pub enum Audio {
    /// Samples the shell feeds: 48 kHz mono, 10 ms per `capture_frame`.
    /// The room's sound is decoded but not played.
    Fed(NativeAudioSource),
    /// The device's microphone and speaker, through the platform's audio
    /// module, with libwebrtc's echo cancelling and gain, and its noise
    /// suppression while `quiet` (the PWA's "Reduce background noise").
    Device { quiet: bool },
}

/// A feed for [`Audio::Fed`].
pub fn audio_source() -> NativeAudioSource {
    NativeAudioSource::new(Default::default(), 48_000, 1, 100)
}

/// The sound of this member's share, sent with the screen on the `sa` mid
/// ([`Call::share`]): what the shell captures of the device's playback,
/// with none of the voice processing the mic gets.
#[derive(Clone)]
pub struct ShareSound {
    own: NativeAudioSource,
    /// The call's `sa` source while a share sends this sound ([`Call::share`]).
    sent: Arc<Mutex<Option<NativeAudioSource>>>,
}

impl ShareSound {
    pub const RATE: u32 = 48_000;
    pub const CHANNELS: u32 = 2;
    /// The samples in one [`ShareSound::feed`]: 10 ms of both channels,
    /// interleaved.
    pub const FEED: usize = (Self::RATE / 100 * Self::CHANNELS) as usize;

    pub fn new() -> Self {
        Self {
            own: Self::source(),
            sent: Arc::default(),
        }
    }

    /// No queue: each feed goes to the sender as it comes.
    fn source() -> NativeAudioSource {
        NativeAudioSource::new(AudioSourceOptions::default(), Self::RATE, Self::CHANNELS, 0)
    }

    /// Feeds go to `source` from now on, or back to this sound's own after
    /// [`ShareSound::release`].
    fn send_to(&self, source: NativeAudioSource) {
        if let Ok(mut sent) = self.sent.lock() {
            *sent = Some(source);
        }
    }

    fn release(&self) {
        if let Ok(mut sent) = self.sent.lock() {
            *sent = None;
        }
    }

    /// Sends 10 ms of sound ([`ShareSound::FEED`] samples, 16-bit, left
    /// then right). False for any other length.
    pub fn feed(&self, samples: &[i16]) -> bool {
        if samples.len() != Self::FEED {
            return false;
        }
        let frame = AudioFrame {
            data: samples.into(),
            sample_rate: Self::RATE,
            num_channels: Self::CHANNELS,
            samples_per_channel: Self::RATE / 100,
        };
        // Without a queue the capture is done before its future first
        // returns, so one poll finishes it.
        let source = self
            .sent
            .lock()
            .ok()
            .and_then(|sent| sent.clone())
            .unwrap_or_else(|| self.own.clone());
        let capture = pin!(source.capture_frame(&frame));
        matches!(
            capture.poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(()))
        )
    }
}

impl std::fmt::Debug for ShareSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareSound").finish_non_exhaustive()
    }
}

impl Default for ShareSound {
    fn default() -> Self {
        Self::new()
    }
}

/// Each decoded frame of the room's video, with the receive mid it came on.
/// Called on the call's video thread, one frame at a time: a slow sink only
/// skips frames, because each mid keeps just its latest.
pub type VideoSink = Sink<BoxVideoFrame>;

/// Where each receive voice mid's decoded sound goes while the shell listens
/// (live captions): mono at [`HEARD_RATE`], on the call's listening thread.
pub type AudioSink = Sink<AudioFrame<'static>>;

/// Where a watched mid's items go, on its watcher's thread.
type Sink<T> = Box<dyn FnMut(&str, T) + Send>;

/// The rate [`Call::listen`] hands sound at: the caption recogniser's own.
pub const HEARD_RATE: i32 = 16_000;

/// The name [`Call::listen_own`] hands this member's own voice under.
pub const OWN_VOICE: &str = "own";

/// The mic's sound, from the device or from the shell's feed.
type OwnVoice = Pin<Box<dyn Stream<Item = AudioFrame<'static>> + Send>>;

/// The member's camera, and where the room's video goes. The default sends
/// none and receives none.
#[derive(Default)]
pub struct Video {
    /// Frames the shell feeds (I420), sent as VP8 on the offer's `video` mid.
    pub camera: Option<NativeVideoSource>,
    pub sink: Option<VideoSink>,
}

/// Whether this device's platform audio module starts: false on a machine
/// with no sound devices or no audio service (a server, some VMs), where an
/// [`Audio::Device`] call would fail to start. The module is released again;
/// a call acquires its own.
pub fn device_audio_ready() -> bool {
    let factory = PeerConnectionFactory::default();
    let ready = factory.acquire_platform_adm();
    if ready {
        factory.release_platform_adm();
    }
    ready
}

/// The widest camera picture a member sends: the web's own camera
/// (`getUserMedia` asks for an ideal width of 640). The bridge forwards one
/// layer per camera (no simulcast), so a bigger picture than the web's is
/// one a web guest's link may never be given, and its tile waits on
/// "Camera unavailable". libwebrtc does not scale a feed down to the size
/// the source was made with, so the shell's frames are fitted here.
pub const CAMERA_MAX_WIDTH: u32 = 640;

/// The size a `width` x `height` camera frame is sent at: no wider than
/// [`CAMERA_MAX_WIDTH`], the same shape, both sides even.
pub fn camera_size(width: u32, height: u32) -> (u32, u32) {
    if width <= CAMERA_MAX_WIDTH || width == 0 {
        return (width & !1, height & !1);
    }
    let h = (u64::from(height) * u64::from(CAMERA_MAX_WIDTH) / u64::from(width)) as u32;
    (CAMERA_MAX_WIDTH, (h & !1).max(2))
}

/// `buffer` fitted to [`camera_size`]: the same buffer when it already fits.
pub fn fit_camera(mut buffer: NV12Buffer) -> NV12Buffer {
    let (w, h) = (buffer.width(), buffer.height());
    let (fw, fh) = camera_size(w, h);
    if (fw, fh) == (w, h) {
        buffer
    } else {
        buffer.scale(fw as i32, fh as i32)
    }
}

#[cfg(test)]
mod camera_size_tests {
    use super::camera_size;

    #[test]
    fn a_camera_is_sent_no_wider_than_the_web_s() {
        assert_eq!(camera_size(1920, 1080), (640, 360));
        assert_eq!(camera_size(1280, 720), (640, 360));
        assert_eq!(camera_size(1280, 960), (640, 480));
        assert_eq!(camera_size(640, 480), (640, 480));
        assert_eq!(camera_size(320, 240), (320, 240));
        assert_eq!(camera_size(2560, 1080), (640, 270));
        assert_eq!(camera_size(1366, 768), (640, 358));
        assert_eq!(camera_size(0, 0), (0, 0));
    }
}

/// A feed for [`Video::camera`], for frames of about `width` x `height`.
/// Nothing is sent before the shell's first frame: the binding's black
/// keepalive needs a runtime, and the one it is spawned on here is dropped.
pub fn video_source(width: u32, height: u32) -> Result<NativeVideoSource, String> {
    source(width, height, false)
}

/// A feed for a screen share ([`Call::share`]): libwebrtc favours detail
/// over motion for it, as the web's `contentHint = 'detail'`.
pub fn screen_source(width: u32, height: u32) -> Result<NativeVideoSource, String> {
    source(width, height, true)
}

fn source(width: u32, height: u32, screencast: bool) -> Result<NativeVideoSource, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(|e| e.to_string())?;
    let _context = runtime.enter();
    Ok(NativeVideoSource::new(
        VideoResolution { width, height },
        screencast,
    ))
}

/// One member's peer connection to the bridge. It blocks the calling thread
/// for each answer, so the session loop drives it as it drives signaling.
pub struct Call {
    runtime: Runtime,
    factory: PeerConnectionFactory,
    pc: PeerConnection,
    media: SharedMedia,
    p: &'static dyn Primitives,
    audio: Audio,
    /// An [`Audio::Device`] call whose platform audio module did not start
    /// (no sound device or audio service): it goes on without sound.
    no_sound: bool,
    camera: Option<NativeVideoSource>,
    /// The seals on the senders, once the first offer gave them their mids.
    sending: Vec<FrameTransform>,
    /// The mic's and the camera's tracks, once the first offer took them.
    tracks: Vec<MediaStreamTrack>,
    /// Whether the mic and the camera send: a track that doesn't sends
    /// silence or black, as the web's `track.enabled = false`.
    mic_on: bool,
    camera_on: bool,
    /// The open on each receive mid. A mid keeps its transform across offers.
    receiving: HashMap<String, FrameTransform>,
    /// The seals on the share senders (`sa`, `sv`), from the offer that
    /// first carried each.
    share_senders: HashMap<String, FrameTransform>,
    /// The `sa` mid's source, which its sender holds from the first offer on:
    /// the stream behind it is made with an external source and so never
    /// takes the audio device's sound, however often an offer rebuilds it.
    /// Silent until a share's [`ShareSound`] sends to it.
    share_source: NativeAudioSource,
    share_track: Option<MediaStreamTrack>,
    /// The sound the running share sends to `share_source`.
    share_sound: Mutex<Option<ShareSound>>,
    /// Each receive mid's SSRC in the latest offer, which its open checks.
    ssrcs: Arc<ReceiveSsrcs>,
    /// Each receive mid's decoded video, to the sink's thread.
    watched: Option<Watcher<NativeVideoStream>>,
    /// Each receive voice mid's decoded sound, while the shell listens.
    heard: Option<Watcher<NativeAudioStream>>,
    /// This member's own voice, while the shell listens to it.
    own: Option<Watcher<OwnVoice>>,
    gathered: watch::Receiver<bool>,
    failed: Arc<AtomicBool>,
}

impl Call {
    /// A peer connection whose frames go through `media`. The shell keeps
    /// feeding an [`Audio::Fed`] source; nothing is sent before
    /// [`Call::answer`] runs. An [`Audio::Device`] call on a platform whose
    /// audio module does not start (no sound device or audio service; on
    /// Android: `mediaInit` was not called) goes on without sound: see
    /// [`Call::no_sound`].
    pub fn new(
        p: &'static dyn Primitives,
        media: SharedMedia,
        audio: Audio,
        video: Video,
    ) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|e| e.to_string())?;
        let factory = PeerConnectionFactory::default();
        let mut audio = audio;
        let mut no_sound = false;
        if matches!(audio, Audio::Device { .. }) {
            if factory.acquire_platform_adm() {
                factory.set_adm_recording_enabled(true);
                factory.set_adm_playout_enabled(true);
            } else {
                // A feed nobody feeds: the audio mid still takes a track, as
                // the web's, but it sends nothing, and the room's sound is
                // decoded and never played.
                audio = Audio::Fed(audio_source());
                no_sound = true;
            }
        }
        let mut config = RtcConfiguration::default();
        // Gathering must end, or the answer would wait for ever.
        config.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
        let pc = factory
            .create_peer_connection(config)
            .map_err(|e| e.to_string())?;

        let (done, gathered) = watch::channel(false);
        pc.on_ice_gathering_state_change(Some(Box::new(move |state| {
            if state == IceGatheringState::Complete {
                let _ = done.send(true);
            }
        })));
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        pc.on_connection_state_change(Some(Box::new(move |state| {
            if state == PeerConnectionState::Failed {
                flag.store(true, Ordering::SeqCst);
            }
        })));

        Ok(Self {
            runtime,
            factory,
            pc,
            media,
            p,
            audio,
            no_sound,
            camera: video.camera,
            sending: Vec::new(),
            tracks: Vec::new(),
            mic_on: true,
            camera_on: true,
            receiving: HashMap::new(),
            share_senders: HashMap::new(),
            share_source: ShareSound::source(),
            share_track: None,
            share_sound: Mutex::new(None),
            ssrcs: Arc::default(),
            watched: video
                .sink
                .map(|sink| Watcher::start("cloche-video", sink))
                .transpose()?,
            heard: None,
            own: None,
            gathered,
            failed,
        })
    }

    /// Applies the bridge's offer and returns the answer for meet-signal.
    /// An error leaves the call unusable: the session must end.
    pub fn answer(&mut self, offer: &str) -> Result<String, String> {
        let parsed = SessionDescription::parse(offer, SdpType::Offer).map_err(|e| e.to_string())?;
        // Finding 7: before the offer applies, so no frame from an SSRC a mid
        // stops carrying reaches the stream that replaces it. (A refused offer
        // ends the call, so nothing restores the old list.)
        self.ssrcs.set(offer);
        let offer = parsed;
        let pc = self.pc.clone();
        self.runtime
            .block_on(pc.set_remote_description(offer))
            .map_err(|e| e.to_string())?;

        // Every receive mid, new ones included, opens through the authority.
        // Frames of a codec the transform does not know are dropped there.
        for transceiver in pc.transceivers() {
            let Some(mid) = transceiver.mid() else {
                continue;
            };
            // SCREEN-01: the share senders send only, and get their seal
            // before any track (app.js handleOffer).
            if SHARE_SEND_MIDS.contains(&mid.as_str()) {
                if !self.share_senders.contains_key(&mid) {
                    transceiver
                        .set_direction(RtpTransceiverDirection::SendOnly)
                        .map_err(|e| e.to_string())?;
                    let seal = protect_sender(&transceiver.sender(), self.media.clone(), self.p);
                    if mid == "sa" {
                        // The external source goes on before the answer
                        // applies, so the sender's stream is made with it. A
                        // sender that refuses it sends nothing at all.
                        let track: MediaStreamTrack = self
                            .factory
                            .create_audio_track("screen-sound", self.share_source.clone())
                            .into();
                        if transceiver.sender().set_track(Some(track.clone())).is_ok() {
                            self.share_track = Some(track);
                        } else {
                            let _ = transceiver.set_direction(RtpTransceiverDirection::Inactive);
                        }
                    }
                    self.share_senders.insert(mid, seal);
                }
                continue;
            }
            if !self.receiving.contains_key(&mid) {
                // 2.7: a share's sound plays only while its owner is sharing,
                // which the session says with `hear`. The bridge forwards
                // whatever a sender puts on its share mid.
                if is_share_sound(&mid) {
                    if let Some(MediaStreamTrack::Audio(track)) = transceiver.receiver().track() {
                        track.set_enabled(false);
                    }
                }
                let ssrcs = self.ssrcs.clone();
                let current = mid.clone();
                let receiver = transceiver.receiver();
                let open = protect_receiver(&receiver, self.media.clone(), self.p, move |ssrc| {
                    ssrcs.carries(&current, ssrc)
                });
                if let (Some(watched), Some(MediaStreamTrack::Video(track))) =
                    (&self.watched, receiver.track())
                {
                    // Keeps the latest frame only: a late one is never worth showing.
                    watched.add(mid.clone(), NativeVideoStream::new(track));
                }
                if let Some(heard) = &self.heard {
                    listen_to(heard, &mid, &receiver);
                }
                self.receiving.insert(mid, open);
            }
        }
        // The first offer's "audio" and "video" mids take the tracks, as the
        // web's addTrack after the offer: the first unused transceiver of a
        // kind is that kind's send mid.
        if self.sending.is_empty() {
            let mut tracks: Vec<MediaStreamTrack> = vec![match &self.audio {
                Audio::Fed(source) => self
                    .factory
                    .create_audio_track("mic", source.clone())
                    .into(),
                Audio::Device { quiet } => {
                    self.factory.create_device_audio_track("mic", *quiet).into()
                }
            }];
            if let Some(camera) = &self.camera {
                tracks.push(
                    self.factory
                        .create_video_track("camera", camera.clone())
                        .into(),
                );
            }
            for track in tracks {
                let sender = pc
                    .add_track(track.clone(), &["cloche"])
                    .map_err(|e| e.to_string())?;
                self.sending
                    .push(protect_sender(&sender, self.media.clone(), self.p));
                self.tracks.push(track);
            }
            self.send(self.mic_on, self.camera_on);
        }

        let answer = self
            .runtime
            .block_on(pc.create_answer(AnswerOptions::default()))
            .map_err(|e| e.to_string())?;
        self.runtime
            .block_on(pc.set_local_description(answer))
            .map_err(|e| e.to_string())?;

        let mut gathered = self.gathered.clone();
        self.runtime
            .block_on(async {
                tokio::time::timeout(GATHERING_TIMEOUT, gathered.wait_for(|done| *done)).await
            })
            .map_err(|_| "ICE gathering timed out".to_string())?
            .map_err(|_| "ICE gathering stopped".to_string())?;
        pc.current_local_description()
            .map(|d| d.to_string())
            .ok_or_else(|| "no local description".to_string())
    }

    /// Each receive audio mid's sound so far. Empty when the stats are not
    /// to be had. The levels are of decoded sound, after the authority
    /// opened it; nothing here reads keys or frames.
    pub fn voices(&self) -> Vec<VoiceEnergy> {
        let stats = self
            .runtime
            .block_on(async { tokio::time::timeout(STATS_TIMEOUT, self.pc.get_stats()).await });
        let Ok(Ok(stats)) = stats else {
            return Vec::new();
        };
        stats
            .into_iter()
            .filter_map(|s| match s {
                RtcStats::InboundRtp(r)
                    if r.stream.kind == "audio" && !r.inbound.mid.is_empty() =>
                {
                    Some(VoiceEnergy {
                        mid: r.inbound.mid,
                        energy: r.inbound.total_audio_energy,
                        seconds: r.inbound.total_samples_duration,
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// The mic's sound so far, as sent: after libwebrtc's gain control and
    /// noise suppression (the `media-source` stats). `None` when the stats
    /// are not to be had. Like [`Call::voices`], a level and never a sample.
    pub fn mic_energy(&self) -> Option<(f64, f64)> {
        let stats = self
            .runtime
            .block_on(async { tokio::time::timeout(STATS_TIMEOUT, self.pc.get_stats()).await });
        let Ok(Ok(stats)) = stats else {
            return None;
        };
        stats.into_iter().find_map(|s| match s {
            RtcStats::MediaSource(m) if m.source.kind == "audio" => {
                Some((m.audio.total_audio_energy, m.audio.total_samples_duration))
            }
            _ => None,
        })
    }

    /// Moves the device's mic and speaker ([`Audio::Device`] only) to the
    /// ones the shell names: a platform device id that carries the audio
    /// module's GUID, as Windows' device-interface paths carry the endpoint
    /// id. Empty, or a device the module does not list, is the system's
    /// communications default. A running capture or playout stops and starts
    /// again around the change.
    pub fn use_devices(&self, mic: &str, speaker: &str) {
        if !matches!(self.audio, Audio::Device { .. }) {
            return;
        }
        use_device(&self.factory, Side::Mic, mic);
        use_device(&self.factory, Side::Speaker, speaker);
    }

    /// Turns the mic's noise suppression on or off ([`Audio::Device`] only),
    /// as the web's "Reduce background noise" switch: in a running call the
    /// mic's track is swapped for one with the new setting, sending as the
    /// old one did; before the first offer, the track is made with it.
    pub fn reduce_noise(&mut self, on: bool) {
        let Audio::Device { quiet } = &mut self.audio else {
            return;
        };
        if *quiet == on {
            return;
        }
        *quiet = on;
        // The mic's sender is the one that carries an audio track and is no
        // share's.
        let Some(sender) = self
            .pc
            .transceivers()
            .into_iter()
            .filter(|t| {
                !t.mid()
                    .is_some_and(|m| SHARE_SEND_MIDS.contains(&m.as_str()))
            })
            .map(|t| t.sender())
            .find(|s| matches!(s.track(), Some(MediaStreamTrack::Audio(_))))
        else {
            return;
        };
        let track: MediaStreamTrack = self.factory.create_device_audio_track("mic", on).into();
        if let MediaStreamTrack::Audio(t) = &track {
            t.set_enabled(self.mic_on);
        }
        if sender.set_track(Some(track.clone())).is_ok() {
            if let Some(old) = self
                .tracks
                .iter_mut()
                .find(|t| matches!(t, MediaStreamTrack::Audio(_)))
            {
                *old = track;
            }
        }
    }

    /// Sends `screen`'s frames as this member's share on the `sv` mid, and
    /// `sound` on the `sa` mid, or, with no screen, stops sending both (the
    /// web's `startShare`). A share without sound leaves `sa` empty. Fails
    /// before the bridge's offer gave the share mids; a sound that can't go
    /// out is left off.
    pub fn share(
        &self,
        screen: Option<&NativeVideoSource>,
        sound: Option<&ShareSound>,
    ) -> Result<(), String> {
        let sender = |mid: &str| {
            self.pc
                .transceivers()
                .into_iter()
                .find(|t| t.mid().as_deref() == Some(mid) && self.share_senders.contains_key(mid))
                .map(|t| t.sender())
        };
        let video = sender("sv").ok_or("no share sender yet")?;
        let track = screen.map(|s| self.factory.create_video_track("screen", s.clone()).into());
        video.set_track(track).map_err(|e| e.to_string())?;
        // The sound is the share's extra: it rides the `sa` track that has been
        // there since the first offer (see `share_source`), so nothing about
        // the sender changes as a share starts or stops, and a share without
        // sound leaves `sa` silent (app.js shareAudioEnded).
        if let Ok(mut running) = self.share_sound.lock() {
            if let Some(old) = running.take() {
                old.release();
            }
            if let (Some(sound), Some(_)) = (sound, screen) {
                sound.send_to(self.share_source.clone());
                *running = Some(sound.clone());
            }
        }
        Ok(())
    }

    /// Whether the mic and the camera send. Before the first offer, the
    /// tracks take it when they are made.
    pub fn send(&mut self, mic: bool, camera: bool) {
        self.mic_on = mic;
        self.camera_on = camera;
        for track in &self.tracks {
            match track {
                MediaStreamTrack::Audio(t) => t.set_enabled(mic),
                MediaStreamTrack::Video(t) => t.set_enabled(camera),
            };
        }
    }

    /// Plays or silences the share sound on receive mid `mid` (`s<n>a`);
    /// any other mid is left as it is.
    pub fn hear(&self, mid: &str, on: bool) {
        if !is_share_sound(mid) {
            return;
        }
        for transceiver in self.pc.transceivers() {
            if transceiver.mid().as_deref() == Some(mid) {
                if let Some(MediaStreamTrack::Audio(track)) = transceiver.receiver().track() {
                    track.set_enabled(on);
                }
            }
        }
    }

    /// Plays or silences every member's voice (the `r<n>a` mids, not the
    /// share sounds): silent while this member's room is covered.
    pub fn hear_voices(&self, on: bool) {
        for transceiver in self.pc.transceivers() {
            let Some(mid) = transceiver.mid() else {
                continue;
            };
            if is_share_sound(&mid) || SHARE_SEND_MIDS.contains(&mid.as_str()) {
                continue;
            }
            if let Some(MediaStreamTrack::Audio(track)) = transceiver.receiver().track() {
                track.set_enabled(on);
            }
        }
    }

    /// Hands each member's decoded voice (the `r<n>a` mids, not the share
    /// sounds) to `sink`, now and for mids later offers add, or, with `None`,
    /// stops: the call gives up no sound while nobody listens.
    pub fn listen(&mut self, sink: Option<AudioSink>) -> Result<(), String> {
        if let Some(old) = self.heard.take() {
            old.stop();
        }
        let Some(sink) = sink else {
            return Ok(());
        };
        let heard = Watcher::start("cloche-heard", sink)?;
        for transceiver in self.pc.transceivers() {
            if let Some(mid) = transceiver.mid() {
                if self.receiving.contains_key(&mid) {
                    listen_to(&heard, &mid, &transceiver.receiver());
                }
            }
        }
        self.heard = Some(heard);
        Ok(())
    }

    /// Hands this member's own voice to `sink`, under [`OWN_VOICE`], or, with
    /// `None`, stops: no sound reaches the old sink once this returns. It is
    /// the mic as the call sends it, so what the speaker plays is cancelled
    /// out of it. It goes on while the mic is muted ([`Call::send`]): the
    /// caller stops it then. Fails for an [`Audio::Fed`] call before the first
    /// offer, which has no track yet.
    pub fn listen_own(&mut self, sink: Option<AudioSink>) -> Result<(), String> {
        if let Some(old) = self.own.take() {
            old.stop();
        }
        let Some(sink) = sink else {
            return Ok(());
        };
        let voice: OwnVoice = match &self.audio {
            Audio::Device { .. } => Box::pin(MicStream::new(&self.factory, HEARD_RATE, 1)),
            Audio::Fed(_) => {
                let track = self.tracks.iter().find_map(|t| match t {
                    MediaStreamTrack::Audio(t) => Some(t.clone()),
                    MediaStreamTrack::Video(_) => None,
                });
                let track = track.ok_or("no mic track yet")?;
                Box::pin(NativeAudioStream::new(track, HEARD_RATE, 1))
            }
        };
        let own = Watcher::start("cloche-own", sink)?;
        own.add(OWN_VOICE.to_owned(), voice);
        self.own = Some(own);
        Ok(())
    }

    /// The shell listens to the members' voices ([`Call::listen`]).
    pub fn listening(&self) -> bool {
        self.heard.is_some()
    }

    /// The call went on without sound: no sound device or audio service
    /// answered. Nothing goes out on the mic and the room is not heard.
    pub fn no_sound(&self) -> bool {
        self.no_sound
    }

    /// The bridge connection failed for good.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// Stops sending and receiving, and closes the authority: its keys are wiped.
    pub fn close(mut self) {
        if let Some(own) = self.own.take() {
            own.stop();
        }
        self.sending.clear();
        self.tracks.clear();
        self.receiving.clear();
        if let Some(watched) = self.watched.take() {
            watched.stop();
        }
        if let Some(heard) = self.heard.take() {
            heard.stop();
        }
        if matches!(self.audio, Audio::Device { .. }) {
            // The mic stops before the streams go: a stream that sent a
            // share's sound stays on the mic's list when it stops
            // (external_audio_source.patch), and the mic would write into
            // it once it is freed.
            self.factory.stop_recording();
        }
        self.pc.close();
        if matches!(self.audio, Audio::Device { .. }) {
            self.factory.release_platform_adm();
        }
        if let Ok(mut media) = self.media.lock() {
            media.close();
        }
    }
}

#[derive(Clone, Copy)]
enum Side {
    Mic,
    Speaker,
}

/// The audio module's index for the shell's device `id`: the device whose
/// GUID `id` carries, ignoring case. Synthetic `index:` GUIDs (Linux) match
/// only themselves.
pub fn find_device(guids: &[String], id: &str) -> Option<u16> {
    if id.is_empty() {
        return None;
    }
    let want = id.to_ascii_lowercase();
    guids
        .iter()
        .position(|g| {
            let g = g.to_ascii_lowercase();
            !g.is_empty() && (want == g || (!g.starts_with("index:") && want.contains(&g)))
        })
        .and_then(|i| u16::try_from(i).ok())
}

/// The audio module's index for `id`: by GUID as [`find_device`], or, for an id
/// written `name:<device name>`, by name. macOS's audio module gives its devices
/// no GUIDs, so the Mac app names them, as Core Audio does; the last device of
/// that name is taken, since the module also lists the system default first.
pub fn pick_device(guids: &[String], names: &[String], id: &str) -> Option<u16> {
    find_device(guids, id).or_else(|| {
        let name = id.strip_prefix("name:")?;
        if name.is_empty() {
            return None;
        }
        names
            .iter()
            .rposition(|n| n == name)
            .and_then(|i| u16::try_from(i).ok())
    })
}

fn use_device(factory: &PeerConnectionFactory, side: Side, id: &str) {
    let (count, mic) = match side {
        Side::Mic => (factory.recording_devices(), true),
        Side::Speaker => (factory.playout_devices(), false),
    };
    let indices = 0..u16::try_from(count).unwrap_or(0);
    let guids: Vec<String> = indices
        .clone()
        .map(|i| {
            if mic {
                factory.recording_device_guid(i)
            } else {
                factory.playout_device_guid(i)
            }
        })
        .collect();
    let names: Vec<String> = if id.starts_with("name:") {
        indices
            .map(|i| {
                if mic {
                    factory.recording_device_name(i)
                } else {
                    factory.playout_device_name(i)
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let index = pick_device(&guids, &names, id);
    let running = if mic {
        factory.recording_is_initialized()
    } else {
        factory.playout_is_initialized()
    };
    if running {
        if mic {
            factory.stop_recording();
        } else {
            factory.stop_playout();
        }
    }
    let _ = match (mic, index) {
        (true, Some(i)) => factory.set_recording_device(i),
        (true, None) => factory.set_recording_device_default(),
        (false, Some(i)) => factory.set_playout_device(i),
        (false, None) => factory.set_playout_device_default(),
    };
    if running {
        if mic {
            factory.init_recording() && factory.start_recording()
        } else {
            factory.init_playout() && factory.start_playout()
        };
    }
}

/// This member's own share mids, sound and video, in the bridge's offer.
const SHARE_SEND_MIDS: [&str; 2] = ["sa", "sv"];

/// A pooled receive share sound mid (`s<n>a`, app.js `SHARE_AUDIO_MID`).
pub fn is_share_sound(mid: &str) -> bool {
    mid.strip_prefix('s')
        .and_then(|m| m.strip_suffix('a'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Adds receive mid `mid`'s sound to `heard` if it is a member's voice.
fn listen_to(heard: &Watcher<NativeAudioStream>, mid: &str, receiver: &RtpReceiver) {
    if is_share_sound(mid) {
        return;
    }
    if let Some(MediaStreamTrack::Audio(track)) = receiver.track() {
        heard.add(mid.to_owned(), NativeAudioStream::new(track, HEARD_RATE, 1));
    }
}

/// The thread that hands each receive mid's decoded frames to the sink.
struct Watcher<S: Stream> {
    add: mpsc::UnboundedSender<(String, S)>,
    thread: JoinHandle<()>,
}

impl<S> Watcher<S>
where
    S: Stream + Unpin + Send + 'static,
    S::Item: Send,
{
    fn start(name: &str, mut sink: Sink<S::Item>) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|e| e.to_string())?;
        let (add, mut added) = mpsc::unbounded_channel::<(String, S)>();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut streams = StreamMap::new();
                    loop {
                        tokio::select! {
                            next = added.recv() => match next {
                                Some((mid, stream)) => { streams.insert(mid, stream); }
                                None => break,
                            },
                            Some((mid, frame)) = streams.next(), if !streams.is_empty() => {
                                sink(&mid, frame);
                            }
                        }
                    }
                    // Dropping the streams takes their sinks off the tracks.
                });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { add, thread })
    }

    fn add(&self, mid: String, stream: S) {
        let _ = self.add.send((mid, stream));
    }

    /// Ends the thread once the sink returns; no frame reaches it afterwards.
    fn stop(self) {
        drop(self.add);
        let _ = self.thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::{find_device, pick_device};

    #[test]
    fn devices_by_name_take_the_last_match() {
        let names: Vec<String> = ["MacBook Pro Microphone", "MacBook Pro Microphone", "USB Mic"]
            .map(String::from)
            .to_vec();
        let guids = vec![String::new(); 3];
        assert_eq!(pick_device(&guids, &names, "name:MacBook Pro Microphone"), Some(1));
        assert_eq!(pick_device(&guids, &names, "name:USB Mic"), Some(2));
        assert_eq!(pick_device(&guids, &names, "name:"), None);
        assert_eq!(pick_device(&guids, &names, "name:Gone"), None);
        assert_eq!(pick_device(&guids, &names, "USB Mic"), None);
        assert_eq!(pick_device(&guids, &names, ""), None);
    }

    #[test]
    fn a_windows_device_path_finds_its_endpoint() {
        let guids = vec![
            "{0.0.1.00000000}.{AAAA-1111}".to_owned(),
            "{0.0.1.00000000}.{bbbb-2222}".to_owned(),
        ];
        let path =
            r"\\?\SWD#MMDEVAPI#{0.0.1.00000000}.{BBBB-2222}#{2eef81be-33fa-4800-9670-1cd474972c3f}";
        assert_eq!(find_device(&guids, path), Some(1));
        assert_eq!(find_device(&guids, "{0.0.1.00000000}.{aaaa-1111}"), Some(0));
        assert_eq!(find_device(&guids, ""), None);
        assert_eq!(find_device(&guids, "some other id"), None);
    }

    #[test]
    fn index_guids_match_only_themselves() {
        let guids = vec!["index:0".to_owned(), "index:1".to_owned()];
        assert_eq!(find_device(&guids, "index:1"), Some(1));
        assert_eq!(find_device(&guids, "xindex:1x"), None);
    }

    use super::{is_share_sound, ShareSound};

    #[test]
    fn share_sound_takes_ten_ms_of_stereo_at_a_time() {
        let sound = ShareSound::new();
        assert_eq!(ShareSound::FEED, 960);
        assert!(sound.feed(&[0; ShareSound::FEED]));
        assert!(!sound.feed(&[0; 480]), "10 ms of one channel");
        assert!(!sound.feed(&[]));
    }

    #[test]
    fn only_share_sound_mids_are_guarded() {
        for mid in ["s0a", "s12a"] {
            assert!(is_share_sound(mid), "{mid}");
        }
        for mid in ["sa", "s0v", "r0a", "audio", "s-1a", "s0aa"] {
            assert!(!is_share_sound(mid), "{mid}");
        }
    }
}
