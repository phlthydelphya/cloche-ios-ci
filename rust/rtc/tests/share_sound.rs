//! The share's sound mid (`sa`) sends only while a share with sound is on it. libwebrtc
//! gives the device's mic to every running sound stream whose source isn't marked
//! external, one with no track too: an `sa` left running carried the mic, a muted one as
//! well, and a share's sound fed beside the mic's thread stopped the process. The call
//! is a device call, so on a machine with no sound device there is no mic to leak and
//! only the share's own start and stop are checked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloche_primitives::Primitives;
use cloche_rtc::libwebrtc::audio_frame::AudioFrame;
use cloche_rtc::libwebrtc::peer_connection::{OfferOptions, PeerConnection};
use cloche_rtc::libwebrtc::peer_connection_factory::{
    ContinualGatheringPolicy, PeerConnectionFactory, RtcConfiguration,
};
use cloche_rtc::libwebrtc::rtp_transceiver::{RtpTransceiverDirection, RtpTransceiverInit};
use cloche_rtc::libwebrtc::session_description::{SdpType, SessionDescription};
use cloche_rtc::libwebrtc::stats::RtcStats;
use cloche_rtc::libwebrtc::MediaType;
use cloche_rtc::{
    audio_source, screen_source, Audio, AudioSink, Call, ShareSound, Video, OWN_VOICE,
};
use rustwinui_engine::media::{Epoch, Media};
use tokio::runtime::Runtime;
use zeroize::Zeroizing;

/// The mids of the bridge's offer, in its order; libwebrtc numbers them.
const MIDS: [&str; 4] = ["audio", "video", "sa", "sv"];

fn p() -> &'static dyn Primitives {
    cloche_primitives::all_backends()[0]
}

fn member() -> Arc<Mutex<Media>> {
    let mut media = Media::new(1);
    let epoch = Epoch {
        epoch: 1,
        context_hash: [0xc1; 32],
        self_leaf: 0,
        roster: vec![0, 1],
        base_key: Zeroizing::new(vec![0x5a; 16]),
    };
    media.install(p(), epoch, false).unwrap();
    Arc::new(Mutex::new(media))
}

/// Stands in for the bridge: it takes what the call sends and opens nothing.
struct Bridge {
    runtime: Runtime,
    pc: PeerConnection,
}

impl Bridge {
    fn new() -> Self {
        let runtime = Runtime::new().unwrap();
        let pc = {
            let _context = runtime.enter();
            let mut config = RtcConfiguration::default();
            config.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
            let pc = PeerConnectionFactory::default()
                .create_peer_connection(config)
                .unwrap();
            for mid in MIDS {
                let media = if mid.ends_with('v') || mid == "video" {
                    MediaType::Video
                } else {
                    MediaType::Audio
                };
                let init = RtpTransceiverInit {
                    direction: RtpTransceiverDirection::RecvOnly,
                    stream_ids: Vec::new(),
                    send_encodings: Vec::new(),
                };
                pc.add_transceiver_for_media(media, init).unwrap();
            }
            pc
        };
        Self { runtime, pc }
    }

    /// Offers, and takes the call's answer.
    fn negotiate(&self, call: &mut Call) {
        let options = OfferOptions {
            offer_to_receive_audio: true.into(),
            offer_to_receive_video: true.into(),
            ..Default::default()
        };
        let offer = self
            .runtime
            .block_on(self.pc.create_offer(options))
            .unwrap();
        let named = with_mids(&offer.to_string(), |mid| {
            MIDS[mid.parse::<usize>().unwrap()].into()
        });
        self.runtime
            .block_on(self.pc.set_local_description(offer))
            .unwrap();
        let answer = call.answer(&named).unwrap();
        let numbered = with_mids(&answer, |mid| {
            MIDS.iter().position(|m| *m == mid).unwrap().to_string()
        });
        let answer = SessionDescription::parse(&numbered, SdpType::Answer).unwrap();
        self.runtime
            .block_on(self.pc.set_remote_description(answer))
            .unwrap();
    }

    /// Packets that have come on `mid`.
    fn packets(&self, mid: &str) -> u64 {
        let stats = self.runtime.block_on(self.pc.get_stats()).unwrap();
        stats
            .iter()
            .find_map(|s| match s {
                RtcStats::InboundRtp(r)
                    if r.inbound.mid.parse().ok().map(|i: usize| MIDS[i]) == Some(mid) =>
                {
                    Some(r.received.packets_received)
                }
                _ => None,
            })
            .unwrap_or(0)
    }

