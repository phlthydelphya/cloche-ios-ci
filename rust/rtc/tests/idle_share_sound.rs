//! A share sound track that nobody feeds sends nothing. `Call` keeps one such
//! track on the `sa` mid for the whole call (so the stream behind it is made
//! with an external source and never registers with the audio device), so an
//! idle room must see no audio packets from it. The control feeds the same
//! source and must send some, or the count would prove nothing.

use std::time::Duration;

use libwebrtc::{
    audio_frame::AudioFrame,
    audio_source::{native::NativeAudioSource, AudioSourceOptions},
    peer_connection::{AnswerOptions, OfferOptions, PeerConnection, PeerConnectionState},
    peer_connection_factory::{
        native::PeerConnectionFactoryExt, PeerConnectionFactory, RtcConfiguration,
    },
    stats::RtcStats,
};
use tokio::sync::mpsc;

const RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
const TEN_MS: u32 = RATE / 100;

/// Audio packets A sent in a call with a share-sound-shaped source, fed or not.
async fn packets_sent(feed: bool) -> u64 {
    let factory = PeerConnectionFactory::default();
    let a = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    let b = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    trickle(&a, &b);
    trickle(&b, &a);
    let (up, mut connected) = mpsc::unbounded_channel();
    b.on_connection_state_change(Some(Box::new(move |state| {
        if state == PeerConnectionState::Connected {
            let _ = up.send(());
        }
    })));

    // As `ShareSound::new`: stereo, no queue.
    let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, CHANNELS, 0);
    let track = factory.create_audio_track("screen-sound", source.clone());
    a.add_track(track.into(), &["call"]).unwrap();

    let offer = a.create_offer(OfferOptions::default()).await.unwrap();
    a.set_local_description(offer.clone()).await.unwrap();
    b.set_remote_description(offer).await.unwrap();
    let answer = b.create_answer(AnswerOptions::default()).await.unwrap();
    b.set_local_description(answer.clone()).await.unwrap();
    a.set_remote_description(answer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), connected.recv())
        .await
        .expect("B never connected")
        .expect("B never connected");

    if feed {
        let mut phase = 0f32;
        for _ in 0..200 {
            let mut samples = Vec::new();
            for _ in 0..TEN_MS {
                phase += 440.0 * std::f32::consts::TAU / RATE as f32;
                let s = (phase.sin() * 8_000.0) as i16;
                samples.extend([s, s]);
            }
            let frame = AudioFrame {
                data: samples.into(),
                sample_rate: RATE,
                num_channels: CHANNELS,
                samples_per_channel: TEN_MS,
            };
            source.capture_frame(&frame).await.unwrap();
        }
    } else {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    let sent = a
        .get_stats()
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stat| match stat {
            RtcStats::OutboundRtp(o) if o.stream.kind == "audio" => Some(o.sent.packets_sent),
            _ => None,
        })
        .sum();
    a.close();
    b.close();
    sent
}

fn trickle(from: &PeerConnection, to: &PeerConnection) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    from.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = tx.send(candidate);
    })));
    let to = to.clone();
    tokio::spawn(async move {
        while let Some(candidate) = rx.recv().await {
            let _ = to.add_ice_candidate(candidate).await;
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unfed_share_sound_sends_no_packets() {
    let fed = packets_sent(true).await;
    let idle = packets_sent(false).await;
    eprintln!("audio packets sent: fed {fed}, idle {idle}");
    assert!(fed > 50, "the control sent only {fed} packets");
    assert_eq!(idle, 0, "an idle share sound sent {idle} packets");
}