    /// Waits until `count` more packets have come on `mid`.
    fn more(&self, mid: &str, count: u64) -> bool {
        let (want, start) = (self.packets(mid) + count, Instant::now());
        while self.packets(mid) < want {
            if start.elapsed() > Duration::from_secs(10) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// The packets that come on `mid` in a second, once what was on its way is in.
    fn in_a_second(&self, mid: &str) -> u64 {
        std::thread::sleep(Duration::from_millis(300));
        let was = self.packets(mid);
        std::thread::sleep(Duration::from_secs(1));
        self.packets(mid) - was
    }
}

/// `sdp` with each mid, and the bundle's, renamed. The mid header extension goes: the
/// two ends use different names.
fn with_mids(sdp: &str, name: impl Fn(&str) -> String) -> String {
    sdp.lines()
        .filter(|l| !l.contains("sdes:mid"))
        .map(|l| {
            if let Some(mid) = l.strip_prefix("a=mid:") {
                format!("a=mid:{}\r\n", name(mid))
            } else if let Some(mids) = l.strip_prefix("a=group:BUNDLE ") {
                let mids: Vec<_> = mids.split(' ').map(&name).collect();
                format!("a=group:BUNDLE {}\r\n", mids.join(" "))
            } else {
                format!("{l}\r\n")
            }
        })
        .collect()
}

#[test]
fn the_shares_sound_mid_sends_only_a_shares_sound() {
    let bridge = Bridge::new();
    let mut call = Call::new(
        p(),
        member(),
        Audio::Device { quiet: false },
        Video::default(),
    )
    .unwrap();
    let mic = !call.no_sound();
    eprintln!("sound device: {mic}");
    call.send(true, false);
    bridge.negotiate(&mut call);
    if mic {
        assert!(bridge.more("audio", 20), "the mic's own mid sends");
    }
    assert_eq!(bridge.in_a_second("sa"), 0, "before any share");

    let screen = screen_source(64, 64).unwrap();
    let sound = ShareSound::new();
    let fed = Arc::new(AtomicBool::new(true));
    let feed = {
        let (sound, fed) = (sound.clone(), Arc::clone(&fed));
        std::thread::spawn(move || {
            while fed.load(Ordering::Relaxed) {
                sound.feed(&[500; ShareSound::FEED]);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    for share in ["the first share", "shared again"] {
        call.share(Some(&screen), None).unwrap();
        assert_eq!(bridge.in_a_second("sa"), 0, "{share}, without sound");
        call.share(Some(&screen), Some(&sound)).unwrap();
        assert!(bridge.more("sa", 20), "{share}, with sound");
        // Someone comes in: the share's sound goes on.
        bridge.negotiate(&mut call);
        assert!(bridge.more("sa", 20), "{share}, someone came in");
        call.share(None, None).unwrap();
        assert_eq!(bridge.in_a_second("sa"), 0, "{share}, stopped");
        if mic {
            assert!(bridge.more("audio", 20), "the mic goes on after {share}");
        }
    }
    fed.store(false, Ordering::Relaxed);
    feed.join().unwrap();
    call.close();
}

// This member's own voice for captions, over the same bridge.

/// The frames a sink was handed, and their samples.
type Kept = Mutex<(usize, Vec<i16>)>;

/// A sink that keeps what it is handed, and what it kept.
fn keep() -> (AudioSink, Arc<Kept>) {
    let kept = Arc::new(Mutex::new((0, Vec::new())));
    let to = kept.clone();
    let sink = Box::new(move |name: &str, frame: AudioFrame<'static>| {
        assert_eq!(name, OWN_VOICE);
        assert_eq!((frame.sample_rate, frame.num_channels), (16_000, 1));
        let mut to = to.lock().unwrap();
        to.0 += 1;
        to.1.extend_from_slice(&frame.data);
    });
    (sink, kept)
}

/// The frames `kept` got in a second.
fn frames_in_a_second(kept: &Kept) -> usize {
    let was = kept.lock().unwrap().0;
    std::thread::sleep(Duration::from_secs(1));
    kept.lock().unwrap().0 - was
}

#[test]
fn a_fed_calls_own_voice_is_heard_until_it_stops() {
    let bridge = Bridge::new();
    let source = audio_source();
    let mut call = Call::new(p(), member(), Audio::Fed(source.clone()), Video::default()).unwrap();
    assert!(call.listen_own(Some(keep().0)).is_err(), "no track yet");
    bridge.negotiate(&mut call);

    let fed = Arc::new(AtomicBool::new(true));
    let feed = {
        let fed = Arc::clone(&fed);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            while fed.load(Ordering::Relaxed) {
                let frame = AudioFrame {
                    data: vec![5_000; 480].into(),
                    sample_rate: 48_000,
                    num_channels: 1,
                    samples_per_channel: 480,
                };
                runtime.block_on(source.capture_frame(&frame)).unwrap();
            }
        })
    };
    let (sink, kept) = keep();
    call.listen_own(Some(sink)).unwrap();
    assert!(frames_in_a_second(&kept) > 50);
    assert!(
        kept.lock().unwrap().1.iter().any(|s| *s > 4_000),
        "what the shell fed"
    );
    call.listen_own(None).unwrap();
    assert_eq!(frames_in_a_second(&kept), 0, "stopped");
    fed.store(false, Ordering::Relaxed);
    feed.join().unwrap();
    call.close();
}

/// With no sound device there is no mic to hear, and only starting and stopping are checked.
#[test]
fn a_device_calls_own_voice_is_its_mic() {
    let bridge = Bridge::new();
    let mut call = Call::new(
        p(),
        member(),
        Audio::Device { quiet: false },
        Video::default(),
    )
    .unwrap();
    let mic = !call.no_sound();
    eprintln!("sound device: {mic}");
    bridge.negotiate(&mut call);
    if mic {
        assert!(bridge.more("audio", 20), "the mic runs");
    }
    // On and off again and again, as someone mutes: each stop is a stop, and the mic goes on.
    for _ in 0..3 {
        let (sink, kept) = keep();
        call.listen_own(Some(sink)).unwrap();
        let heard = frames_in_a_second(&kept);
        eprintln!("frames: {heard}");
        assert!(!mic || heard > 50, "the mic's sound came {heard} times");
        call.listen_own(None).unwrap();
        assert_eq!(frames_in_a_second(&kept), 0, "stopped");
        assert!(!mic || bridge.more("audio", 20), "the mic goes on");
    }
    // Closed while it listens.
    let (sink, kept) = keep();
    call.listen_own(Some(sink)).unwrap();
    call.close();
    assert_eq!(frames_in_a_second(&kept), 0, "closed");
}
